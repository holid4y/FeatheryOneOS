"""HTTP server of featheryone-link.

Serves on the sockets systemd hands over (or ones opened by hand in development mode), one
thread per connection, and exits when idle. The next connection makes systemd start the
service again, so nothing keeps running while the app is closed.
"""
from __future__ import annotations

import json
import os
import selectors
import socket
import struct
import threading
import time
from dataclasses import dataclass, field
from email.message import Message
from http.server import BaseHTTPRequestHandler
from typing import BinaryIO
from urllib.parse import parse_qsl, urlsplit

from . import log

MAX_BODY = 64 * 1024
# One part of a file upload; the app sends large files in several parts.
MAX_UPLOAD = 64 * 1024 * 1024


class ApiError(Exception):
    def __init__(self, status: int, code: str, message: str, headers: dict[str, str] | None = None):
        super().__init__(message)
        self.status = status
        self.code = code
        self.message = message
        self.headers = headers or {}


class BodyStream:
    """Large body (file upload), read in chunks by the route instead of being held in memory."""

    def __init__(self, rfile, size: int):
        self._rfile = rfile
        self.size = size
        self.remaining = size

    def read(self, n: int = 1 << 16) -> bytes:
        if self.remaining <= 0:
            return b""
        data = self._rfile.read(min(n, self.remaining))
        if not data:
            raise ApiError(400, "bad_request", "The body arrived incomplete.")
        self.remaining -= len(data)
        return data


@dataclass
class Request:
    method: str
    path: str
    query: dict[str, str]
    headers: Message
    body: bytes
    peer: tuple[str, int]
    stream: BodyStream | None = None

    def json(self) -> dict:
        if not self.body:
            return {}
        try:
            data = json.loads(self.body)
        except ValueError:
            raise ApiError(400, "bad_request", "The body is not valid JSON.") from None
        if not isinstance(data, dict):
            raise ApiError(400, "bad_request", "The body must be a JSON object.")
        return data


@dataclass
class FileBody:
    """A slice of a file opened by the route; sent with sendfile, and the server closes the file."""
    file: BinaryIO
    offset: int
    length: int


@dataclass
class Response:
    status: int = 200
    payload: object = None
    headers: dict[str, str] = field(default_factory=dict)
    # Non-JSON body: ready-made bytes or a file slice.
    body: bytes | FileBody | None = None
    content_type: str = "application/octet-stream"


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "featheryone-link"
    sys_version = ""
    # Headers and body go out in a single write (the flush comes at the end of each request).
    wbufsize = -1
    disable_nagle_algorithm = True
    error_content_type = "application/json; charset=utf-8"
    error_message_format = '{"error":"http_%(code)d","message":"%(message)s"}'

    def setup(self) -> None:
        # Doubles as the read deadline: a connection idle for longer is closed, so the process
        # can exit even if the app leaves the connection open in the background.
        self.timeout = self.server.keepalive
        # TCP_NODELAY does not exist on the panel's local socket.
        self.disable_nagle_algorithm = self.request.family != socket.AF_UNIX
        super().setup()

    def version_string(self) -> str:
        return self.server_version

    def do_GET(self) -> None:
        self._dispatch()

    def do_POST(self) -> None:
        self._dispatch()

    def do_DELETE(self) -> None:
        self._dispatch()

    def do_PUT(self) -> None:
        self._dispatch()

    def log_message(self, format: str, *args) -> None:
        # No per-request log: the Home screen refreshes every 5 s and would flood the journal.
        pass

    def _dispatch(self) -> None:
        try:
            split = urlsplit(self.path)
            body, stream = self._read_body(split.path)
            query = dict(parse_qsl(split.query, keep_blank_values=True, max_num_fields=32))
        except ApiError as e:
            self.close_connection = True
            self._send(Response(e.status, {"error": e.code, "message": e.message}, e.headers))
            return
        except ValueError:
            self.close_connection = True
            self._send(Response(400, {"error": "bad_request", "message": "Too many parameters."}))
            return
        req = Request(self.command, split.path, query, self.headers, body, self.client_address[:2], stream)
        try:
            resp = self.server.app.handle(req)
        except ApiError as e:
            resp = Response(e.status, {"error": e.code, "message": e.message}, e.headers)
        except Exception:
            log.exception(f"error on {self.command} {split.path}")
            resp = Response(500, {"error": "internal", "message": "Internal error on the PC."})
        if stream is not None and stream.remaining:
            # Unread body left over (error in the middle of an upload): the connection cannot be reused.
            self.close_connection = True
        self._send(resp)
        self.server.touch()

    def _read_body(self, path: str) -> tuple[bytes, BodyStream | None]:
        if "Transfer-Encoding" in self.headers:
            raise ApiError(411, "length_required", "Send the body with Content-Length.")
        lengths = self.headers.get_all("Content-Length") or []
        if not lengths:
            return b"", None
        if len(lengths) > 1 or not lengths[0].isdigit():
            raise ApiError(400, "bad_request", "Invalid Content-Length.")
        size = int(lengths[0])
        if size > MAX_BODY:
            # Large bodies only on upload routes, and the decision is made before reading any byte.
            accepts = getattr(self.server.app, "accepts_upload", None)
            if size <= MAX_UPLOAD and accepts is not None and accepts(self.command, path):
                return b"", BodyStream(self.rfile, size)
            raise ApiError(413, "too_large", "The request body is too large.")
        data = self.rfile.read(size)
        if len(data) != size:
            raise ApiError(400, "bad_request", "The body arrived incomplete.")
        return data, None

    def _send(self, resp: Response) -> None:
        extra = resp.body
        body = b""
        if isinstance(extra, bytes):
            body = extra
        elif extra is None and resp.payload is not None:
            body = json.dumps(resp.payload, ensure_ascii=False, separators=(",", ":")).encode()
        self.send_response(resp.status)
        if extra is not None and resp.status not in (204, 304):
            self.send_header("Content-Type", resp.content_type)
        elif body:
            self.send_header("Content-Type", "application/json; charset=utf-8")
        if resp.status not in (204, 304):
            self.send_header("Content-Length", str(extra.length if isinstance(extra, FileBody) else len(body)))
        if "Cache-Control" not in resp.headers:
            self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        for name, value in resp.headers.items():
            self.send_header(name, value)
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        if isinstance(extra, FileBody):
            self._send_file(extra)
        elif body:
            self.wfile.write(body)

    def _send_file(self, part: FileBody) -> None:
        # socket.sendfile honours the socket timeout: a client stalled longer than the keepalive is dropped.
        try:
            self.wfile.flush()
            if part.length:
                self.connection.sendfile(part.file, part.offset, part.length)
        finally:
            part.file.close()


