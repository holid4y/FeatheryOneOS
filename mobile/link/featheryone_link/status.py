"""Builds /v1/status: one request feeds the whole Home screen.

External programs are launched all at once and the /proc and /sys reads happen while they
run. What changes slowly (shell, failed services, Waywallen, Hyprland version) is cached for
30 s, because `qs` alone costs ~30 ms of CPU per call.
"""
from __future__ import annotations

import json
import time
from datetime import datetime

from .auth import Peer
from .config import Paths
from .server import ApiError
from .sources import gpu, system, updates
from .sources.audio import Audio
from .sources.desktop import Desktop, process_started
from .sources.replay import Replay

SLOW_TTL = 30.0
FAILED = ["list-units", "--failed", "--output=json", "--no-pager"]
# The backup changes at most hourly; asking feathery every 10 min is plenty.
BACKUP_TTL = 600.0
BACKUP_RETRY = 60.0
BACKUP_FIRST_WAIT = 0.5
BACKUP_LATE_HOURS = 36
BACKUP_NAMES = {("backup", "disco"): "Mirror on disk", ("backup", "servidor"): "Mirror on server",
                ("home_backup", "disco"): "Home on disk", ("home_backup", "servidor"): "Home on server"}


class StatusCollector:
    def __init__(self, *, paths: Paths, runner, identity, desktop: Desktop, audio, replay: Replay,
                 theme, cpu: system.CpuMeter, power=None, clock=time.monotonic, sleep=time.sleep,
                 wall=datetime.now):
        self.paths = paths
        self.runner = runner
        self.identity = identity
        self.desktop = desktop
        self.audio = audio
        self.power = power
        self.replay = replay
        self.theme = theme
        self.cpu = cpu
        self._clock = clock
        self._sleep = sleep
        self._wall = wall
        self._slow: dict | None = None
        self._slow_at = 0.0
        self._backup: dict | None = None
        self._backup_at = 0.0
        self._backup_tried: float | None = None
        self._backup_running = None

    def collect(self, peer: Peer) -> dict:
        window = None
        if self.cpu.needs_window():
            self.cpu.mark()
            window = self._clock()

        audio_reads = self.audio.start_reads()
        replay_active = self.replay.start_active()
        slow = self._start_slow()

        warnings = []
        mounted = system.mount_points(self.paths.proc)
        status = {
            "time": datetime.now().astimezone().isoformat(timespec="seconds"),
            "connection": self.identity.connection(peer.node),
            "memory": system.memory(self.paths.proc),
            "gpu": gpu.gpus(self.paths.sys, self.paths.pci_ids),
            "disks": system.disks(system.volumes(mounted, backup=self.backup_mount(),
                                                 media_root=str(self.paths.media_root)), mounted),
            "updates": updates.available(self.paths.updates, self.paths.desktop_pending),
            "pc_health": pc_health_problems(self.paths.pc_health, self._wall().timestamp()),
            "theme": {"mode": self.theme.mode(), "revision": self.theme.revision()},
            "backup": self._backup_state(),
            "windows": {"available": self.power.windows_available()} if self.power else None,
        }
        cpu_temp = system.cpu_temp(self.paths.sys)

        ok, game = self.desktop.clients()
        if not ok:
            warnings.append("Hyprland did not respond: open game unknown.")
        if game is not None:
            started = process_started(game.pop("pid", None), self.paths.proc)
            game["started"] = datetime.fromtimestamp(started).astimezone().isoformat(timespec="seconds") if started else None
        status["game"] = game
        status["replay"] = {"active": Replay.active_result(replay_active), "seconds": self.replay.seconds()}
        try:
            audio = Audio.summary(audio_reads)
            status["audio"] = {"volume": audio["volume"], "muted": audio["muted"], "mic_muted": audio["mic_muted"]}
        except ApiError:
            warnings.append("PipeWire did not respond: volume unknown.")
            status["audio"] = {"volume": None, "muted": None, "mic_muted": None}

        slow_state = self._finish_slow(slow)
        if slow_state["failed"] is None:
            warnings.append("systemd did not respond: failed services unknown.")
        status["desktop"] = {"hyprland": slow_state["hyprland"], "shell": slow_state["shell"],
                             "locked": slow_state["locked"], "wallpaper_daemon": slow_state["wallpaper_daemon"]}
        status["services_failed"] = slow_state["failed"]

        if window is not None:
            self._sleep(max(0.0, system.CpuMeter.WINDOW - (self._clock() - window)))
        status["cpu"] = {"usage": self.cpu.usage(), "temp": cpu_temp}
        status["warnings"] = warnings
        status["health"] = health(status)
        return status

    def _backup_state(self) -> dict | None:
        """Latest result of feathery status --json, which runs in parallel; the answer is picked up
        on the next refresh. Only the first one, with the service freshly woken up, waits for it
        for up to half a second (it takes about 90 ms), so the Home screen does not open with the
        backup blank."""
        now = self._clock()
        self._take_backup(now)
        stale = self._backup is None or now - self._backup_at > BACKUP_TTL
        may_retry = self._backup_tried is None or now - self._backup_tried > BACKUP_RETRY
        if self._backup_running is None and stale and may_retry:
            self._backup_tried = now
            self._backup_running = self.runner.start(
                [self.paths.feathery, "status", "--json", "--only", "backup,home_backup"], timeout=20)
        if self._backup is None and self._backup_running is not None:
            waited = 0.0
            while not self._backup_running.done() and waited < BACKUP_FIRST_WAIT:
                self._sleep(0.02)
                waited += 0.02
            self._take_backup(now)
        return self._backup

    def _take_backup(self, now: float) -> None:
        if self._backup_running is not None and self._backup_running.done():
            result = self._backup_running.result()
            self._backup_running = None
            parsed = backup_summary(result.out, self._wall()) if result.ok else None
            if parsed is not None:
                self._backup, self._backup_at = parsed, now

    def backup_mount(self) -> str | None:
        try:
            value = json.loads(self.paths.feathery_local.read_text()).get("disk_mount")
        except (OSError, ValueError, AttributeError):
            return None
        return value if isinstance(value, str) and value.startswith("/") else None

    def _start_slow(self) -> dict | None:
        if self._slow is not None and self._clock() - self._slow_at < SLOW_TTL:
            return None
        pending = {
            "shell": self.desktop.start_shell_state(),
            "failed_system": self.runner.start(["systemctl", *FAILED]),
            "failed_user": self.runner.start(["systemctl", "--user", *FAILED]),
            "waywallen": self.desktop.start_waywallen_check(),
        }
        return pending

    def _finish_slow(self, pending: dict | None) -> dict:
        if pending is None:
            return self._slow
        failed: list | None = []
        for key, scope in (("failed_system", "system"), ("failed_user", "user")):
            result = pending[key].result()
            try:
                units = system.failed_units(result.out, scope) if result.ok else None
            except (ValueError, KeyError, TypeError):
                units = None
            if units is None:
                failed = None
                break
            failed.extend(units)
        state = {**Desktop.shell_result(pending["shell"]), "failed": failed, "hyprland": self.desktop.version(),
                 "wallpaper_daemon": pending["waywallen"].result().ok}
        self._slow, self._slow_at = state, self._clock()
        return state


