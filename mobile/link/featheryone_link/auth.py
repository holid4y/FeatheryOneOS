from __future__ import annotations

import fcntl
import hashlib
import hmac
import json
import os
import secrets
import threading
import time
from dataclasses import asdict, dataclass, replace
from datetime import datetime
from pathlib import Path

from . import log
from .server import ApiError
from .tailscale import LocalAPIError

FILE_VERSION = 1

@dataclass(frozen=True)
class Peer:
    node: str
    name: str
    user: int
    os: str

class Identity:
    def __init__(self, api, *, ttl: float = 60.0, clock=time.monotonic):
        self._api = api
        self._ttl = ttl
        self._clock = clock
        self._lock = threading.Lock()
        self._cache: dict[str, tuple[float, Peer | None]] = {}
        self._self: dict | None = None

    def peer(self, ip: str, port: int) -> Peer | None:
        now = self._clock()
        with self._lock:
            hit = self._cache.get(ip)
        if hit and now - hit[0] < self._ttl:
            return hit[1]
        try:
            who = self._api.whois(ip, port)
        except LocalAPIError as e:
            raise ApiError(503, "unavailable", "The PC's Tailscale did not respond.") from e
        peer = None
        if who:
            node = who.get("Node") or {}
            peer = Peer(node=node.get("StableID", ""),
                        name=node.get("Name", "").split(".")[0],
                        user=(who.get("UserProfile") or {}).get("ID", -1),
                        os=(node.get("Hostinfo") or {}).get("OS", ""))
        with self._lock:
            self._cache[ip] = (now, peer)
        return peer

    def owner(self) -> int:
        return self._self_info()["UserID"]

    def host_names(self) -> set[str]:
        me = self._self_info()
        names = set(me.get("TailscaleIPs") or [])
        if me.get("DNSName"):
            names.add(me["DNSName"].rstrip("."))
        if me.get("HostName"):
            names.add(me["HostName"].lower())
        return names

    def connection(self, node: str) -> dict | None:
        try:
            peers = (self._api.status().get("Peer") or {}).values()
        except LocalAPIError:
            return None
        for p in peers:
            if p.get("ID") == node:
                direct = bool(p.get("CurAddr"))
                return {"direct": direct, "relay": None if direct else (p.get("Relay") or None)}
        return None

    def _self_info(self) -> dict:
        if self._self is None:
            try:
                self._self = self._api.status()["Self"]
            except (LocalAPIError, KeyError) as e:
                raise ApiError(503, "unavailable", "The PC's Tailscale did not respond.") from e
        return self._self

@dataclass(frozen=True)
class Device:
    id: str
    name: str
    node: str
    node_name: str
    token_sha256: str
    scopes: tuple[str, ...]
    created: str
    last_seen: str | None = None

    def public(self) -> dict:
        data = asdict(self)
        del data["token_sha256"]
        data["scopes"] = list(self.scopes)
        return data

def _hash(token: str) -> str:
    return hashlib.sha256(token.encode()).hexdigest()

def token_matches(device: Device, token: str) -> bool:
    return hmac.compare_digest(_hash(token), device.token_sha256)

def now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")

class DeviceStore:

    def __init__(self, path: Path):
        self.path = path
        self._lock = threading.Lock()
        self._stamp: tuple | None = None
        self._devices: list[Device] = []
        self._seen: dict[str, str] = {}

    def list(self) -> list[Device]:
        with self._lock:
            self._reload()
            return [replace(d, last_seen=self._seen[d.id]) if d.id in self._seen else d
                    for d in self._devices]

    def get_by_node(self, node: str) -> Device | None:
        return next((d for d in self.list() if d.node == node), None)

    def add(self, name: str, node: str, node_name: str, scopes: tuple[str, ...]) -> tuple[Device, str]:
        token = secrets.token_urlsafe(32)
        device = Device(id=secrets.token_hex(4), name=name, node=node, node_name=node_name,
                        token_sha256=_hash(token), scopes=tuple(scopes), created=now_iso())
        self._mutate(lambda devices: [d for d in devices if d.node != node] + [device])
        return device, token

    def set_scopes(self, device_id: str, scopes: tuple[str, ...]) -> Device | None:
        changed = []

        def change(devices):
            out = []
            for d in devices:
                if d.id == device_id:
                    d = replace(d, scopes=tuple(scopes))
                    changed.append(d)
                out.append(d)
            return out

        self._mutate(change)
        return changed[0] if changed else None

    def revoke(self, device_id: str) -> Device | None:
        removed = []

        def change(devices):
            removed.extend(d for d in devices if d.id == device_id)
            return [d for d in devices if d.id != device_id]

        self._mutate(change)
        return removed[0] if removed else None

    def seen(self, device_id: str, when: str | None = None) -> None:
        with self._lock:
            self._seen[device_id] = when or now_iso()

    def flush(self) -> None:
        with self._lock:
            pending, self._seen = self._seen, {}
        if pending:
            self._mutate(lambda devices: [replace(d, last_seen=pending.get(d.id, d.last_seen))
                                          for d in devices])

    def _reload(self) -> None:
        try:
            st = self.path.stat()
        except FileNotFoundError:
            self._stamp, self._devices = None, []
            return
        stamp = (st.st_ino, st.st_mtime_ns, st.st_size)
        if stamp != self._stamp:
            self._devices = self._read()
            self._stamp = stamp

    def _read(self) -> list[Device]:
        try:
            data = json.loads(self.path.read_text())
            return [Device(**{**d, "scopes": tuple(d["scopes"])}) for d in data["devices"]]
        except FileNotFoundError:
            return []
        except (ValueError, KeyError, TypeError) as e:
            log.error(f"{self.path} unreadable, no device accepted until fixed: {e}")
            return []

    def _mutate(self, change) -> None:
        folder = self.path.parent
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        os.chmod(folder, 0o700)
        with self._lock, open(folder / ".devices.lock", "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            devices = change(self._read())
            payload = {"version": FILE_VERSION,
                       "devices": [{**asdict(d), "scopes": list(d.scopes)} for d in devices]}
            tmp = folder / f".devices.{os.getpid()}.tmp"
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w") as f:
                json.dump(payload, f, ensure_ascii=False, indent=2)
                f.write("\n")
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, self.path)
            self._stamp = None
            self._reload()

class RateLimiter:

    def __init__(self, clock=time.monotonic):
        self._clock = clock
        self._lock = threading.Lock()
        self._buckets: dict[str, tuple[float, float]] = {}

    def wait_time(self, key: str, *, rate: float, burst: int) -> float:
        now = self._clock()
        with self._lock:
            tokens, last = self._buckets.get(key, (float(burst), now))
            tokens = min(float(burst), tokens + (now - last) * rate)
            if tokens >= 1:
                self._buckets[key] = (tokens - 1, now)
                return 0.0
            self._buckets[key] = (tokens, now)
            if len(self._buckets) > 1000:
                self._buckets = {k: v for k, v in self._buckets.items() if now - v[1] < 300}
            return (1 - tokens) / rate
