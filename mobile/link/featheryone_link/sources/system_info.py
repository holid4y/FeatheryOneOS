from __future__ import annotations

import json
import re
import platform
import time
from pathlib import Path

from ..server import ApiError
from . import updates

SNAPSHOT_FILE = Path("/run/featheryone/snapshots.json")
UPDATE_LOG = Path("/run/featheryone/update.log")
SYSTEM_UPDATES = Path("/var/lib/featheryone/system-updates.json")
UPDATE_UNIT = "featheryone-update.service"
CHECK_UNIT = "featheryone-update-check.service"
NOBARA_STATUS = {
    "idle": "No system update in progress.",
    "unchanged": "System packages are up to date.",
    "preparing": "Downloading and preparing the system update.",
    "ready": "System update prepared.",
    "scheduled": "The system update installs on the next restart.",
    "installing": "Installing the system update.",
    "validating": "Verifying the updated system.",
    "awaiting-boot": "Installation finished: restart so the system can verify the boot.",
    "installing-live": "Installing the app updates.",
    "validating-live": "Verifying the app updates.",
    "live-complete": "Apps updated. Those that were open use the new version when reopened.",
    "complete": "System update finished and verified at boot.",
    "failed": "The last system update failed.",
    "interrupted": "A system update was interrupted. See nobara-sync recovery-report on the PC.",
    "recovering": "Rolling back to the previous system.",
    "recovered": "The previous system was restored; the update did not finish.",
}
STEPS = [
    ("FEATHERYONE_PHASE check", "Looking for what is left to update"),
    ("Checking the installed application updates", "Checking installed packages"),
    ("dnf5 --disable-repo", "Checking installed packages"),
    ("Updating app/", "Updating Flatpaks"),
    ("Updating runtime/", "Updating Flatpaks"),
    ("Upgrading ", "Installing packages"),
    ("Running transaction", "Installing packages"),
    ("Installing", "Installing packages"),
    ("Downloading", "Downloading packages"),
    ("Preparing", "Downloading and preparing the update"),
    ("FEATHERYONE_PHASE update", "Starting"),
]
STEPS.insert(1, ("Installation requires a restart", "Scheduling the rest for the next boot"))
DOWNLOAD = re.compile(r"Downloaded ([\d.]+) of ([\d.]+) MiB \((\d+)%\)")
VERSIONS_TTL = 600.0
RESTARTABLE = {"bluetooth": "Bluetooth", "rede": "network", "tailscale": "Tailscale"}
RESTART_NOTES = {
    "bluetooth": "Wireless headsets and controllers disconnect for a few seconds.",
    "rede": "The PC network drops for a few seconds; the app loses the connection and reconnects by itself.",
    "tailscale": "The PC's Tailscale restarts; the app loses the connection for a few seconds and reconnects by itself.",
}

def system_updates() -> dict:
    try:
        data = json.loads(SYSTEM_UPDATES.read_text())
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) and data.get("schema") == 1 else {}

def failure_reason(lines: list[str]) -> str | None:
    body = [l for l in lines if not l.startswith(("start ", "end "))]
    for line in reversed(body):
        if "failed" in line.lower() or "error" in line.lower() or "erro" in line.lower():
            return line[:300]
    return body[-1][:300] if body else None

def current_step(lines: list[str]) -> str | None:
    relevant = [l for l in lines if l.strip() and not l.startswith((" ", "\t", "- "))]
    for line in reversed(relevant[-40:]):
        download = DOWNLOAD.search(line)
        if download:
            done, total, percent = download.groups()
            return f"Downloading packages: {percent}% of {float(total) / 1024:.1f} GB"
        for marker, text in STEPS:
            if marker in line:
                return text
    return None

def _start(unit: str, *, wait: bool = True) -> list[str]:
    return ["systemctl", "--no-ask-password", *([] if wait else ["--no-block"]), "start", unit]