def backup_summary(text: str, now: datetime) -> dict | None:
    try:
        data = json.loads(text)
    except ValueError:
        return None
    if data.get("schema") != 1:
        return None
    items = []
    for (part, dest), name in BACKUP_NAMES.items():
        entry = (data.get(part) or {}).get(dest)
        if entry is None:
            continue
        last_ok = entry.get("last_ok")
        age = None
        if last_ok:
            try:
                age = (now - datetime.fromisoformat(last_ok)).total_seconds() / 3600
            except ValueError:
                age = None
        items.append({"name": name, "last_ok": last_ok, "error": entry.get("last_error"),
                      "late": age is None or age > BACKUP_LATE_HOURS, "optional": bool(entry.get("optional"))})
    if not items:
        return None
    oks = [i["last_ok"] for i in items if i["last_ok"]]
    # An optional destination (backup.serverOptional in feathery) shows in the detail but does not ask for attention.
    return {"last_ok": max(oks) if oks else None, "items": items,
            "late": any((i["late"] or i["error"]) and not i["optional"] for i in items)}


# From lightest to most severe. "level" keeps the three old values for apps that do not know
# "severity" yet: info asks for nothing (ok), warning asks for attention, error and critical are failures.
SEVERITIES = ["ok", "info", "warning", "error", "critical"]
# The text of the failed-unit findings (kind "unit") in pc-health and in the core.
UNIT_PREFIX = "Service failed: "
LEGACY_LEVEL = {"ok": "ok", "info": "ok", "warning": "attention", "error": "failed", "critical": "failed"}
# The pc-health check runs every 6 h; a report older than that is no longer valid.
PC_HEALTH_MAX_AGE = 7 * 3600


