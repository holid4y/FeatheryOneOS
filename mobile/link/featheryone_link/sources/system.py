from __future__ import annotations

import json
import os
import re
import time
from pathlib import Path

def cpu_times(proc: Path) -> tuple[int, int]:
    with open(proc / "stat") as f:
        fields = [int(x) for x in f.readline().split()[1:]]
    total = sum(fields[:8])
    return total - fields[3] - fields[4], total

class CpuMeter:

    WINDOW = 0.1
    MAX_AGE = 10.0

    def __init__(self, proc: Path, *, clock=time.monotonic):
        self._proc = proc
        self._clock = clock
        self._last: tuple[float, int, int] | None = None

    def needs_window(self) -> bool:
        return self._last is None or self._clock() - self._last[0] > self.MAX_AGE

    def mark(self) -> None:
        self._last = (self._clock(), *cpu_times(self._proc))

    def usage(self) -> float | None:
        busy, total = cpu_times(self._proc)
        previous, self._last = self._last, (self._clock(), busy, total)
        if previous is None or total <= previous[2]:
            return None
        return round(100 * (busy - previous[1]) / (total - previous[2]), 1)

def memory(proc: Path) -> dict:
    values = {}
    with open(proc / "meminfo") as f:
        for line in f:
            key, _, rest = line.partition(":")
            if key in ("MemTotal", "MemAvailable"):
                values[key] = int(rest.split()[0]) * 1024
    total, available = values["MemTotal"], values["MemAvailable"]
    return {"total": total, "available": available, "used": total - available}

def cpu_temp(sys_root: Path) -> float | None:
    for hw in sorted((sys_root / "class/hwmon").glob("hwmon*")):
        try:
            name = (hw / "name").read_text().strip()
        except OSError:
            continue
        if name in ("k10temp", "zenpower", "coretemp"):
            try:
                return int((hw / "temp1_input").read_text()) / 1000
            except (OSError, ValueError):
                return None
    return None

def mount_points(proc: Path) -> set[str]:
    points = set()
    with open(proc / "self/mountinfo") as f:
        for line in f:
            raw = line.split()[4]
            points.add(re.sub(r"\\([0-7]{3})", lambda m: chr(int(m.group(1), 8)), raw))
    return points

def volumes(mounted: set[str], *, backup: str | None, media_root: str) -> list[tuple[str, str, str]]:
    result = [("system", "System", "/")]
    if backup:
        result.append(("backup", os.path.basename(backup.rstrip("/")), backup))
    prefix = media_root.rstrip("/") + "/"
    for point in sorted(mounted):
        if point.startswith(prefix) and point != backup and "/" not in point[len(prefix):]:
            name = point[len(prefix):]
            result.append((f"media:{name}", name, point))
    return result

def disks(volume_list: list[tuple[str, str, str]], mounted: set[str]) -> list[dict]:
    result = []
    for volume_id, label, path in volume_list:
        entry = {"id": volume_id, "label": label, "mounted": path in mounted, "free": None, "total": None}
        if entry["mounted"]:
            try:
                st = os.statvfs(path)
                entry["free"] = st.f_bavail * st.f_frsize
                entry["total"] = st.f_blocks * st.f_frsize
            except OSError:
                pass
        result.append(entry)
    return result

def failed_units(text: str, scope: str) -> list[dict]:
    return [{"unit": u["unit"], "scope": scope} for u in json.loads(text) if u.get("active") == "failed"]
