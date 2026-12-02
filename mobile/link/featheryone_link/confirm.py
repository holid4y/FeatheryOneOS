from __future__ import annotations

import secrets
import threading
import time

from .server import ApiError

TTL = 30

class Confirmations:
    def __init__(self, *, clock=time.monotonic):
        self._clock = clock
        self._lock = threading.Lock()
        self._pending: dict[str, tuple[str, str, float]] = {}

    def prepare(self, device_id: str, action: str) -> str:
        nonce = secrets.token_urlsafe(16)
        now = self._clock()
        with self._lock:
            self._pending = {n: p for n, p in self._pending.items() if p[2] > now}
            self._pending[nonce] = (device_id, action, now + TTL)
        return nonce

    def consume(self, device_id: str, action: str, nonce) -> None:
        if not isinstance(nonce, str) or not nonce:
            raise ApiError(400, "bad_request", "Missing confirmation (nonce).")
        with self._lock:
            entry = self._pending.pop(nonce, None)
        if entry is None or entry[2] <= self._clock():
            raise ApiError(410, "expired", "The confirmation expired. Confirm again.")
        if entry[:2] != (device_id, action):
            raise ApiError(403, "forbidden", "This confirmation does not apply to this action.")
