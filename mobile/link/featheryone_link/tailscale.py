from __future__ import annotations

import http.client
import json
import socket
from urllib.parse import quote

SOCKET = "/run/tailscale/tailscaled.sock"

class LocalAPIError(Exception):
    pass

class _UnixConnection(http.client.HTTPConnection):
    def __init__(self, path: str, timeout: float):
        super().__init__("local-tailscaled.sock", timeout=timeout)
        self._path = path

    def connect(self) -> None:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(self.timeout)
        sock.connect(self._path)
        self.sock = sock

class LocalAPI:
    def __init__(self, path: str = SOCKET, timeout: float = 2.0):
        self._path = path
        self._timeout = timeout

    def whois(self, ip: str, port: int) -> dict | None:
        addr = f"[{ip}]:{port}" if ":" in ip else f"{ip}:{port}"
        status, data = self._get("/localapi/v0/whois?addr=" + quote(addr, safe=""))
        if status == 404:
            return None
        return data

    def status(self) -> dict:
        return self._get("/localapi/v0/status")[1]

    def _get(self, path: str) -> tuple[int, dict | None]:
        conn = _UnixConnection(self._path, self._timeout)
        try:
            conn.request("GET", path)
            resp = conn.getresponse()
            body = resp.read()
        except OSError as e:
            raise LocalAPIError(f"LocalAPI unreachable: {e}") from e
        finally:
            conn.close()
        if resp.status == 404:
            return 404, None
        if resp.status != 200:
            raise LocalAPIError(f"LocalAPI answered {resp.status} on {path.split('?')[0]}")
        try:
            return 200, json.loads(body)
        except ValueError as e:
            raise LocalAPIError("LocalAPI returned invalid JSON") from e
