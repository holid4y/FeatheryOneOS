from __future__ import annotations

import json
import os
import socket
from pathlib import Path

from ..server import ApiError

GAME_TAGS = {"pc-game", "pc-game*"}
SHELL_IPC = ["qs", "-c", "caelestia", "ipc", "call"]
WAYWALLEN = ["org.waywallen.waywallen.Daemon", "/org/waywallen/waywallen/Daemon",
             "org.waywallen.waywallen.Daemon1"]
WAYWALLEN_CALL = ["busctl", "--user", "call", *WAYWALLEN]

def game_window(clients_json: str) -> dict | None:
    for client in json.loads(clients_json):
        if client.get("mapped") and GAME_TAGS & set(client.get("tags") or []):
            return {"title": client.get("title") or client.get("class") or "", "class": client.get("class", ""),
                    "pid": client.get("pid")}
    return None

def process_started(pid, proc: Path = Path("/proc")) -> float | None:
    try:
        stat = (proc / str(int(pid)) / "stat").read_text()
        ticks = int(stat[stat.rindex(")") + 2:].split()[19])
        btime = next(int(line.split()[1]) for line in (proc / "stat").read_text().splitlines() if line.startswith("btime "))
        return btime + ticks / os.sysconf("SC_CLK_TCK")
    except (OSError, ValueError, TypeError, IndexError, StopIteration):
        return None

class Desktop:
    def __init__(self, runner, hypr_dir: Path):
        self.runner = runner
        self.hypr_dir = hypr_dir
        self._signature: str | None = None
        self._version: str | None = None

    def _hypr(self, command: str) -> str | None:
        candidates = [self._signature] if self._signature else []
        try:
            found = sorted(self.hypr_dir.iterdir(), key=lambda d: d.stat().st_mtime, reverse=True)
            candidates += [d.name for d in found if d.name != self._signature]
        except OSError:
            pass
        for signature in candidates:
            try:
                answer = _ask(self.hypr_dir / signature / ".socket.sock", command)
            except OSError:
                continue
            self._signature = signature
            return answer
        self._signature = None
        return None

    def clients(self) -> tuple[bool, dict | None]:
        answer = self._hypr("j/clients")
        if answer is None:
            return False, None
        try:
            return True, game_window(answer)
        except ValueError:
            return False, None

    def version(self) -> str | None:
        if self._version is None:
            try:
                self._version = json.loads(self._hypr("j/version") or "")["version"]
            except (ValueError, KeyError, TypeError):
                return None
        return self._version

    def start_shell_state(self):
        return self.runner.start(SHELL_IPC + ["lock", "isLocked"])

    @staticmethod
    def shell_result(running) -> dict:
        result = running.result()
        if not result.ok:
            return {"shell": False, "locked": None}
        answer = result.out.strip()
        return {"shell": True, "locked": answer == "true" if answer in ("true", "false") else None}

    def shell_state(self) -> dict:
        return self.shell_result(self.start_shell_state())

    def start_waywallen_check(self):
        return self.runner.start(["busctl", "--user", "get-property", *WAYWALLEN, "Version"])

    def lock(self) -> None:
        self._must(SHELL_IPC + ["lock", "lock"], "Caelestia did not respond to the lock request.")

    def wallpaper(self, direction: str) -> None:
        method = {"next": "Next", "previous": "Previous"}[direction]
        self._must(WAYWALLEN_CALL + [method], "Waywallen did not respond.")

    def _must(self, argv: list[str], message: str) -> None:
        if not self.runner.run(argv, timeout=5).ok:
            raise ApiError(503, "unavailable", message)

def _ask(path: Path, command: str, timeout: float = 2.0) -> str:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(timeout)
        sock.connect(str(path))
        sock.sendall(command.encode())
        chunks = []
        while data := sock.recv(65536):
            chunks.append(data)
    return b"".join(chunks).decode(errors="replace")
