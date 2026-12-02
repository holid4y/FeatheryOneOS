from __future__ import annotations

import fcntl
import hashlib
import hmac
import json
import os
import re
import secrets
import threading
import time
from dataclasses import dataclass
from pathlib import Path

from .server import ApiError

CODE_TTL = 120
REQUEST_GAP = 30
MAX_ATTEMPTS = 5

_EXPIRED = "No valid code. Request a new code in the app."

@dataclass
class _Pending:
    code: str
    expires: float
    attempts: int = 0

def _new_code() -> str:
    return f"{secrets.randbelow(10**6):06d}"

def _digest(code: str) -> str:
    return hashlib.sha256(code.encode()).hexdigest()

def create_cli_code(path: Path, *, wall=time.time) -> str:
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    code = _new_code()
    tmp = path.with_suffix(".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump({"code_sha256": _digest(code), "expires": wall() + CODE_TTL, "attempts": 0}, f)
    os.replace(tmp, path)
    return code

class Pairing:
    def __init__(self, notify, cli_file: Path, *, clock=time.monotonic, wall=time.time):
        self._notify = notify
        self._cli_file = cli_file
        self._clock = clock
        self._wall = wall
        self._lock = threading.Lock()
        self._pending: dict[str, _Pending] = {}
        self._last_request: dict[str, float] = {}

    def throttle(self, peer) -> None:
        now = self._clock()
        with self._lock:
            last = self._last_request.get(peer.node)
            if last is not None and now - last < REQUEST_GAP:
                wait = int(REQUEST_GAP - (now - last) + 0.999)
                raise ApiError(429, "rate_limited", f"Wait {wait} s before trying again.",
                               {"Retry-After": str(wait)})
            self._last_request[peer.node] = now

    def request(self, peer) -> int:
        self.throttle(peer)
        code = _new_code()
        with self._lock:
            self._pending[peer.node] = _Pending(code, self._clock() + CODE_TTL)
        self._notify("Pair phone", f"{peer.name} wants to pair with this PC. Code: {code}")
        return CODE_TTL

    def confirm(self, peer, code) -> None:
        if not isinstance(code, str) or not re.fullmatch(r"\d{6}", code):
            raise ApiError(400, "bad_request", "The code has 6 digits.")
        now = self._clock()
        with self._lock:
            pending = self._pending.get(peer.node)
            if pending is not None:
                self._check(pending, code, now, lambda: self._pending.pop(peer.node, None))
                return
        self._confirm_cli(code)

    def pending(self) -> bool:
        now = self._clock()
        with self._lock:
            return any(p.expires > now for p in self._pending.values())

    def _check(self, pending: _Pending, code: str, now: float, drop) -> None:
        if now >= pending.expires:
            drop()
            raise ApiError(410, "expired", _EXPIRED)
        if hmac.compare_digest(code, pending.code):
            drop()
            return
        pending.attempts += 1
        if pending.attempts >= MAX_ATTEMPTS:
            drop()
            raise ApiError(410, "expired", "Too many attempts. Request a new code.")
        left = MAX_ATTEMPTS - pending.attempts
        raise ApiError(403, "wrong_code", f"Wrong code. {left} attempts left.")

    def _confirm_cli(self, code: str) -> None:
        try:
            f = open(self._cli_file, "r+")
        except FileNotFoundError:
            raise ApiError(410, "expired", _EXPIRED) from None
        with f:
            fcntl.flock(f, fcntl.LOCK_EX)
            try:
                data = json.load(f)
                pending = _Pending(data["code_sha256"], float(data["expires"]), int(data["attempts"]))
            except (ValueError, KeyError, TypeError):
                raise ApiError(410, "expired", _EXPIRED) from None

            def drop():
                self._cli_file.unlink(missing_ok=True)

            try:
                self._check(pending, _digest(code), self._wall(), drop)
            except ApiError as e:
                if e.code == "wrong_code":
                    f.seek(0)
                    f.truncate()
                    json.dump({"code_sha256": pending.code, "expires": pending.expires,
                               "attempts": pending.attempts}, f)
                raise
