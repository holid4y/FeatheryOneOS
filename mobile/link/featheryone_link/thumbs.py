from __future__ import annotations

import configparser
import hashlib
import os
import shlex
import struct
import threading
import zlib
from pathlib import Path
from urllib.parse import quote

from . import log

SIZES = (("normal", 128), ("large", 256), ("x-large", 512), ("xx-large", 1024))
URI_SAFE = "!$&'()*+,;=:@/"
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
SOFTWARE = "featheryone-link"

def file_uri(path: str) -> str:
    return "file://" + quote(path, safe=URI_SAFE)

def png_text(path: Path) -> dict[str, str]:
    fields = {}
    try:
        with open(path, "rb") as f:
            if f.read(8) != PNG_MAGIC:
                return fields
            while len(head := f.read(8)) == 8:
                length, kind = struct.unpack(">I4s", head)
                if kind == b"IDAT" or length > 1 << 20:
                    break
                data = f.read(length)
                f.seek(4, os.SEEK_CUR)
                if kind == b"tEXt":
                    key, _, value = data.partition(b"\0")
                    fields[key.decode("latin-1")] = value.decode("latin-1")
    except OSError:
        pass
    return fields

def _chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

def with_text(png: bytes, fields: dict[str, str]) -> bytes:
    if not png.startswith(PNG_MAGIC):
        raise ValueError("not a PNG")
    out, pos = [PNG_MAGIC], 8
    while pos + 8 <= len(png):
        length, kind = struct.unpack(">I4s", png[pos:pos + 8])
        end = pos + 12 + length
        chunk = png[pos:end]
        if kind == b"tEXt" and chunk[8:].split(b"\0", 1)[0].decode("latin-1") in fields:
            pos = end
            continue
        out.append(chunk)
        if kind == b"IHDR":
            out.extend(_chunk(b"tEXt", k.encode("latin-1") + b"\0" + v.encode("latin-1", "replace"))
                       for k, v in fields.items())
        pos = end
    return b"".join(out)

def _tiny_png() -> bytes:
    ihdr = struct.pack(">IIBBBBB", 1, 1, 8, 6, 0, 0, 0)
    return PNG_MAGIC + _chunk(b"IHDR", ihdr) + _chunk(b"IDAT", zlib.compress(b"\0\0\0\0\0")) + _chunk(b"IEND", b"")

def size_order(wanted: int) -> list[tuple[str, int]]:
    bigger = [s for s in SIZES if s[1] >= wanted]
    smaller = [s for s in reversed(SIZES) if s[1] < wanted]
    return bigger + smaller

class Thumbnails:
    def __init__(self, runner, cache: Path, thumbnailer_dirs: list[Path], *, parallel: int = 2):
        self.runner = runner
        self.cache = cache
        self.thumbnailer_dirs = thumbnailer_dirs
        self._slots = threading.Semaphore(parallel)
        self._lock = threading.Lock()
        self._working: dict[str, threading.Lock] = {}
        self._exec: dict[str, str] | None = None

    def find(self, path: str, st: os.stat_result, size: int) -> Path | None:
        uri, md5 = file_uri(path), hashlib.md5(file_uri(path).encode()).hexdigest()
        mtime = str(int(st.st_mtime))
        for name, _ in size_order(size):
            candidate = self.cache / name / f"{md5}.png"
            if candidate.is_file():
                fields = png_text(candidate)
                if fields.get("Thumb::URI") == uri and fields.get("Thumb::MTime") == mtime:
                    return candidate
        return None

    def get(self, path: str, st: os.stat_result, mime: str | None, size: int) -> Path | None:
        found = self.find(path, st, size)
        if found is not None or mime is None:
            return found
        uri = file_uri(path)
        md5 = hashlib.md5(uri.encode()).hexdigest()
        mtime = str(int(st.st_mtime))
        if self._failed(md5, uri, mtime):
            return None
        with self._lock:
            working = self._working.setdefault(md5, threading.Lock())
        with working:
            found = self.find(path, st, size)
            if found is None:
                with self._slots:
                    found = self._generate(path, uri, md5, mtime, st, mime, size)
        with self._lock:
            self._working.pop(md5, None)
        return found

    def forget(self, path: str) -> None:
        md5 = hashlib.md5(file_uri(path).encode()).hexdigest()
        for name, _ in SIZES:
            (self.cache / name / f"{md5}.png").unlink(missing_ok=True)

    def can(self, mime: str | None) -> bool:
        if not mime:
            return False
        return self._thumbnailer(mime) is not None or (mime.startswith("image/") and mime != "image/svg+xml")

    def _thumbnailer(self, mime: str) -> str | None:
        if self._exec is None:
            table: dict[str, str] = {}
            for folder in self.thumbnailer_dirs:
                for entry in sorted(folder.glob("*.thumbnailer")) if folder.is_dir() else []:
                    parser = configparser.ConfigParser(interpolation=None)
                    try:
                        parser.read(entry, encoding="utf-8")
                        section = parser["Thumbnailer Entry"]
                    except (configparser.Error, KeyError, UnicodeDecodeError):
                        continue
                    command = section.get("Exec", "")
                    for kind in filter(None, section.get("MimeType", "").split(";")):
                        if command:
                            table[kind.strip()] = command
            self._exec = table
        return self._exec.get(mime)

    def _generate(self, path, uri, md5, mtime, st, mime, size) -> Path | None:
        if not self.can(mime):
            return None
        command = self._thumbnailer(mime)
        name, pixels = next(s for s in SIZES if s[1] >= min(size, 1024))
        folder = self.cache / name
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        temp = folder / f".{md5}.{SOFTWARE}.png"
        if command is None:
            box = f"thumbnail=50,scale='min(iw,{pixels})':'min(ih,{pixels})':force_original_aspect_ratio=decrease"
            argv = ["ffmpeg", "-v", "error", "-nostdin", "-i", path, "-vf", box, "-frames:v", "1", "-y", str(temp)]
        else:
            values = {"%i": path, "%u": uri, "%o": str(temp), "%s": str(pixels), "%%": "%"}
            try:
                argv = [values.get(arg, arg) for arg in shlex.split(command)]
            except ValueError:
                return None
        result = self.runner.run(["nice", "-n", "10", *argv], timeout=20)
        try:
            png = temp.read_bytes() if result.ok else b""
            if not png.startswith(PNG_MAGIC):
                self._mark_failed(md5, uri, mtime)
                return None
            fields = {"Thumb::URI": uri, "Thumb::MTime": mtime, "Thumb::Size": str(st.st_size),
                      "Thumb::Mimetype": mime, "Software": SOFTWARE}
            temp.write_bytes(with_text(png, fields))
            temp.chmod(0o600)
            final = folder / f"{md5}.png"
            temp.replace(final)
            return final
        except (OSError, ValueError) as e:
            log.warn(f"thumbnail for {Path(path).name} failed: {e}")
            return None
        finally:
            temp.unlink(missing_ok=True)

    def _fail_path(self, md5: str) -> Path:
        return self.cache / "fail" / SOFTWARE / f"{md5}.png"

    def _failed(self, md5: str, uri: str, mtime: str) -> bool:
        fields = png_text(self._fail_path(md5))
        return fields.get("Thumb::URI") == uri and fields.get("Thumb::MTime") == mtime

    def _mark_failed(self, md5: str, uri: str, mtime: str) -> None:
        target = self._fail_path(md5)
        try:
            target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            target.write_bytes(with_text(_tiny_png(), {"Thumb::URI": uri, "Thumb::MTime": mtime, "Software": SOFTWARE}))
            target.chmod(0o600)
        except OSError:
            pass