def pc_health_problems(path, now: float) -> list[dict]:
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError):
        return []
    if not isinstance(data, dict) or now - float(data.get("time") or 0) > PC_HEALTH_MAX_AGE:
        return []
    return [{"severity": p["level"], "text": p["text"], "kind": p.get("kind") or ""}
            for p in data.get("problems") or []
            if isinstance(p, dict) and p.get("level") in SEVERITIES[2:] and p.get("text")]


def health(status: dict) -> dict:
    """Each reason with its severity.

    info: ordinary news (update available, reboot to finish an update).
    warning: deserves attention but nothing is broken (late backup, nearly full disk, unmounted HDD).
    error: something failed or stopped working (failed service, unresponsive shell, full disk).
    critical: needs immediate action (pc-health found a disk error, a missing GPU, a hardware fault).
    """
    items: list[dict] = []

    def add(severity: str, text: str) -> None:
        items.append({"severity": severity, "text": text})

    units = status.get("services_failed") or []
    failing = {u["unit"] for u in units}
    pc_health = [
        problem for problem in status.get("pc_health") or []
        # A service that is back up is no longer a problem, even before the next pc-health run.
        if problem.get("kind") != "unit" or problem["text"].removeprefix(UNIT_PREFIX) in failing
    ]
    for problem in pc_health:
        add(problem["severity"], problem["text"])
    # pc-health already reports space on the system disk and the HDD with its own text: do not repeat it.
    disk_reported = any(problem.get("kind") == "disk" for problem in pc_health)
    if units:
        names = ", ".join(u["unit"] for u in units[:3])
        more = f" and {len(units) - 3} more" if len(units) > 3 else ""
        add("error", f"Failed service: {names}{more}.")
    if status["desktop"]["shell"] is False:
        add("error", "Caelestia is not responding.")
    for disk in status["disks"]:
        if not disk["mounted"]:
            add("warning", f"{disk['label']} is not mounted.")
        elif disk["total"] and not (disk_reported and disk.get("id") in ("system", "backup")):
            free = disk["free"] / disk["total"]
            if free < 0.10:
                add("error" if free < 0.03 else "warning",
                    f"Low space on {disk['label']}: {round(100 * free)}% free.")
    backup = status.get("backup")
    if backup and backup.get("late"):
        broken = [i["name"] for i in backup["items"] if (i["late"] or i["error"]) and not i["optional"]]
        add("warning", "Backup is late: " + ", ".join(broken) + ".")
    for text in updates.notices(status.get("updates") or []):
        add("info", text)

    items.sort(key=lambda i: -SEVERITIES.index(i["severity"]))
    severity = items[0]["severity"] if items else "ok"
    return {"level": LEGACY_LEVEL[severity], "severity": severity,
            "reasons": [i["text"] for i in items if i["severity"] != "info"],
            "notices": [i["text"] for i in items if i["severity"] == "info"],
            "items": items}
