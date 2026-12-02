from __future__ import annotations

import time
from datetime import datetime
from pathlib import Path

from ..server import ApiError

UNIT = "gsr-replay.service"
VIDEO = {".mp4", ".mkv", ".webm", ".mov"}

class Replay:
    def __init__(self, runner, conf: Path, home: Path, *, poll: float = 0.25, clock=time.time):
        self.runner = runner
        self.conf = conf
        self.home = home
        self.poll = poll
        self.clock = clock

    def _conf(self) -> dict[str, str]:
        values = {}
        try:
            text = self.conf.read_text()
        except OSError:
            return values
        for line in text.splitlines():
            key, sep, value = line.split("#", 1)[0].strip().partition("=")
            if sep and key in ("SECONDS_BUFFER", "OUTPUT_DIR"):
                value = value.strip().strip('"').strip("'")
                values[key] = value.replace("${HOME}", str(self.home)).replace("$HOME", str(self.home))
        return values

    def seconds(self) -> int | None:
        value = self._conf().get("SECONDS_BUFFER", "")
        return int(value) if value.isdigit() else None

    def clips_dir(self) -> Path:
        return Path(self._conf().get("OUTPUT_DIR") or self.home / "Videos/Clips")

    def start_active(self):
        return self.runner.start(["systemctl", "--user", "is-active", UNIT])

    @staticmethod
    def active_result(running) -> bool | None:
        result = running.result()
        return None if result.code is None else result.out.strip() == "active"

    def latest(self) -> dict | None:
        found = self._newest()
        return self._describe(*found) if found else None

    def save(self, wait: float = 6.0) -> dict:
        if not self.active_result(self.start_active()):
            raise ApiError(409, "conflict", "Replay is off. It turns on by itself when a game is open.")
        started = self.clock()
        signal = ["systemctl", "--user", "kill", "-s", "USR1", "--kill-whom=main", UNIT]
        if not self.runner.run(signal).ok:
            raise ApiError(503, "unavailable", "GPU Screen Recorder did not receive the request.")
        deadline = time.monotonic() + wait
        found = None
        while time.monotonic() < deadline:
            newest = self._newest()
            if newest and newest[0] >= started - 1:
                found = newest
                if newest[1].parent != self.clips_dir():
                    break
            time.sleep(self.poll)
        return {"saved": True, "clip": self._describe(*found) if found else None}

    def _newest(self) -> tuple[float, Path] | None:
        clips = self.clips_dir()
        best = None
        for pattern in ("*", "*/*"):
            for path in clips.glob(pattern):
                if path.suffix.lower() not in VIDEO:
                    continue
                try:
                    st = path.stat()
                except OSError:
                    continue
                if best is None or st.st_mtime > best[0]:
                    best = (st.st_mtime, path)
        return best

    def _describe(self, mtime: float, path: Path) -> dict:
        try:
            size = path.stat().st_size
        except OSError:
            size = None
        return {"game": path.parent.name if path.parent != self.clips_dir() else None, "name": path.name,
                "size": size, "time": datetime.fromtimestamp(mtime).astimezone().isoformat(timespec="seconds")}
