"""Desktop programs called by the service: fixed argv, no shell and with a deadline.

`start` does not wait for the program: /v1/status launches them all at once and the total
time stays close to the slowest one instead of the sum.
"""
from __future__ import annotations

import os
import subprocess
import threading
import time
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class Result:
    code: int | None   # None: timed out or the program does not exist
    out: str
    err: str

    @property
    def ok(self) -> bool:
        return self.code == 0


class Running:
    def __init__(self, proc: subprocess.Popen | None, deadline: float, error: str = ""):
        self._proc = proc
        self._deadline = deadline
        self._error = error

    def done(self) -> bool:
        return self._proc is None or self._proc.poll() is not None

    def result(self) -> Result:
        if self._proc is None:
            return Result(None, "", self._error)
        try:
            out, err = self._proc.communicate(timeout=max(0.0, self._deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            self._proc.kill()
            self._proc.communicate()
            return Result(None, "", "timed out")
        return Result(self._proc.returncode, out.decode(errors="replace"), err.decode(errors="replace"))


def child_env(home: Path) -> dict[str, str]:
    """Environment of the called programs: the service's own, with a fixed PATH and without the
    socket activation variables."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("LISTEN_")}
    env["PATH"] = f"{home}/.local/bin:/usr/local/bin:/usr/bin:/bin"
    return env


class Runner:
    def __init__(self, env: dict[str, str]):
        self.env = env

    def start(self, argv: list[str], timeout: float = 2.0, extra_env: dict[str, str] | None = None) -> Running:
        env = {**self.env, **extra_env} if extra_env else self.env
        try:
            proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, env=env)
        except OSError as e:
            return Running(None, 0, f"{argv[0]}: {e.strerror}")
        return Running(proc, time.monotonic() + timeout)

    def run(self, argv: list[str], timeout: float = 2.0, extra_env: dict[str, str] | None = None) -> Result:
        return self.start(argv, timeout, extra_env).result()

    def detach(self, argv: list[str]) -> None:
        """Launch without waiting (notifications). A thread reaps the process when it exits."""
        try:
            proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                    stderr=subprocess.DEVNULL, env=self.env)
        except OSError:
            return
        threading.Thread(target=proc.wait, daemon=True).start()
