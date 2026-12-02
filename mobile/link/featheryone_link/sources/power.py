from __future__ import annotations

import re
import time
from pathlib import Path

from .. import log
from ..server import ApiError

METHODS = {"poweroff": "PowerOff", "reboot": "Reboot"}
ACTIONS = ("poweroff", "reboot", "windows")
WINDOWS_ENTRY = re.compile(r"^Boot[0-9A-Fa-f]{4}\*? Windows Boot Manager", re.M)
WINDOWS_TTL = 600.0
SWITCH_UNIT = "featheryone-switch-windows"

def _logind(method: str) -> list[str]:
    return ["busctl", "call", "org.freedesktop.login1", "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager", method, "b", "false"]

def _start_unit(unit: str) -> list[str]:
    return ["systemctl", "--no-ask-password", "start", unit]

class Power:
    def __init__(self, runner, launcher: str, *, clock=time.monotonic):
        self.runner = runner
        self.launcher = launcher
        self._clock = clock
        self._windows: tuple[float, bool] | None = None

    def run(self, action: str) -> None:
        result = self.runner.run(_logind(METHODS[action]), timeout=10)
        if not result.ok:
            detail = result.err.strip()[:200] or "no details"
            raise ApiError(409, "conflict", f"The PC refused: {detail}")

    def windows_available(self) -> bool:
        now = self._clock()
        if self._windows is not None and now - self._windows[0] < WINDOWS_TTL:
            return self._windows[1]
        result = self.runner.run(["efibootmgr"], timeout=3)
        found = result.ok and WINDOWS_ENTRY.search(result.out) is not None
        self._windows = (now, found)
        return found

    def switch_windows(self) -> None:
        argv = ["systemd-run", "--user", "--quiet", "--collect", f"--unit={SWITCH_UNIT}",
                self.launcher, "switch-windows"]
        result = self.runner.run(argv, timeout=5)
        if not result.ok:
            detail = result.err.strip()[:200] or "no details"
            raise ApiError(409, "conflict", f"Could not start the switch: {detail}")

def switch_windows(runner, bin_dir: Path, notify) -> bool:
    for argv, timeout in (([str(bin_dir / "os-switch-sync")], 120),
                          ([str(bin_dir / "discord-vc"), "save", "windows"], 30)):
        result = runner.run(argv, timeout=timeout)
        if not result.ok:
            log.warn(f"{Path(argv[0]).name} failed ({result.code}): {result.err.strip()[:200]}")
    runner.run(["sync"], timeout=60)
    bootnext = runner.run(_start_unit("featheryone-bootnext-windows.service"), timeout=30)
    if not bootnext.ok:
        log.error(f"BootNext not set: {bootnext.err.strip()[:300]}")
        notify("The switch to Windows did not happen", "Could not set Windows for the next boot.")
        return False
    reboot = runner.run(_logind("Reboot"), timeout=10)
    if not reboot.ok:
        runner.run(_start_unit("featheryone-bootnext-clear.service"), timeout=30)
        log.error(f"Reboot refused: {reboot.err.strip()[:300]}")
        notify("The switch to Windows did not happen", "The PC refused to reboot; the next boot stays on Linux.")
        return False
    log.info("rebooting into Windows")
    return True
