from __future__ import annotations

import json
import os
import re
import secrets
import time
from dataclasses import dataclass
from pathlib import Path

from .. import log
from ..server import ApiError
from .clips import Clips, ClipFile

MIN_LENGTH = 1.0
MIN_CROP = 64
UNIT_PREFIX = "featheryone-clip-edit-"
JOB_KEEP = 15 * 60
SUFFIX = re.compile(r" \(edited(?: \d+)?\)$")

FINISH = ('p=$1; f=$2; m=$3; shift 3; "$@" || { s=$?; rm -f -- "$p"; exit $s; }; '
          'ln -- "$p" "$f" || { rm -f -- "$p"; echo "a file named $f already exists" >&2; exit 1; }; '
          'rm -f -- "$p"; : > "$m"')

@dataclass(frozen=True)
class Track:
    index: int
    volume: int
    label: str
    codec: str | None

@dataclass(frozen=True)
class Edit:
    start: float
    end: float | None
    crop: tuple[int, int, int, int] | None
    tracks: tuple[Track, ...]
    mix: bool
    length: float

    @property
    def recode_video(self) -> bool:
        return self.crop is not None or self.start > 0

def _number(value, name: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ApiError(400, "bad_request", f"{name} must be a number.")
    return float(value)

def _whole(value, name: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise ApiError(400, "bad_request", f"{name} must be an integer.")
    return value

def parse_edit(body: dict, meta: dict, labels: list[dict]) -> Edit:
    duration = meta.get("duration")
    width, height = meta.get("width"), meta.get("height")
    if not duration or not width or not height:
        raise ApiError(422, "unreadable", "Could not read the duration and size of this clip; it cannot be edited.")
    start = _number(body.get("start", 0), "start")
    end = _number(body.get("end", duration), "end")
    if start < 0 or end > duration + 0.05 or start >= end:
        raise ApiError(400, "bad_request", f"The cut must be between 0 and {duration:.1f} s, with the start before the end.")
    if end - start < MIN_LENGTH:
        raise ApiError(400, "bad_request", "The selected range is too short: leave at least 1 second.")
    start = 0.0 if start < 0.05 else round(start, 3)
    end_or_none = None if end >= duration - 0.05 else round(end, 3)

    crop = None
    raw = body.get("crop")
    if raw is not None:
        if not isinstance(raw, dict):
            raise ApiError(400, "bad_request", "The crop needs x, y, width and height.")
        x, y = _whole(raw.get("x"), "x"), _whole(raw.get("y"), "y")
        w, h = _whole(raw.get("width"), "width"), _whole(raw.get("height"), "height")
        if x < 0 or y < 0 or w < MIN_CROP or h < MIN_CROP or x + w > width or y + h > height:
            raise ApiError(400, "bad_request",
                           f"The crop must fit inside the video ({width}x{height}) and be at least {MIN_CROP} pixels on each side.")
        x, y = x + x % 2, y + y % 2
        w, h = (min(w, width - x)) // 2 * 2, (min(h, height - y)) // 2 * 2
        if (x, y, w, h) != (0, 0, width // 2 * 2, height // 2 * 2):
            crop = (x, y, w, h)

    raw_tracks = body.get("tracks")
    count = len(labels)
    if raw_tracks is None:
        raw_tracks = [{"index": t["index"], "enabled": True, "volume": 100} for t in labels]
    if not isinstance(raw_tracks, list) or len(raw_tracks) != count:
        raise ApiError(400, "bad_request", f"Send all {count} tracks of the clip, each with index, enabled and volume.")
    seen, kept = set(), []
    for item in raw_tracks:
        if not isinstance(item, dict):
            raise ApiError(400, "bad_request", "Each track needs index, enabled and volume.")
        index = _whole(item.get("index"), "index")
        if index < 1 or index > count or index in seen:
            raise ApiError(400, "bad_request", f"Track {index} does not exist or was repeated.")
        seen.add(index)
        enabled = item.get("enabled", True)
        if not isinstance(enabled, bool):
            raise ApiError(400, "bad_request", "enabled must be true or false.")
        volume = _whole(item.get("volume", 100), "volume")
        if not 0 <= volume <= 200:
            raise ApiError(400, "bad_request", "Volume of each track must be from 0 to 200%.")
        if enabled and volume > 0:
            info = labels[index - 1]
            kept.append(Track(index, volume, info["label"], info.get("codec")))
    kept.sort(key=lambda t: t.index)
    mix = body.get("mix", False)
    if not isinstance(mix, bool):
        raise ApiError(400, "bad_request", "mix must be true or false.")
    mix = mix and len(kept) > 1

    edit = Edit(start, end_or_none, crop, tuple(kept), mix, round((end_or_none or duration) - start, 3))
    untouched = (not edit.recode_video and edit.end is None and not mix and len(kept) == count
                 and all(t.volume == 100 for t in kept))
    if untouched:
        raise ApiError(400, "nothing_to_do", "Nothing changed: the clip would be identical to the original.")
    return edit

def _audio_codec(codec: str | None) -> list[str]:
    return ["aac", "-b:a", "192k"] if codec == "aac" else ["libopus", "-b:a", "192k"]

def _level(codec: str | None, level) -> list[str]:
    if not isinstance(level, int) or level <= 0:
        return []
    return ["-level", f"{level / 30:g}" if codec == "hevc" else f"{level / 10:g}"]

def build_command(src: Path, part: Path, progress: Path, meta: dict, edit: Edit, vaapi: str | None) -> list[str]:
    argv = ["ffmpeg", "-hide_banner", "-nostdin", "-v", "error", "-y"]
    codec = meta.get("codec")
    hw = edit.recode_video and vaapi is not None
    if hw:
        argv += ["-init_hw_device", f"vaapi=va:{vaapi}", "-filter_hw_device", "va"]
        if edit.crop is None:
            argv += ["-hwaccel", "vaapi", "-hwaccel_device", "va", "-hwaccel_output_format", "vaapi"]
    if edit.start > 0:
        argv += ["-ss", f"{edit.start:.3f}"]
    if edit.end is not None:
        argv += ["-to", f"{edit.end:.3f}"]
    argv += ["-i", str(src)]

    graph, maps = [], []
    if edit.crop is not None:
        x, y, w, h = edit.crop
        fmt = "p010" if "10" in str(meta.get("pix_fmt") or "") else "nv12"
        if hw:
            graph.append(f"[0:v:0]crop={w}:{h}:{x}:{y},format={fmt},hwupload[v]")
        else:
            graph.append(f"[0:v:0]crop={w}:{h}:{x}:{y}[v]")
        maps += ["-map", "[v]"]
    else:
        maps += ["-map", "0:v:0"]
    if not edit.recode_video:
        video = ["-c:v", "copy"]
    elif hw:
        video = ["-c:v", "hevc_vaapi" if codec == "hevc" else "h264_vaapi", "-rc_mode", "CQP", "-qp", "20",
                 *_level("hevc" if codec == "hevc" else "h264", meta.get("level"))]
    else:
        video = ["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p"]

    audio, names = [], []
    if edit.mix:
        parts = []
        for k, t in enumerate(edit.tracks):
            graph.append(f"[0:a:{t.index - 1}]volume={t.volume / 100:.2f}[x{k}]")
            parts.append(f"[x{k}]")
        graph.append(f"{''.join(parts)}amix=inputs={len(parts)}:normalize=0:duration=longest[mix]")
        maps += ["-map", "[mix]"]
        audio += ["-c:a:0", *_audio_codec(edit.tracks[0].codec)]
        names.append(" + ".join(t.label for t in edit.tracks))
    else:
        for k, t in enumerate(edit.tracks):
            if t.volume == 100:
                maps += ["-map", f"0:a:{t.index - 1}"]
                audio += [f"-c:a:{k}", "copy"]
            else:
                graph.append(f"[0:a:{t.index - 1}]volume={t.volume / 100:.2f}[a{k}]")
                maps += ["-map", f"[a{k}]"]
                codec_args = _audio_codec(t.codec)
                audio += [f"-c:a:{k}", codec_args[0], f"-b:a:{k}", codec_args[2]]
            names.append(t.label)

    if graph:
        argv += ["-filter_complex", ";".join(graph)]
    argv += maps + video + audio
    for k, name in enumerate(names):
        argv += [f"-metadata:s:a:{k}", f"handler_name={name}", f"-metadata:s:a:{k}", f"title={name}"]
    if codec == "hevc" and not edit.recode_video:
        argv += ["-tag:v", "hvc1"]
    argv += ["-movflags", "+faststart", "-progress", str(progress), "-nostats", "-f", "mp4", str(part)]
    return argv

def output_name(folder: Path, stem: str) -> str:
    base = SUFFIX.sub("", stem)
    for n in range(1, 1000):
        name = f"{base} (edited).mp4" if n == 1 else f"{base} (edited {n}).mp4"
        if not (folder / name).exists():
            return name
    raise ApiError(409, "conflict", "Too many edits of this clip already exist in this folder.")

def find_vaapi(sys_drm: Path = Path("/sys/class/drm"), dev: Path = Path("/dev/dri")) -> str | None:
    for node in sorted(sys_drm.glob("renderD*")):
        try:
            driver = os.path.basename(os.readlink(node / "device/driver"))
        except OSError:
            continue
        if driver in ("amdgpu", "radeon", "i915", "xe", "nouveau") and (dev / node.name).exists():
            return str(dev / node.name)
    return None

class ClipEditor:
    def __init__(self, clips: Clips, runner, jobs_dir: Path, *, vaapi: str | None = None, clock=time.time):
        self.clips = clips
        self.runner = runner
        self.jobs_dir = jobs_dir
        self.vaapi = vaapi
        self.clock = clock

    def _unit(self, job: str) -> str:
        return f"{UNIT_PREFIX}{job}.service"

    def _active(self, job: str) -> bool:
        result = self.runner.run(["systemctl", "--user", "is-active", "--quiet", self._unit(job)], timeout=3)
        return result.code == 0

    def _jobs(self) -> list[dict]:
        found = []
        try:
            entries = list(self.jobs_dir.glob("*.json"))
        except OSError:
            return found
        for path in entries:
            try:
                found.append(json.loads(path.read_text()))
            except (OSError, ValueError):
                continue
        return sorted(found, key=lambda j: j.get("started", 0), reverse=True)

    def running(self) -> dict | None:
        return next((j for j in self._jobs() if j.get("state") == "running" and self._active(j["id"])), None)

    def start(self, clip_value: str, body: dict) -> dict:
        clip = self.clips.describe(clip_value)
        meta = self.clips.probe(clip)
        if meta is None:
            raise ApiError(422, "unreadable", "ffprobe could not read this clip.")
        edit = parse_edit(body, meta, self.clips.track_info(clip, meta))
        if self.running() is not None:
            raise ApiError(409, "busy", "An edit is already running on the PC. Wait for it to finish.")
        folder = self.clips.output_folder(clip)
        try:
            folder.mkdir(parents=True, exist_ok=True)
        except OSError as e:
            raise ApiError(409, "conflict", f"Could not create the clip folder: {e.strerror}") from None
        name = output_name(folder, clip.path.stem)
        job = secrets.token_hex(4)
        self.jobs_dir.mkdir(parents=True, exist_ok=True)
        part = folder / f".{job}.featheryone-edit.part"
        progress = self.jobs_dir / f"{job}.progress"
        argv = build_command(clip.path, part, progress, meta, edit, self.vaapi)
        record = {"id": job, "state": "running", "source": self.clips.clip_id_of(clip), "name": name,
                  "output": str(folder / name), "part": str(part), "length": edit.length, "started": self.clock(),
                  "recode": edit.recode_video}
        self._save(record)
        result = self.runner.run(
            ["systemd-run", "--user", "--quiet", "--collect", f"--unit={self._unit(job)}",
             "--property=Nice=10", "--property=IOSchedulingClass=idle", "--property=MemoryMax=1G",
             "--property=RuntimeMaxSec=1800", f"--property=StandardError=file:{self.jobs_dir / (job + '.log')}",
             "--", "/bin/sh", "-c", FINISH, "sh", str(part), str(folder / name),
             str(self.jobs_dir / f"{job}.done"), *argv],
            timeout=10)
        if not result.ok:
            self._drop(job)
            raise ApiError(503, "unavailable", f"The PC could not start the edit: {result.err.strip()[:200] or 'no details'}")
        log.info(f"edit {job}: {clip.path.name} -> {name}")
        return {"edit": job, "name": name}

    def _save(self, record: dict) -> None:
        tmp = self.jobs_dir / f"{record['id']}.tmp"
        tmp.write_text(json.dumps(record, ensure_ascii=False))
        tmp.replace(self.jobs_dir / f"{record['id']}.json")

    def _drop(self, job: str) -> None:
        for suffix in (".json", ".progress", ".log", ".done"):
            try:
                (self.jobs_dir / f"{job}{suffix}").unlink()
            except OSError:
                pass

    def _progress(self, job: str, length: float) -> float:
        try:
            text = (self.jobs_dir / f"{job}.progress").read_text()
        except OSError:
            return 0.0
        found = re.findall(r"^out_time_us=(\d+)$", text, re.M)
        if not found or length <= 0:
            return 0.0
        return max(0.0, min(0.99, int(found[-1]) / 1e6 / length))

    def _error(self, job: str) -> str:
        try:
            lines = [l for l in (self.jobs_dir / f"{job}.log").read_text(errors="replace").splitlines() if l.strip()]
        except OSError:
            lines = []
        detail = lines[-1][:200] if lines else ""
        if "vaapi" in detail.lower() or "hwupload" in detail.lower():
            return "The GPU did not accept the re-encode. Try without a crop, or again when the PC is less busy."
        if "No space left" in detail:
            return "The PC disk is out of space."
        if "already exists" in detail:
            return "Another file with the same name appeared during the edit; nothing was overwritten. Try again."
        if not detail:
            return "The edit stopped without saying why (the PC may have cancelled it or it ran past 30 minutes)."
        return f"ffmpeg stopped with an error{': ' + detail if detail else ''}."

    def _refresh(self, record: dict) -> dict:
        if record.get("state") != "running":
            return record
        job = record["id"]
        if self._active(job):
            return record
        if (self.jobs_dir / f"{job}.done").exists() and Path(record["output"]).exists():
            record.update(state="done", finished=self.clock())
        else:
            record.update(state="failed", finished=self.clock(), error=self._error(job))
            try:
                Path(record["part"]).unlink()
            except OSError:
                pass
        self._save(record)
        return record

    def view(self, record: dict) -> dict:
        record = self._refresh(record)
        state = record["state"]
        clip = None
        if state == "done":
            clip = self.clips.id_for_path(Path(record["output"]))
            if clip is None:
                state, record["error"] = "failed", "The new clip disappeared from the folder before it could open."
        return {"id": record["id"], "state": state, "name": record["name"], "source": record["source"],
                "progress": 1.0 if state == "done" else self._progress(record["id"], record.get("length") or 0),
                "clip": clip, "recode": record.get("recode", True), "error": record.get("error")}

    def get(self, job: str) -> dict:
        if not re.fullmatch(r"[0-9a-f]{8}", job or ""):
            raise ApiError(404, "not_found", "Edit does not exist.")
        try:
            record = json.loads((self.jobs_dir / f"{job}.json").read_text())
        except (OSError, ValueError):
            raise ApiError(404, "not_found", "Edit does not exist or is too old.") from None
        return self.view(record)

    def list(self) -> dict:
        now = self.clock()
        items = []
        for record in self._jobs():
            if record.get("state") != "running" and now - (record.get("finished") or now) > JOB_KEEP:
                self._drop(record["id"])
                continue
            items.append(self.view(record))
        return {"items": items[:10]}

    def cancel(self, job: str) -> None:
        current = self.get(job)
        if current["state"] != "running":
            raise ApiError(409, "conflict", "That edit has already finished.")
        self.runner.run(["systemctl", "--user", "stop", self._unit(job)], timeout=15)
        record = json.loads((self.jobs_dir / f"{job}.json").read_text())
        try:
            Path(record["part"]).unlink()
        except OSError:
            pass
        record.update(state="cancelled", finished=self.clock())
        self._save(record)
        log.info(f"edit {job} cancelled")