class SystemInfo:
    def __init__(self, runner, feathery: str, desktop, *, os_release: Path = Path("/etc/os-release"),
                 clock=time.monotonic, updates_file: Path | None = None, pending_file: Path | None = None):
        self.runner = runner
        self.updates_file = updates_file
        self.pending_file = pending_file
        self.feathery = feathery
        self.desktop = desktop
        self.os_release = os_release
        self._clock = clock
        self._versions: tuple[float, dict] | None = None

    def _refresh_snapshots(self) -> None:
        self.runner.run(_start("featheryone-snapshot-status.service"), timeout=30)

    def status(self) -> dict:
        self._refresh_snapshots()
        result = self.runner.run([self.feathery, "status", "--json"], timeout=10)
        if not result.ok:
            raise ApiError(503, "unavailable", "feathery did not respond.")
        try:
            data = json.loads(result.out)
        except ValueError:
            raise ApiError(503, "unavailable", "feathery sent a response the service does not understand.") from None
        if data.get("schema") != 1:
            raise ApiError(503, "unavailable", "Unknown feathery status --json version.")
        return data

    def snapshots(self) -> dict:
        self._refresh_snapshots()
        try:
            items = json.loads(SNAPSHOT_FILE.read_text())
        except (OSError, ValueError):
            raise ApiError(503, "unavailable", "The snapshot list is not available.") from None
        return {"items": [{"id": s.get("name"), "created": s.get("created"), "tags": s.get("tags") or [],
                           "note": s.get("comments") or "", "kind": s.get("kind")} for s in items]}

    def create_snapshot(self) -> None:
        result = self.runner.run(_start("featheryone-snapshot-mobile.service", wait=False), timeout=10)
        if not result.ok:
            raise ApiError(409, "conflict", f"The PC refused the snapshot: {result.err.strip()[:200] or 'no details'}")

    def _unit_state(self, unit: str) -> str:
        result = self.runner.run(["systemctl", "show", "-p", "ActiveState", "--value", unit], timeout=3)
        return result.out.strip() if result.ok else "unknown"

    def update_state(self) -> dict:
        state = self._unit_state(UPDATE_UNIT)
        check_state = self._unit_state(CHECK_UNIT)
        try:
            lines = UPDATE_LOG.read_text(errors="replace").splitlines()
        except OSError:
            lines = []
        outcome = None
        for line in reversed(lines):
            if line.startswith("NOBARA_UPDATE_RESULT "):
                try:
                    outcome = json.loads(line.split(" ", 1)[1])
                except ValueError:
                    pass
                break
        finished = next((l for l in reversed(lines) if l.startswith("end ")), None)
        exit_code = finished.rsplit(" ", 1)[-1] if finished else None
        system = system_updates()
        clean = [l.split(" INFO ", 1)[-1].strip() for l in lines
                 if l.strip() and not l.startswith(("NOBARA_UPDATE_RESULT", "FEATHERYONE_PHASE"))]
        running = state in ("active", "activating")
        checking = check_state in ("active", "activating")
        if running:
            last_phase = next((l.split()[-1] for l in reversed(lines) if l.startswith("FEATHERYONE_PHASE")), "")
            phase = "checking" if last_phase == "check" else "updating"
        elif checking:
            phase = "checking"
        elif state == "failed" or (exit_code is not None and exit_code != "0"):
            phase = "failed"
        elif (outcome or {}).get("reboot_required") or (system.get("nobara") or {}).get("reboot_required"):
            phase = "reboot"
        elif finished:
            phase = "done"
        else:
            phase = "idle"
        nobara = system.get("nobara") or {}
        return {"state": state, "running": running, "phase": phase, "step": current_step(lines) if running else None,
                "log": clean[-30:], "result": outcome, "finished": finished,
                "error": failure_reason(clean) if phase == "failed" else None,
                "check": {"running": checking, "checked": system.get("checked"), "packages": len(system.get("packages") or []),
                          "error": system.get("error")},
                "system": {"status": nobara.get("status"), "text": NOBARA_STATUS.get(nobara.get("status", ""), nobara.get("message")),
                           "reboot_required": bool(nobara.get("reboot_required"))} if nobara else None,
                "available": updates.available(self.updates_file, self.pending_file) if self.updates_file else []}

    def start_update(self) -> None:
        if self._unit_state(CHECK_UNIT) in ("active", "activating"):
            raise ApiError(409, "conflict", "The PC is checking for updates; try again shortly.")
        result = self.runner.run(_start(UPDATE_UNIT, wait=False), timeout=10)
        if not result.ok:
            raise ApiError(409, "conflict", f"The PC refused the update: {result.err.strip()[:200] or 'no details'}")

    def check_updates(self) -> None:
        if self._unit_state(UPDATE_UNIT) in ("active", "activating"):
            raise ApiError(409, "conflict", "An update is running; it checks again when it finishes.")
        result = self.runner.run(_start(CHECK_UNIT, wait=False), timeout=10)
        if not result.ok:
            raise ApiError(409, "conflict", f"The PC refused the check: {result.err.strip()[:200] or 'no details'}")

    def restart(self, name: str) -> None:
        if name not in RESTARTABLE:
            raise ApiError(404, "not_found", "That service cannot be restarted from the app.")
        result = self.runner.run(_start(f"featheryone-restart-{name}.service", wait=False), timeout=10)
        if not result.ok:
            raise ApiError(409, "conflict", f"The PC refused: {result.err.strip()[:200] or 'no details'}")

    def versions(self) -> dict:
        now = self._clock()
        if self._versions and now - self._versions[0] < VERSIONS_TTL:
            return self._versions[1]
        release = {}
        try:
            for line in self.os_release.read_text().splitlines():
                key, _, value = line.partition("=")
                release[key] = value.strip().strip('"')
        except OSError:
            pass

        def first_line(argv: list[str]) -> str | None:
            result = self.runner.run(argv, timeout=5)
            return result.out.strip().splitlines()[0] if result.ok and result.out.strip() else None

        quickshell = first_line(["qs", "--version"])
        secure = first_line(["mokutil", "--sb-state"])
        mesa = first_line(["rpm", "-q", "--qf", "%{VERSION}\\n", "mesa-dri-drivers.x86_64"])
        info = {
            "system": release.get("PRETTY_NAME") or release.get("NAME"),
            "kernel": platform.release(),
            "hyprland": self.desktop.version(),
            "quickshell": quickshell.split(" (")[0].removeprefix("Quickshell ").strip() if quickshell else None,
            "mesa": mesa if mesa and "not installed" not in mesa else None,
            "secure_boot": None if secure is None else "enabled" in secure.lower(),
        }
        self._versions = (now, info)
        return info
