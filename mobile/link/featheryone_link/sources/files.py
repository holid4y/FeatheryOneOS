from __future__ import annotations

import fnmatch
import mimetypes
import os
import re
import secrets
import shutil
import stat
import threading
import time
import xml.etree.ElementTree as ET
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path
from urllib.parse import unquote, urlsplit

from .. import log
from ..server import ApiError, BodyStream, Response
from ..thumbs import Thumbnails
from ..transfer import file_response

PAGE = 200
SEARCH_MAX = 500
SEARCH_SECONDS = 3.0
SEARCH_DEPTH = 3
PART_PREFIX = ".featheryone-upload-"
PART_MAX_AGE = 24 * 3600
UPLOAD_ID = re.compile(r"^[A-Za-z0-9_-]{16,64}$")
CONTENT_RANGE = re.compile(r"^bytes (?:(\d+)-(\d+)|\*)/(\d+)$")
TASK_KEEP = 600

BLOCKED_DIRS = (
    ".ssh", ".gnupg", ".pki", ".password-store", ".android", ".aws", ".kube", ".docker",
    ".local/share/keyrings", ".local/share/kwalletd", ".local/share/Trash/info",
    ".config/featheryone/mobile", ".config/tailscale", ".config/gh", ".config/rclone", ".config/rustdesk",
    ".config/helium", ".config/chromium", ".config/google-chrome", ".config/BraveSoftware", ".mozilla",
    ".config/discord", ".config/Equicord", ".local/share/Steam/config", ".var/app",
    ".local/share/featheryone",
)
BLOCKED_NAMES = ("*.kdbx", ".netrc", ".git-credentials", ".npmrc", ".pypirc", "id_rsa*", "id_ed25519*", "id_ecdsa*",
                 "*credentials*.json", "oauth_creds.json", "*.token")

@dataclass(frozen=True)
class Root:
    id: str
    label: str
    path: str
    writable: bool

@dataclass
class Task:
    id: str
    kind: str
    state: str = "running"
    total: int = 0
    done: int = 0
    current: str = ""
    errors: list[str] = field(default_factory=list)
    finished: float | None = None

    def view(self) -> dict:
        return {"id": self.id, "kind": self.kind, "state": self.state, "total_bytes": self.total,
                "done_bytes": self.done, "current": self.current, "errors": self.errors[:20]}

def _natural(name: str):
    return [int(p) if p.isdigit() else p for p in re.split(r"(\d+)", name.casefold())]

def _iso(ts: float) -> str:
    return datetime.fromtimestamp(ts).astimezone().isoformat(timespec="seconds")

def _mime(name: str) -> str | None:
    return mimetypes.guess_type(name, strict=False)[0]

def valid_name(name) -> str:
    if not isinstance(name, str) or not name or name in (".", "..") or "/" in name or "\0" in name \
            or len(name.encode()) > 255:
        raise ApiError(400, "bad_name", "Invalid name.")
    return name

