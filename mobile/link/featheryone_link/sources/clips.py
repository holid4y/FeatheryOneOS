"""Clips from GPU Screen Recorder in ~/Videos/Clips/<game>/ and, when configured, those from
Medal (the folder Medal uses on Windows, with Clips/<game>/ and Edits/).

A clip id is the relative path in base64url (Medal ones are prefixed with "m.", which is outside
the base64url alphabet): no index to maintain, and the path is validated on every request (inside
the folder, regular file, no symlink following). Metadata comes from ffprobe and is kept in a small
JSON cache; it is not an index, it only remembers what has already been requested. Medal clips are
read-only: Medal itself deletes them, since it keeps its own list in a database.
"""
from __future__ import annotations

import base64
import binascii
import hashlib
import json
import os
import re
import secrets
import stat
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path

from ..server import ApiError, FileBody, Response
from ..thumbs import Thumbnails

VIDEO = {".mp4": "video/mp4", ".mkv": "video/x-matroska", ".webm": "video/webm", ".mov": "video/quicktime"}
PAGE = 50
CACHE_MAX = 2000
DEFAULT_LABELS = ("Game", "Microphone", "Discord", "Spotify", "Other")
GSR, MEDAL = "gsr", "medal"
MEDAL_PREFIX = "m."
# "MedalTVValorant20261121161558175.mp4" and the trims "…-trim-1795360331568.mp4".
MEDAL_NAME = re.compile(r"^MedalTV(.+?)\d{14,}")
FRAMES_KEEP = 300
# Lightweight editor previews (480p, 30 fps): the latest ones stay in the cache.
PREVIEWS_KEEP = 12
PREVIEW_HEIGHT = 480
PREVIEW_FPS = 30
PREVIEW_BITRATE = 1_200_000
# Labels the muxer adds on its own that say nothing about the track.
GENERIC_NAMES = {"", "soundhandler", "audiohandler", "core media audio", "gpac isomedia handler"}
# Exporting for sharing: what Instagram, TikTok, WhatsApp, X and Discord accept.
SHARE_MAX_SIDE = 1920
SHARE_MAX_FPS = 60
# The app waits 60 s for the response; the PC stops earlier so it can say why.
EXPORT_BUDGET = 50.0
# Temporary file left over from a service stopped in the middle of an export.
EXPORT_STALE = 3600


def clip_id(rel: str, source: str = GSR) -> str:
    encoded = base64.urlsafe_b64encode(rel.encode()).decode().rstrip("=")
    return MEDAL_PREFIX + encoded if source == MEDAL else encoded


def _parse_id(value: str) -> tuple[str, str]:
    source, encoded = (MEDAL, value[len(MEDAL_PREFIX):]) if value.startswith(MEDAL_PREFIX) else (GSR, value)
    try:
        rel = base64.urlsafe_b64decode(encoded + "=" * (-len(encoded) % 4)).decode()
    except (binascii.Error, UnicodeDecodeError, ValueError):
        raise ApiError(404, "not_found", "Clip not found.") from None
    parts = rel.split("/")
    depth = 3 if source == MEDAL else 2
    if not rel or "\0" in rel or rel.startswith("/") or any(p in ("", ".", "..") for p in parts) or len(parts) > depth:
        raise ApiError(404, "not_found", "Clip not found.")
    if source == MEDAL and parts[0] not in ("Clips", "Edits"):
        raise ApiError(404, "not_found", "Clip not found.")
    return source, rel