class Server:
    def __init__(self, app, listeners: list[socket.socket], *, idle_timeout: float = 60.0,
                 keepalive: float = 15.0, max_connections: int = 64, max_per_peer: int = 24):
        self.app = app
        self.keepalive = keepalive
        self._listeners = listeners
        self._idle_timeout = idle_timeout
        self._max_connections = max_connections
        self._max_per_peer = max_per_peer
        self._lock = threading.Lock()
        self._active = 0
        self._per_peer: dict[str, int] = {}
        self._last = time.monotonic()
        # With open connections the loop only checks now and then whether it can exit.
        self.busy_poll = 1.0

    def touch(self) -> None:
        with self._lock:
            self._last = time.monotonic()

    def serve(self) -> None:
        """Serve until idle for idle_timeout seconds with no open connections."""
        selector = selectors.DefaultSelector()
        for sock in self._listeners:
            sock.setblocking(False)
            selector.register(sock, selectors.EVENT_READ)
        try:
            while (wait := self._seconds_until_idle()) is not None:
                for key, _ in selector.select(wait):
                    self._accept(key.fileobj)
        finally:
            selector.close()
            for sock in self._listeners:
                sock.close()

    def _seconds_until_idle(self) -> float | None:
        with self._lock:
            if self._active or not self.app.idle_ok():
                return self.busy_poll
            remaining = self._idle_timeout - (time.monotonic() - self._last)
        return remaining if remaining > 0 else None

    def _accept(self, listener: socket.socket) -> None:
        try:
            conn, addr = listener.accept()
        except (BlockingIOError, InterruptedError):
            return
        except OSError as e:
            log.warn(f"accept failed: {e}")
            return
        if listener.family == socket.AF_UNIX:
            # The local socket (the tablet panel goes through featheryd): only the user themselves.
            if peer_uid(conn) != os.getuid():
                log.warn("local connection from another user refused")
                conn.close()
                return
            addr = (LOCAL_PEER, 0)
        ip = addr[0]
        with self._lock:
            full = self._active >= self._max_connections or self._per_peer.get(ip, 0) >= self._max_per_peer
            if not full:
                self._active += 1
                self._per_peer[ip] = self._per_peer.get(ip, 0) + 1
                self._last = time.monotonic()
        if full:
            log.warn(f"connection refused from {ip}: connection limit")
            conn.close()
            return
        threading.Thread(target=self._serve_connection, args=(conn, addr), daemon=True).start()

    def _serve_connection(self, conn: socket.socket, addr) -> None:
        ip = addr[0]
        try:
            Handler(conn, addr, self)
        except (ConnectionError, TimeoutError):
            pass
        except Exception:
            log.exception(f"error on connection from {ip}")
        finally:
            try:
                conn.shutdown(socket.SHUT_WR)
            except OSError:
                pass
            conn.close()
            with self._lock:
                self._active -= 1
                if self._per_peer[ip] <= 1:
                    del self._per_peer[ip]
                else:
                    self._per_peer[ip] -= 1
                self._last = time.monotonic()


# Address that marks connections from the local socket; no real IP has this form.
LOCAL_PEER = "local"


def peer_uid(conn: socket.socket) -> int:
    """The uid of whoever is on the other end of a Unix socket (SO_PEERCRED)."""
    creds = conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i"))
    return struct.unpack("3i", creds)[1]


def systemd_listeners(env=os.environ, first_fd: int = 3) -> list[socket.socket]:
    """Sockets passed by systemd socket activation (LISTEN_FDS), as in sd_listen_fds."""
    if env.get("LISTEN_PID") != str(os.getpid()):
        return []
    count = int(env.get("LISTEN_FDS", "0"))
    # Programs launched by the service must not think the sockets are theirs.
    for name in ("LISTEN_PID", "LISTEN_FDS", "LISTEN_FDNAMES"):
        env.pop(name, None)
    sockets = []
    for fd in range(first_fd, first_fd + count):
        sock = socket.socket(fileno=fd)
        sock.set_inheritable(False)
        sockets.append(sock)
    return sockets


def open_listeners(addresses: list[str]) -> list[socket.socket]:
    """Open sockets on "ip:port" or "[ipv6]:port", for development mode."""
    sockets = []
    for address in addresses:
        host, sep, port = address.rpartition(":")
        if not sep or not port.isdigit():
            raise ValueError(f"address without a port: {address}")
        host = host.strip("[]")
        family = socket.AF_INET6 if ":" in host else socket.AF_INET
        sockets.append(socket.create_server((host, int(port)), family=family, backlog=64))
    return sockets