class Files:
    def __init__(self, home: Path, volumes, runner, thumbs: Thumbnails, *, extra_blocked=(), clock=time.time):
        self.home = os.path.realpath(home)
        self.volumes = volumes
        self.runner = runner
        self.thumbs = thumbs
        self.clock = clock
        self.blocked = tuple(os.path.join(self.home, b) for b in (*BLOCKED_DIRS, *extra_blocked))
        self._tasks: dict[str, Task] = {}
        self._lock = threading.Lock()
        self._uploads: dict[str, threading.Lock] = {}
        mask = os.umask(0)
        os.umask(mask)
        self._file_mode, self._dir_mode = 0o666 & ~mask, 0o777 & ~mask

    def roots(self) -> list[Root]:
        found = [Root("home", "Home folder", self.home, True)]
        for vid, label, path, writable in self.volumes():
            found.append(Root(vid, label, os.path.realpath(path), writable))
        return found

    def root(self, rid) -> Root:
        for r in self.roots():
            if r.id == rid:
                return r
        raise ApiError(404, "not_found", "Root does not exist or is unmounted.")

    def is_blocked(self, real: str) -> bool:
        if any(real == b or real.startswith(b + os.sep) for b in self.blocked):
            return True
        name = os.path.basename(real)
        return any(fnmatch.fnmatch(name.lower(), p) for p in BLOCKED_NAMES)

    def resolve(self, rid, rel, *, write: bool = False, must_exist: bool = True) -> tuple[Root, str]:
        root = self.root(rid)
        if write and not root.writable:
            raise ApiError(403, "read_only", f"{root.label} is read-only in the app.")
        rel = rel or ""
        if not isinstance(rel, str) or "\0" in rel or rel.startswith("/") or ".." in rel.split("/"):
            raise ApiError(403, "forbidden", "Path is outside the allowed folder.")
        joined = os.path.join(root.path, rel)
        real = os.path.realpath(joined)
        if real != root.path and not real.startswith(root.path + os.sep):
            raise ApiError(403, "forbidden", "Path is outside the allowed folder.")
        if self.is_blocked(real):
            raise ApiError(403, "forbidden", "This folder is blocked in the app.")
        if must_exist and not os.path.lexists(real):
            raise ApiError(404, "not_found", "Not found.")
        return root, real

    def _rel(self, root: Root, real: str) -> str:
        return "" if real == root.path else os.path.relpath(real, root.path)

    def _open(self, real: str):
        try:
            before = os.stat(real)
            fd = os.open(real, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        except OSError:
            raise ApiError(404, "not_found", "Not found.") from None
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or (st.st_dev, st.st_ino) != (before.st_dev, before.st_ino):
            os.close(fd)
            raise ApiError(403, "forbidden", "Regular files only.")
        return os.fdopen(fd, "rb")

    def roots_view(self) -> list[dict]:
        out = []
        for r in self.roots():
            try:
                st = os.statvfs(r.path)
                free, total = st.f_bavail * st.f_frsize, st.f_blocks * st.f_frsize
            except OSError:
                free = total = None
            out.append({"id": r.id, "label": r.label, "writable": r.writable, "free": free, "total": total})
        return out

    def _item(self, root: Root, entry: os.DirEntry) -> dict | None:
        try:
            lst = entry.stat(follow_symlinks=False)
        except OSError:
            return None
        link = stat.S_ISLNK(lst.st_mode)
        st = lst
        kind = "dir" if stat.S_ISDIR(lst.st_mode) else "file" if stat.S_ISREG(lst.st_mode) else "other"
        if link:
            real = os.path.realpath(entry.path)
            inside = real == root.path or real.startswith(root.path + os.sep)
            if inside and not self.is_blocked(real):
                try:
                    st = os.stat(real)
                    kind = "dir" if stat.S_ISDIR(st.st_mode) else "file" if stat.S_ISREG(st.st_mode) else "other"
                except OSError:
                    kind = "link"
            else:
                kind = "link"
        mime = "inode/directory" if kind == "dir" else _mime(entry.name)
        return {"name": entry.name, "type": kind, "mime": mime, "size": st.st_size if kind == "file" else None,
                "mtime": _iso(st.st_mtime), "is_link": link, "hidden": entry.name.startswith("."),
                "thumb": kind == "file" and self.thumbs.can(mime), "_ts": st.st_mtime}

    def list(self, query: dict[str, str]) -> dict:
        root, real = self.resolve(query.get("root") or "home", query.get("path"))
        if not os.path.isdir(real):
            raise ApiError(400, "not_a_folder", "This is not a folder.")
        hidden = query.get("hidden") == "1"
        items = []
        try:
            entries = list(os.scandir(real))
        except PermissionError:
            raise ApiError(403, "forbidden", "No permission to open this folder.") from None
        now = self.clock()
        for entry in entries:
            if entry.name.startswith(PART_PREFIX):
                self._prune_part(entry, now)
                continue
            if (entry.name.startswith(".") and not hidden) or self.is_blocked(entry.path):
                continue
            item = self._item(root, entry)
            if item:
                items.append(item)
        key = query.get("sort") or "name"
        sorters = {"name": lambda i: _natural(i["name"]), "mtime": lambda i: i["_ts"],
                   "size": lambda i: i["size"] or 0, "type": lambda i: ((i["mime"] or "~"), _natural(i["name"]))}
        if key not in sorters:
            raise ApiError(400, "bad_request", "Invalid sort order.")
        items.sort(key=sorters[key], reverse=query.get("order") == "desc")
        if query.get("dirs") != "mixed":
            items.sort(key=lambda i: i["type"] != "dir")
        try:
            offset = int(query.get("cursor") or 0)
        except ValueError:
            raise ApiError(400, "bad_request", "Invalid cursor.") from None
        page = [{k: v for k, v in i.items() if k != "_ts"} for i in items[offset:offset + PAGE]]
        nxt = offset + PAGE if offset + PAGE < len(items) else None
        return {"root": root.id, "path": self._rel(root, real), "writable": root.writable, "items": page,
                "total": len(items), "cursor": str(nxt) if nxt is not None else None}

    def _prune_part(self, entry: os.DirEntry, now: float) -> None:
        try:
            if now - entry.stat(follow_symlinks=False).st_mtime > PART_MAX_AGE:
                os.unlink(entry.path)
                log.info(f"abandoned upload removed: {entry.name}")
        except OSError:
            pass

    def search(self, query: dict[str, str]) -> dict:
        root, base = self.resolve(query.get("root") or "home", query.get("path"))
        needle = (query.get("q") or "").strip().casefold()
        if len(needle) < 2:
            raise ApiError(400, "bad_request", "Type at least two letters.")
        hidden = query.get("hidden") == "1"
        deadline = time.monotonic() + SEARCH_SECONDS
        results, truncated = [], False
        depth0 = base.count(os.sep)
        for folder, dirs, names in os.walk(base):
            if time.monotonic() > deadline or len(results) >= SEARCH_MAX:
                truncated = True
                break
            dirs[:] = [d for d in dirs if (hidden or not d.startswith(".")) and not self.is_blocked(os.path.join(folder, d))
                       and not os.path.islink(os.path.join(folder, d))]
            if folder.count(os.sep) - depth0 >= SEARCH_DEPTH:
                dirs[:] = []
            for name in (*dirs, *names):
                path = os.path.join(folder, name)
                if needle in name.casefold() and (hidden or not name.startswith(".")) and not self.is_blocked(path):
                    try:
                        st = os.lstat(path)
                    except OSError:
                        continue
                    is_dir = stat.S_ISDIR(st.st_mode)
                    mime = "inode/directory" if is_dir else _mime(name)
                    results.append({"name": name, "path": self._rel(root, path), "type": "dir" if is_dir else "file",
                                    "mime": mime, "size": None if is_dir else st.st_size, "mtime": _iso(st.st_mtime),
                                    "thumb": not is_dir and self.thumbs.can(mime)})
                    if len(results) >= SEARCH_MAX:
                        break
        return {"root": root.id, "items": results, "truncated": truncated}

    def stat(self, query: dict[str, str]) -> dict:
        root, real = self.resolve(query.get("root") or "home", query.get("path"))
        st = os.stat(real)
        is_dir = stat.S_ISDIR(st.st_mode)
        mime = "inode/directory" if is_dir else _mime(real)
        info = {"name": os.path.basename(real) or root.label, "path": self._rel(root, real),
                "type": "dir" if is_dir else "file", "mime": mime, "size": None if is_dir else st.st_size,
                "mtime": _iso(st.st_mtime), "writable": root.writable}
        if mime and mime.split("/")[0] in ("image", "video", "audio"):
            result = self.runner.run(["ffprobe", "-v", "error", "-show_entries", "format=duration:stream=width,height",
                                      "-of", "default=nw=1", real], timeout=5)
            for line in result.out.splitlines() if result.ok else []:
                key, _, value = line.partition("=")
                if key in ("width", "height") and value.isdigit():
                    info.setdefault(key, int(value))
                elif key == "duration":
                    try:
                        info["duration"] = round(float(value), 2)
                    except ValueError:
                        pass
        return info

    def thumb(self, query: dict[str, str], size: int) -> Response:
        root, real = self.resolve(query.get("root") or "home", query.get("path"))
        st = os.stat(real)
        found = self.thumbs.get(real, st, _mime(real), size) if stat.S_ISREG(st.st_mode) else None
        if found is None:
            raise ApiError(404, "no_thumbnail", "No thumbnail.")
        return Response(200, body=found.read_bytes(), content_type="image/png",
                        headers={"Cache-Control": "private, max-age=86400"})

    def content(self, query: dict[str, str], headers) -> Response:
        root, real = self.resolve(query.get("root") or "home", query.get("path"))
        from urllib.parse import quote
        name = os.path.basename(real)
        disposition = "inline" if query.get("inline") == "1" else "attachment"
        return file_response(self._open(real), headers, _mime(real) or "application/octet-stream",
                             extra={"Content-Disposition": f"{disposition}; filename*=UTF-8''{quote(name, safe='')}"})

    def recent(self) -> list[dict]:
        xbel = Path(self.home) / ".local/share/recently-used.xbel"
        try:
            tree = ET.parse(xbel)
        except (OSError, ET.ParseError):
            return []
        roots = self.roots()
        found = []
        for mark in tree.getroot().iter("bookmark"):
            href = mark.get("href") or ""
            if not href.startswith("file://"):
                continue
            real = os.path.realpath(unquote(urlsplit(href).path))
            root = next((r for r in roots if real.startswith(r.path + os.sep)), None)
            if root is None or self.is_blocked(real) or not os.path.isfile(real):
                continue
            when = mark.get("modified") or mark.get("visited") or ""
            found.append({"root": root.id, "path": self._rel(root, real), "name": os.path.basename(real),
                          "mime": _mime(real), "when": when, "thumb": self.thumbs.can(_mime(real))})
        found.sort(key=lambda i: i["when"], reverse=True)
        return found[:50]

    def mkdir(self, body: dict) -> dict:
        root, folder = self.resolve(body.get("root"), body.get("path"), write=True)
        target = os.path.join(folder, valid_name(body.get("name")))
        if self.is_blocked(target):
            raise ApiError(403, "forbidden", "This name is blocked in the app.")
        try:
            os.mkdir(target, self._dir_mode)
        except FileExistsError:
            raise ApiError(409, "exists", "Something with that name already exists.") from None
        return {"root": root.id, "path": self._rel(root, target)}

    def rename(self, body: dict) -> dict:
        root, real = self.resolve(body.get("root"), body.get("path"), write=True)
        if real == root.path:
            raise ApiError(400, "bad_request", "The root cannot be renamed.")
        target = os.path.join(os.path.dirname(real), valid_name(body.get("new_name")))
        if self.is_blocked(target):
            raise ApiError(403, "forbidden", "This name is blocked in the app.")
        if os.path.lexists(target):
            raise ApiError(409, "exists", "Something with that name already exists.")
        os.rename(real, target)
        self.thumbs.forget(real)
        return {"root": root.id, "path": self._rel(root, target)}

    def trash(self, body: dict) -> dict:
        items = body.get("items")
        if not isinstance(items, list) or not items or len(items) > 500:
            raise ApiError(400, "bad_request", "Send 1 to 500 items.")
        done, errors = 0, []
        for item in items:
            try:
                root, real = self.resolve(item.get("root"), item.get("path"), write=True)
                if real == root.path:
                    raise ApiError(400, "bad_request", "The root cannot be moved to the trash.")
                result = self.runner.run(["gio", "trash", "--", real], timeout=30)
                if not result.ok:
                    raise ApiError(409, "conflict", result.err.strip()[:200] or "failed")
                self.thumbs.forget(real)
                done += 1
            except (ApiError, AttributeError) as e:
                errors.append(f"{item.get('path') if isinstance(item, dict) else item}: {getattr(e, 'message', 'invalid')}")
        return {"trashed": done, "errors": errors}

    def upload(self, query: dict[str, str], headers, stream: BodyStream | None) -> dict:
        root, folder = self.resolve(query.get("root"), query.get("path"), write=True)
        if not os.path.isdir(folder):
            raise ApiError(400, "not_a_folder", "The destination is not a folder.")
        name = valid_name(query.get("name"))
        uid = query.get("id") or ""
        if not UPLOAD_ID.match(uid):
            raise ApiError(400, "bad_request", "Invalid upload identifier.")
        match = CONTENT_RANGE.match(headers.get("Content-Range") or "")
        if not match:
            raise ApiError(400, "bad_request", "Missing Content-Range (bytes start-end/total).")
        total = int(match.group(3))
        part = os.path.join(folder, f"{PART_PREFIX}{uid}.part")
        with self._lock:
            lock = self._uploads.setdefault(uid, threading.Lock())
        if not lock.acquire(blocking=False):
            raise ApiError(409, "busy", "This upload is already receiving another part.")
        try:
            received = os.lstat(part).st_size if os.path.lexists(part) else 0
            if match.group(1) is None:
                return {"upload_id": uid, "received": received, "total": total, "done": False}
            start, end = int(match.group(1)), int(match.group(2))
            size = stream.size if stream is not None else 0
            if start != received:
                raise ApiError(409, "offset", f"The PC has {received} bytes of this upload; continue from there.")
            if end < start or end >= total or end - start + 1 != size:
                raise ApiError(400, "bad_request", "Content-Range does not match the body.")
            if shutil.disk_usage(folder).free < (total - received) + 64 * 1024 * 1024:
                raise ApiError(507, "no_space", "No space left on the destination disk.")
            fd = os.open(part, os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
            try:
                if stream is not None:
                    while chunk := stream.read(1 << 20):
                        os.write(fd, chunk)
                os.fsync(fd)
            finally:
                os.close(fd)
            received = end + 1
            if received < total:
                return {"upload_id": uid, "received": received, "total": total, "done": False}
            final = self._free_name(folder, name, query.get("conflict") or "rename")
            os.chmod(part, self._file_mode)
            os.rename(part, final)
            return {"upload_id": uid, "received": received, "total": total, "done": True,
                    "path": self._rel(root, final)}
        finally:
            lock.release()

    def _free_name(self, folder: str, name: str, conflict: str) -> str:
        target = os.path.join(folder, name)
        if self.is_blocked(target):
            raise ApiError(403, "forbidden", "This name is blocked in the app.")
        if not os.path.lexists(target) or conflict == "replace":
            return target
        if conflict != "rename":
            raise ApiError(409, "exists", "A file with that name already exists.")
        stem, dot, ext = name.rpartition(".") if "." in name[1:] else (name, "", "")
        for n in range(2, 1000):
            candidate = os.path.join(folder, f"{stem} ({n}){dot}{ext}")
            if not os.path.lexists(candidate):
                return candidate
        raise ApiError(409, "exists", "Too many identical names in this folder.")

    def busy(self) -> bool:
        with self._lock:
            return any(t.state == "running" for t in self._tasks.values())

    def task(self, tid: str) -> dict:
        with self._lock:
            now = self.clock()
            self._tasks = {k: t for k, t in self._tasks.items() if t.finished is None or now - t.finished < TASK_KEEP}
            task = self._tasks.get(tid)
        if task is None:
            raise ApiError(404, "not_found", "Task does not exist or is too old.")
        return task.view()

    def transfer(self, kind: str, body: dict) -> dict:
        items = body.get("items")
        dest = body.get("dest") or {}
        conflict = body.get("conflict") or "rename"
        if conflict not in ("skip", "rename", "replace") or not isinstance(items, list) or not 1 <= len(items) <= 500:
            raise ApiError(400, "bad_request", "Invalid items or conflict mode.")
        droot, dfolder = self.resolve(dest.get("root"), dest.get("path"), write=True)
        if not os.path.isdir(dfolder):
            raise ApiError(400, "not_a_folder", "The destination is not a folder.")
        sources = []
        for item in items:
            root, real = self.resolve(item.get("root"), item.get("path"), write=(kind == "move"))
            if real == root.path:
                raise ApiError(400, "bad_request", "A whole root cannot be copied or moved.")
            if dfolder == real or dfolder.startswith(real + os.sep):
                raise ApiError(400, "bad_request", "A folder cannot be put inside itself.")
            sources.append(real)
        task = Task(secrets.token_hex(6), kind)
        with self._lock:
            self._tasks[task.id] = task
        threading.Thread(target=self._run_transfer, args=(task, sources, dfolder, conflict),
                         name=f"{kind}-{task.id}", daemon=True).start()
        return {"task": task.id}

    def _run_transfer(self, task: Task, sources: list[str], dest: str, conflict: str) -> None:
        try:
            task.total = sum(self._size(s) for s in sources)
            for src in sources:
                task.current = os.path.basename(src)
                try:
                    target = os.path.join(dest, os.path.basename(src))
                    if os.path.lexists(target):
                        if conflict == "skip":
                            task.done += self._size(src)
                            continue
                        if conflict == "rename":
                            target = self._free_name(dest, os.path.basename(src), "rename")
                    if task.kind == "move" and self._same_device(src, dest) and not os.path.isdir(target):
                        os.rename(src, target)
                        task.done += self._size(target)
                    else:
                        self._copy(task, src, target)
                        if task.kind == "move":
                            shutil.rmtree(src) if os.path.isdir(src) and not os.path.islink(src) else os.unlink(src)
                    if task.kind == "move":
                        self.thumbs.forget(src)
                except (OSError, ApiError) as e:
                    task.errors.append(f"{os.path.basename(src)}: {getattr(e, 'strerror', None) or getattr(e, 'message', e)}")
            task.state = "done" if not task.errors else "failed"
        except Exception as e:
            log.exception(f"task {task.id} crashed")
            task.errors.append(str(e))
            task.state = "failed"
        finally:
            task.current = ""
            task.finished = self.clock()

    @staticmethod
    def _same_device(src: str, dest: str) -> bool:
        try:
            return os.lstat(src).st_dev == os.stat(dest).st_dev
        except OSError:
            return False

    def _size(self, path: str) -> int:
        if os.path.islink(path) or not os.path.isdir(path):
            try:
                return os.lstat(path).st_size
            except OSError:
                return 0
        total = 0
        for folder, dirs, names in os.walk(path):
            for n in names:
                try:
                    total += os.lstat(os.path.join(folder, n)).st_size
                except OSError:
                    pass
        return total

    def _copy(self, task: Task, src: str, target: str) -> None:
        if os.path.islink(src):
            os.symlink(os.readlink(src), target)
            return
        if os.path.isdir(src):
            os.makedirs(target, mode=self._dir_mode, exist_ok=True)
            for entry in os.scandir(src):
                if not self.is_blocked(entry.path):
                    self._copy(task, entry.path, os.path.join(target, entry.name))
            shutil.copystat(src, target, follow_symlinks=False)
            return
        temp = target + ".featheryone-copy"
        with open(src, "rb") as fin, open(temp, "wb") as fout:
            while chunk := fin.read(1 << 20):
                fout.write(chunk)
                task.done += len(chunk)
        shutil.copystat(src, temp)
        os.replace(temp, target)