def h264_level(width: int, height: int, fps: float) -> str:
    """Lowest H.264 level the video fits in (macroblocks per frame and per second). Computed
    here because the GPU picks the level from the size and ignores the frame rate."""
    frame = -(-width // 16) * -(-height // 16)
    for level, max_rate, max_frame in (("3.1", 108000, 3600), ("3.2", 216000, 5120), ("4.1", 245760, 8192),
                                       ("4.2", 522240, 8704), ("5.1", 983040, 36864), ("5.2", 2073600, 36864)):
        if frame * fps <= max_rate and frame <= max_frame:
            return level
    return "6.2"


def share_size(width: int, height: int) -> tuple[int, int]:
    """Longest side up to 1920, same aspect ratio, even dimensions."""
    scale = min(1.0, SHARE_MAX_SIDE / max(width, height))
    return max(2, round(width * scale / 2) * 2), max(2, round(height * scale / 2) * 2)


def share_bitrate(width: int, height: int, fps: float) -> int:
    """12 Mb/s for 1080p60, proportional for smaller videos (a vertical crop), minimum 3 Mb/s."""
    return int(min(12e6, max(3e6, 12e6 * width * height * fps / (1920 * 1080 * 60))))


def share_command(src: Path, out: Path, meta: dict, tracks: list[int], vaapi: str | None) -> list[str]:
    """Plain MP4 (duration in the header, index at the start) with H.264 and AAC. The fragmented
    MP4 with Opus and HEVC the PC used to send had zero duration for the gallery and was rejected
    by social networks. Video that is already 8-bit H.264 at the right size is copied; the rest is
    re-encoded on the GPU when [vaapi] is set, otherwise on the CPU."""
    width, height = meta.get("width") or 0, meta.get("height") or 0
    fps = meta.get("fps") or SHARE_MAX_FPS
    size = share_size(width, height) if width and height else (width, height)
    resize = size != (width, height)
    faster = fps > SHARE_MAX_FPS + 0.05
    copy = (meta.get("codec") == "h264" and meta.get("pix_fmt") in ("yuv420p", "yuvj420p")
            and not resize and not faster)
    hw = vaapi is not None and not copy
    argv = ["nice", "-n", "5", "ffmpeg", "-hide_banner", "-nostdin", "-v", "error", "-y"]
    if hw:
        argv += ["-init_hw_device", f"vaapi=va:{vaapi}", "-filter_hw_device", "va",
                 "-hwaccel", "vaapi", "-hwaccel_device", "va", "-hwaccel_output_format", "vaapi"]
    argv += ["-i", str(src)]

    graph, maps = [], ["-map", "0:v:0"]
    ten_bit = "10" in str(meta.get("pix_fmt") or "")
    if hw and (resize or ten_bit):
        # The GPU's H.264 only takes 8 bits: the conversion goes along with the resize.
        graph.append(f"[0:v:0]scale_vaapi=w={size[0]}:h={size[1]}:format=nv12[v]")
        maps = ["-map", "[v]"]
    elif not copy and resize:
        graph.append(f"[0:v:0]scale={size[0]}:{size[1]}[v]")
        maps = ["-map", "[v]"]

    if copy:
        video = ["-c:v", "copy"]
    else:
        out_fps = min(fps, SHARE_MAX_FPS)
        rate = share_bitrate(*size, out_fps)
        video = (["-c:v", "h264_vaapi", "-rc_mode", "VBR", "-b:v", str(rate)] if hw else
                 ["-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-pix_fmt", "yuv420p"])
        video += ["-maxrate", str(rate * 4 // 3), "-bufsize", str(rate * 8 // 3), "-profile:v", "high",
                  "-level", h264_level(*size, out_fps), "-g", str(round(out_fps * 2)), "-fps_mode", "cfr"]
        video += ["-r", str(SHARE_MAX_FPS)] if faster else []

    aac = ["-c:a", "aac", "-b:a", "192k", "-ac", "2"]
    if not tracks:
        audio = ["-an"]
    elif len(tracks) == 1:
        maps += ["-map", f"0:a:{tracks[0] - 1}"]
        source = (meta.get("tracks") or [])[tracks[0] - 1].get("codec")
        audio = ["-c:a", "copy"] if source == "aac" else aac
    else:
        graph.append("".join(f"[0:a:{t - 1}]" for t in tracks)
                     + f"amix=inputs={len(tracks)}:normalize=0:duration=first[mix]")
        maps += ["-map", "[mix]"]
        audio = aac

    if graph:
        argv += ["-filter_complex", ";".join(graph)]
    return argv + maps + video + audio + ["-movflags", "+faststart", "-f", "mp4", str(out)]


def preview_command(src: Path, out: Path, meta: dict, vaapi: str | None) -> list[str]:
    """Preview for the panel editor: 480p at 30 fps, H.264 baseline (what an old tablet can
    decode) and all audio tracks mixed into AAC. On the GPU when [vaapi] is set."""
    count = len(meta.get("tracks") or [])
    argv = ["nice", "-n", "5", "ffmpeg", "-hide_banner", "-nostdin", "-v", "error", "-y"]
    if vaapi is not None:
        argv += ["-init_hw_device", f"vaapi=va:{vaapi}", "-filter_hw_device", "va",
                 "-hwaccel", "vaapi", "-hwaccel_device", "va", "-hwaccel_output_format", "vaapi"]
    argv += ["-i", str(src)]
    if vaapi is not None:
        graph = [f"[0:v:0]fps={PREVIEW_FPS},scale_vaapi=w=-2:h={PREVIEW_HEIGHT}:format=nv12[v]"]
        video = ["-c:v", "h264_vaapi", "-profile:v", "constrained_baseline", "-rc_mode", "VBR"]
    else:
        graph = [f"[0:v:0]fps={PREVIEW_FPS},scale=-2:{PREVIEW_HEIGHT},format=yuv420p[v]"]
        video = ["-c:v", "libx264", "-preset", "veryfast", "-profile:v", "baseline"]
    video += ["-b:v", str(PREVIEW_BITRATE), "-maxrate", str(PREVIEW_BITRATE * 3 // 2),
              "-bufsize", str(PREVIEW_BITRATE * 2), "-g", str(PREVIEW_FPS)]
    maps = ["-map", "[v]"]
    if count > 1:
        graph.append("".join(f"[0:a:{i}]" for i in range(count))
                     + f"amix=inputs={count}:normalize=0:duration=first[a]")
        maps += ["-map", "[a]"]
    elif count == 1:
        maps += ["-map", "0:a:0"]
    audio = ["-c:a", "aac", "-b:a", "96k", "-ac", "2"] if count else ["-an"]
    return argv + ["-filter_complex", ";".join(graph)] + maps + video + audio + [
        "-movflags", "+faststart", "-f", "mp4", str(out)]


def medal_game(rel: str) -> str | None:
    parts = rel.split("/")
    if parts[0] == "Clips" and len(parts) == 3:
        return parts[1]
    match = MEDAL_NAME.match(parts[-1])
    return match.group(1) if match else None


@dataclass(frozen=True)
class ClipFile:
    rel: str
    path: Path
    game: str | None
    size: int
    mtime: float
    mtime_ns: int
    source: str = GSR

    @property
    def key(self) -> str:
        # GSR clips keep the old key, so the duration cache stays valid.
        prefix = "m:" if self.source == MEDAL else ""
        return f"{prefix}{self.rel}|{self.mtime_ns}|{self.size}"


def _parse_day(value: str | None, name: str) -> float | None:
    if not value:
        return None
    try:
        return datetime.fromisoformat(value).timestamp()
    except ValueError:
        raise ApiError(400, "bad_request", f"Invalid date in {name}.") from None


def _number(value: str | None, name: str) -> float | None:
    if value in (None, ""):
        return None
    try:
        return float(value)
    except ValueError:
        raise ApiError(400, "bad_request", f"Invalid number in {name}.") from None


class Clips:
    def __init__(self, root: Path, runner, thumbs: Thumbnails, cache_file: Path, labels=DEFAULT_LABELS, *,
                 medal: Path | None = None, medal_labels=(), frames_dir: Path | None = None,
                 exports_dir: Path | None = None, vaapi: str | None = None):
        self.root = root
        self.runner = runner
        self.thumbs = thumbs
        self.cache_file = cache_file
        self.labels = tuple(labels)
        self.medal = medal
        self.medal_labels = tuple(medal_labels)
        self.frames_dir = frames_dir
        self.exports_dir = exports_dir
        self.vaapi = vaapi
        # The app asks for the same strip twice almost at once (the image measures the space and
        # asks again); one lock per strip keeps two ffmpegs from generating the same file.
        self._frame_locks: dict[str, threading.Lock] = {}
        self._lock = threading.Lock()
        self._cache: dict[str, dict] | None = None
        self._dirty = False
        # Each export takes ~120 MB (not counting the disk cache); two at once fit within the
        # unit's memory limit.
        self._exports = threading.BoundedSemaphore(2)
        self._prefetching = False

    # ---------------------------------------------------------------- files

    def _scan(self) -> list[ClipFile]:
        found = []
        try:
            entries = list(os.scandir(self.root))
        except OSError:
            return found
        for entry in entries:
            if entry.is_dir(follow_symlinks=False):
                try:
                    found += [self._entry(f"{entry.name}/{f.name}", f, entry.name) for f in os.scandir(entry.path)
                              if f.is_file(follow_symlinks=False) and Path(f.name).suffix.lower() in VIDEO]
                except OSError:
                    continue
            elif entry.is_file(follow_symlinks=False) and Path(entry.name).suffix.lower() in VIDEO:
                found.append(self._entry(entry.name, entry, None))
        found += self._scan_medal()
        found.sort(key=lambda c: c.mtime, reverse=True)
        return found

    def _scan_medal(self) -> list[ClipFile]:
        """Clips/<game>/ and Edits/ of the Medal folder; the rest of it (thumbnails, databases,
        temporary files) is left out. Without the folder (HDD unmounted), there are simply no
        Medal clips."""
        found = []
        if self.medal is None:
            return found
        for sub in ("Clips", "Edits"):
            try:
                entries = list(os.scandir(self.medal / sub))
            except OSError:
                continue
            for entry in entries:
                if sub == "Clips" and entry.is_dir(follow_symlinks=False):
                    try:
                        found += [self._entry(f"Clips/{entry.name}/{f.name}", f, entry.name, MEDAL)
                                  for f in os.scandir(entry.path)
                                  if f.is_file(follow_symlinks=False) and Path(f.name).suffix.lower() in VIDEO]
                    except OSError:
                        continue
                elif entry.is_file(follow_symlinks=False) and Path(entry.name).suffix.lower() in VIDEO:
                    rel = f"{sub}/{entry.name}"
                    found.append(self._entry(rel, entry, medal_game(rel), MEDAL))
        return found

    @staticmethod
    def _entry(rel: str, entry: os.DirEntry, game: str | None, source: str = GSR) -> ClipFile:
        st = entry.stat(follow_symlinks=False)
        return ClipFile(rel, Path(entry.path), game, st.st_size, st.st_mtime, st.st_mtime_ns, source)

    def _resolve(self, value: str) -> ClipFile:
        source, rel = _parse_id(value)
        root = self.medal if source == MEDAL else self.root
        if root is None:
            raise ApiError(404, "not_found", "Clip not found.")
        path = root / rel
        if path.suffix.lower() not in VIDEO:
            raise ApiError(404, "not_found", "Clip not found.")
        try:
            st = path.lstat()
            inside = os.path.realpath(path).startswith(os.path.realpath(root) + os.sep)
        except OSError:
            raise ApiError(404, "not_found", "Clip not found.") from None
        if not stat.S_ISREG(st.st_mode) or not inside:
            raise ApiError(404, "not_found", "Clip not found.")
        if source == MEDAL:
            game = medal_game(rel)
        else:
            game = rel.split("/", 1)[0] if "/" in rel else None
        return ClipFile(rel, path, game, st.st_size, st.st_mtime, st.st_mtime_ns, source)

    def _require_writable(self, clip: ClipFile) -> None:
        if clip.source == MEDAL:
            raise ApiError(403, "read_only", "Medal clips are deleted from Medal itself, on Windows.")

    def open(self, value: str):
        """Open the clip without following a symlink on the last name and check it is the same validated file."""
        clip = self._resolve(value)
        try:
            fd = os.open(clip.path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        except OSError:
            raise ApiError(404, "not_found", "Clip not found.") from None
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            os.close(fd)
            raise ApiError(404, "not_found", "Clip not found.")
        return clip, os.fdopen(fd, "rb")

    # ---------------------------------------------------------------- metadata

    def _load_cache(self) -> dict[str, dict]:
        if self._cache is None:
            try:
                data = json.loads(self.cache_file.read_text())
                self._cache = data if isinstance(data, dict) else {}
            except (OSError, ValueError):
                self._cache = {}
        return self._cache

    def _save_cache(self) -> None:
        with self._lock:
            if not self._dirty or self._cache is None:
                return
            items = list(self._cache.items())[-CACHE_MAX:]
            self._cache = dict(items)
            self._dirty = False
            text = json.dumps(self._cache, ensure_ascii=False, separators=(",", ":"))
        try:
            self.cache_file.parent.mkdir(parents=True, exist_ok=True)
            tmp = self.cache_file.with_suffix(".tmp")
            tmp.write_text(text)
            tmp.replace(self.cache_file)
        except OSError:
            pass

    def _probe(self, clip: ClipFile) -> dict | None:
        with self._lock:
            cached = self._load_cache().get(clip.key)
        if cached is not None:
            return cached
        result = self.runner.run(["ffprobe", "-v", "error", "-show_entries",
                                  "format=duration:stream=index,codec_type,codec_name,width,height,r_frame_rate,"
                                  "channels,pix_fmt,level:stream_tags=title,handler_name",
                                  "-of", "json", str(clip.path)], timeout=10)
        if not result.ok:
            return None
        try:
            data = json.loads(result.out)
        except ValueError:
            return None
        streams = data.get("streams") or []
        video = next((s for s in streams if s.get("codec_type") == "video"), {})
        audio = [s for s in streams if s.get("codec_type") == "audio"]
        num, _, den = str(video.get("r_frame_rate") or "0/1").partition("/")
        try:
            fps = round(float(num) / float(den or 1), 2)
            duration = round(float((data.get("format") or {}).get("duration") or 0), 2)
        except (ValueError, ZeroDivisionError):
            fps, duration = None, None
        def name(stream: dict) -> str | None:
            tags = stream.get("tags") or {}
            value = (tags.get("title") or tags.get("handler_name") or "").strip()
            return None if value.lower() in GENERIC_NAMES else value[:40]
        meta = {"duration": duration, "width": video.get("width"), "height": video.get("height"), "fps": fps,
                "codec": video.get("codec_name"), "pix_fmt": video.get("pix_fmt"), "level": video.get("level"), "named": True,
                "tracks": [{"codec": a.get("codec_name"), "channels": a.get("channels"), "name": name(a)} for a in audio]}
        with self._lock:
            self._load_cache()[clip.key] = meta
            self._dirty = True
        return meta

    def _tracks(self, meta: dict, source: str = GSR) -> list[dict]:
        """Label of each track: the name stored in the file (clips edited here carry one), otherwise
        the labels configured for the source when the number of tracks matches, otherwise "Track N"."""
        tracks = meta.get("tracks") or []
        labels = self.medal_labels if source == MEDAL else self.labels
        fits = len(tracks) == len(labels)

        def label(i: int, track: dict) -> str:
            if track.get("name"):
                return track["name"]
            if fits:
                return labels[i]
            return "Audio" if len(tracks) == 1 else f"Track {i + 1}"
        return [{"index": i + 1, "label": label(i, t), "codec": t.get("codec"), "channels": t.get("channels")}
                for i, t in enumerate(tracks)]

    def _item(self, clip: ClipFile, meta: dict | None) -> dict:
        return {"id": clip_id(clip.rel, clip.source), "game": clip.game, "name": clip.path.name, "size": clip.size,
                "time": datetime.fromtimestamp(clip.mtime).astimezone().isoformat(timespec="seconds"),
                "duration": (meta or {}).get("duration"), "source": clip.source}

    # ---------------------------------------------------------------- routes

    def list(self, query: dict[str, str]) -> dict:
        clips = self._scan()
        game = query.get("game") or None
        start = _parse_day(query.get("from"), "from")
        end = _parse_day(query.get("to"), "to")
        min_s, max_s = _number(query.get("min_s"), "min_s"), _number(query.get("max_s"), "max_s")
        clips = [c for c in clips if (game is None or c.game == game)
                 and (start is None or c.mtime >= start) and (end is None or c.mtime < end)]
        need_all = min_s is not None or max_s is not None
        try:
            offset = int(query.get("cursor") or 0)
        except ValueError:
            raise ApiError(400, "bad_request", "Invalid cursor.") from None
        if offset < 0:
            raise ApiError(400, "bad_request", "Invalid cursor.")
        if min_s is not None and max_s is not None and min_s > max_s:
            raise ApiError(400, "bad_request", "The minimum duration is above the maximum.")
        # Duration only for the page (or for all clips, if duration is a filter): ffprobe runs in
        # parallel and the result is cached, so the second visit is instant.
        window = clips if need_all else clips[offset:offset + PAGE]
        with ThreadPoolExecutor(max_workers=4) as pool:
            metas = dict(zip((c.key for c in window), pool.map(self._probe, window)))
        if need_all:
            clips = [c for c in clips if (d := (metas.get(c.key) or {}).get("duration")) is not None
                     and (min_s is None or d >= min_s) and (max_s is None or d <= max_s)]
            window = clips[offset:offset + PAGE]
        self._save_cache()
        if not need_all:
            self._prefetch([c for c in clips if c.key not in metas])
        items = [self._item(c, metas.get(c.key)) for c in window]
        following = offset + PAGE if offset + PAGE < len(clips) else None
        return {"items": items, "total": len(clips), "cursor": str(following) if following is not None else None}

    def _prefetch(self, pending: list[ClipFile]) -> None:
        """Fill the duration cache in the background, slowly, so the next pages arrive ready. One
        fill at a time; whatever is already cached does not even go through ffprobe."""
        with self._lock:
            cache = self._load_cache()
            pending = [c for c in pending if c.key not in cache]
            if not pending or self._prefetching:
                return
            self._prefetching = True

        def work():
            try:
                for start in range(0, len(pending), 10):
                    with ThreadPoolExecutor(max_workers=2) as pool:
                        list(pool.map(self._probe, pending[start:start + 10]))
                    self._save_cache()
            finally:
                with self._lock:
                    self._prefetching = False

        threading.Thread(target=work, name="durations", daemon=True).start()

    def games(self) -> list[dict]:
        games: dict[str | None, dict] = {}
        for clip in self._scan():
            entry = games.setdefault(clip.game, {"game": clip.game, "count": 0, "size": 0,
                                                 "latest": datetime.fromtimestamp(clip.mtime).astimezone()
                                                 .isoformat(timespec="seconds")})
            entry["count"] += 1
            entry["size"] += clip.size
        return sorted(games.values(), key=lambda g: g["latest"], reverse=True)

    def probe(self, clip: ClipFile) -> dict | None:
        """Metadata of an already resolved clip; for the editor, which checks the request against it."""
        meta = self._probe(clip)
        if meta is not None and "level" not in meta:
            # Old cache entry, from before track names and the pixel format were stored.
            with self._lock:
                self._load_cache().pop(clip.key, None)
            meta = self._probe(clip)
        self._save_cache()
        return meta

    def track_info(self, clip: ClipFile, meta: dict) -> list[dict]:
        return self._tracks(meta, clip.source)

    def clip_id_of(self, clip: ClipFile) -> str:
        return clip_id(clip.rel, clip.source)

    def output_folder(self, clip: ClipFile) -> Path:
        """Where the edited clip goes: next to the original, or, for Medal clips, in the game folder
        under ~/Videos/Clips (the Medal folder is Medal's own)."""
        if clip.source == GSR:
            return clip.path.parent
        return self.root / clip.game if clip.game else self.root

    def id_for_path(self, path: Path) -> str | None:
        try:
            rel = path.relative_to(self.root).as_posix()
        except ValueError:
            return None
        if len(rel.split("/")) > 2 or not path.is_file():
            return None
        return clip_id(rel)

    def meta(self, value: str) -> dict:
        clip = self._resolve(value)
        meta = self.probe(clip)
        if meta is None:
            raise ApiError(422, "unreadable", "ffprobe could not read this clip.")
        return {**self._item(clip, meta), **{k: meta.get(k) for k in ("width", "height", "fps", "codec")},
                "tracks": self._tracks(meta, clip.source), "deletable": clip.source == GSR,
                "editable": bool(meta.get("duration") and meta.get("width") and meta.get("height"))}

    def frames(self, value: str, count_param: str | None, height_param: str | None) -> Response:
        """Frame strip for the editor timeline: [count] frames side by side in a single image,
        [height] pixels tall, taken from the keyframes closest to evenly spaced points. The result
        is cached."""
        clip = self._resolve(value)
        try:
            count, height = int(count_param or 10), int(height_param or 90)
        except ValueError:
            raise ApiError(400, "bad_request", "count and height must be integers.") from None
        if not 4 <= count <= 20 or not 48 <= height <= 240:
            raise ApiError(400, "bad_request", "Ask for 4 to 20 frames, 48 to 240 pixels tall.")
        meta = self.probe(clip)
        duration = (meta or {}).get("duration")
        if not duration:
            raise ApiError(422, "unreadable", "Could not read the duration of this clip.")
        if self.frames_dir is None:
            raise ApiError(503, "unavailable", "No cache folder for the frames.")
        digest = hashlib.sha1(f"{clip.key}|{count}|{height}".encode()).hexdigest()
        target = self.frames_dir / f"{digest}.jpg"
        with self._lock:
            if len(self._frame_locks) > 64:
                self._frame_locks = {k: v for k, v in self._frame_locks.items() if v.locked()}
            lock = self._frame_locks.setdefault(digest, threading.Lock())
        with lock:
            if not _usable(target):
                self._make_frames(clip, duration, count, height, target)
        return Response(200, body=target.read_bytes(), content_type="image/jpeg",
                        headers={"Cache-Control": "private, max-age=86400"})

    def _make_frames(self, clip: ClipFile, duration: float, count: int, height: int, target: Path) -> None:
        self.frames_dir.mkdir(parents=True, exist_ok=True)
        tmp = target.with_name(f"{target.stem}.{os.getpid()}.{threading.get_ident()}.part")
        # A single decoder, reading only keyframes, with one thread: ~80 MB. Ten inputs open at once
        # (one per point) went past 600 MB and hit the unit's limit.
        step = duration / count
        chain = (f"select='isnan(prev_selected_t)+gte(t-prev_selected_t\\,{step:.3f})',"
                 f"scale=-2:{height}:flags=bilinear,setsar=1,tpad=stop={count - 1}:stop_mode=clone,"
                 f"tile={count}x1,format=yuvj420p")
        argv = ["nice", "-n", "5", "ffmpeg", "-hide_banner", "-nostdin", "-v", "error", "-y", "-threads", "1",
                "-skip_frame", "nokey", "-i", str(clip.path), "-an", "-vf", chain, "-filter_threads", "1",
                "-fps_mode", "passthrough", "-frames:v", "1", "-q:v", "5", "-f", "mjpeg", str(tmp)]
        result = self.runner.run(argv, timeout=30)
        if not result.ok or not _usable(tmp):
            tmp.unlink(missing_ok=True)
            raise ApiError(503, "unavailable", "ffmpeg could not extract the frames of this clip.")
        tmp.replace(target)
        self._prune_frames()

    def _prune_frames(self) -> None:
        try:
            files = sorted(self.frames_dir.glob("*.jpg"), key=lambda f: f.stat().st_mtime, reverse=True)
        except OSError:
            return
        for old in files[FRAMES_KEEP:]:
            old.unlink(missing_ok=True)

    def preview(self, value: str) -> Path:
        """The lightweight editor preview (see preview_command), made once and cached."""
        clip = self._resolve(value)
        if self.frames_dir is None:
            raise ApiError(503, "unavailable", "No cache folder for the preview.")
        meta = self.probe(clip)
        if not meta or not meta.get("duration"):
            raise ApiError(422, "unreadable", "Could not read this clip.")
        folder = self.frames_dir / "previews"
        digest = hashlib.sha1(f"{clip.key}|preview".encode()).hexdigest()
        target = folder / f"{digest}.mp4"
        with self._lock:
            lock = self._frame_locks.setdefault(f"preview:{digest}", threading.Lock())
        with lock:
            if not _usable(target):
                self._make_preview(clip, meta, target)
        return target

    def _make_preview(self, clip: ClipFile, meta: dict, target: Path) -> None:
        target.parent.mkdir(parents=True, exist_ok=True)
        tmp = target.with_name(f"{target.stem}.{os.getpid()}.{threading.get_ident()}.part")
        result = self.runner.run(preview_command(clip.path, tmp, meta, self.vaapi), timeout=EXPORT_BUDGET)
        if not result.ok and self.vaapi is not None:
            # The GPU refused the clip's codec: try again on the CPU.
            result = self.runner.run(preview_command(clip.path, tmp, meta, None), timeout=EXPORT_BUDGET)
        if not result.ok or not _usable(tmp):
            tmp.unlink(missing_ok=True)
            raise ApiError(422, "unreadable", "ffmpeg could not prepare the preview of this clip.")
        tmp.replace(target)
        try:
            old = sorted(target.parent.glob("*.mp4"), key=lambda f: f.stat().st_mtime, reverse=True)
        except OSError:
            return
        for extra in old[PREVIEWS_KEEP:]:
            extra.unlink(missing_ok=True)

    def thumb(self, value: str, size: int) -> Response:
        clip = self._resolve(value)
        st = clip.path.stat()
        found = self.thumbs.get(str(clip.path), st, VIDEO[clip.path.suffix.lower()], size)
        if found is None:
            raise ApiError(404, "no_thumbnail", "No thumbnail for this clip.")
        return Response(200, body=found.read_bytes(), content_type="image/png",
                        headers={"Cache-Control": "private, max-age=86400"})

    def export(self, value: str, tracks_param: str | None, download: bool) -> Response:
        """Clip ready to share or save on the phone (see share_command), with only the chosen
        tracks: one goes as is, several are mixed. It is written to a temporary file and sent with a
        known size; the temporary file is removed from disk as soon as it is opened for sending."""
        clip = self._resolve(value)
        meta = self.probe(clip)
        if meta is None:
            raise ApiError(422, "unreadable", "ffprobe could not read this clip.")
        count = len(meta.get("tracks") or [])
        try:
            tracks = sorted({int(t) for t in (tracks_param or "").split(",") if t.strip()})
        except ValueError:
            raise ApiError(400, "bad_request", "Invalid tracks: send comma-separated numbers.") from None
        if count == 0 and tracks:
            raise ApiError(400, "bad_request", "This clip has no audio.")
        if count and (not tracks or tracks[0] < 1 or tracks[-1] > count):
            raise ApiError(400, "bad_request", f"Choose tracks between 1 and {count}.")
        if self.exports_dir is None:
            raise ApiError(503, "unavailable", "No temporary folder for exporting.")
        if not self._exports.acquire(blocking=False):
            raise ApiError(429, "busy", "Two exports are already in progress. Try again shortly.",
                           {"Retry-After": "5"})
        try:
            body = self._render_share(clip, meta, tracks)
        finally:
            self._exports.release()
        headers = {}
        if download:
            name = f"{clip.path.stem} ({'+'.join(map(str, tracks)) or 'no sound'}).mp4"
            headers["Content-Disposition"] = f"attachment; filename*=UTF-8''{_quote(name)}"
        return Response(200, body=body, content_type="video/mp4", headers=headers)

    def _render_share(self, clip: ClipFile, meta: dict, tracks: list[int]) -> FileBody:
        self.exports_dir.mkdir(parents=True, exist_ok=True)
        now = time.time()
        for old in self.exports_dir.glob("*.mp4"):
            try:
                if now - old.stat().st_mtime > EXPORT_STALE:
                    old.unlink()
            except OSError:
                pass
        out = self.exports_dir / f"{os.getpid()}-{secrets.token_hex(6)}.mp4"
        try:
            deadline = time.monotonic() + EXPORT_BUDGET
            argv = share_command(clip.path, out, meta, tracks, self.vaapi)
            result = self.runner.run(argv, timeout=EXPORT_BUDGET)
            left = deadline - time.monotonic()
            if result.code not in (0, None) and "h264_vaapi" in argv and left > 5:
                # The GPU refused (a codec it cannot decode, for example): try again on the CPU.
                result = self.runner.run(share_command(clip.path, out, meta, tracks, None), timeout=left)
            if result.code is None:
                raise ApiError(422, "too_long", "The PC took too long preparing the clip. "
                               "Cut a shorter section in the editor and share again.")
            if not result.ok:
                detail = next((l for l in reversed(result.err.splitlines()) if l.strip()), "")[:200]
                if "No space left" in detail:
                    raise ApiError(422, "no_space", "The PC disk is out of space.")
                raise ApiError(422, "unreadable", "ffmpeg could not prepare the clip"
                               + (f": {detail}" if detail else "."))
            file = out.open("rb")
        finally:
            out.unlink(missing_ok=True)
        return FileBody(file, 0, os.fstat(file.fileno()).st_size)

    def trash(self, value: str) -> dict:
        clip = self._resolve(value)
        self._require_writable(clip)
        # gio follows the trash specification (including .Trash-<uid> on another volume), like COSMIC.
        result = self.runner.run(["gio", "trash", "--", str(clip.path)], timeout=15)
        if not result.ok:
            raise ApiError(409, "conflict", f"Could not move to the trash: {result.err.strip()[:200]}")
        return {"trashed": clip_id(clip.rel, clip.source)}

    def describe(self, value: str) -> ClipFile:
        return self._resolve(value)

    def describe_writable(self, value: str) -> ClipFile:
        clip = self._resolve(value)
        self._require_writable(clip)
        return clip

    def delete(self, value: str) -> dict:
        clip = self._resolve(value)
        self._require_writable(clip)
        try:
            os.unlink(clip.path)
        except OSError as e:
            raise ApiError(409, "conflict", f"Could not delete: {e.strerror}") from None
        self.thumbs.forget(str(clip.path))
        return {"deleted": clip_id(clip.rel, clip.source)}


def _usable(path: Path) -> bool:
    try:
        return path.stat().st_size > 0
    except OSError:
        return False


def _quote(name: str) -> str:
    from urllib.parse import quote
    return quote(name, safe="")
