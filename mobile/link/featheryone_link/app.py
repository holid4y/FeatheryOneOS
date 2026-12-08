"""API v1 routes and the authorization of each call."""
from __future__ import annotations

import math
import unicodedata
from dataclasses import dataclass
from typing import Callable, NamedTuple

from . import log
from .auth import Device, DeviceStore, Identity, Peer, RateLimiter, token_matches
from .windows import export_quietly
from .confirm import Confirmations
from .pairing import Pairing
from .server import LOCAL_PEER, ApiError, Request, Response
from .sources.audio import Audio
from .sources.clip_edit import ClipEditor
from .sources.clips import VIDEO, Clips
from .sources.desktop import Desktop
from .sources.files import Files
from .sources.power import ACTIONS as POWER_ACTIONS
from .sources.power import Power
from .sources.replay import Replay
from .sources.system_info import RESTART_NOTES, RESTARTABLE, SystemInfo
from .sources.theme import Theme
from .sources.wallpapers import Wallpapers
from .status import StatusCollector
from .transfer import file_response

API_VERSION = 1
# A pairing gets all of them. A device paired before files.* existed gets them with
# "featheryone-link scopes <id> +files.read +files.write".
SCOPES = ("read", "control", "power", "files.read", "files.write")

# The tablet panel arrives through the local socket, relayed by featheryd, which has already
# checked the tablet's token. It is a fixed device with every scope, not paired over the tailnet.
LOCAL = Peer(node="local", name="panel", user=-1, os="local")
LOCAL_DEVICE = Device(id="panel-local", name="Tablet panel", node="local", node_name="panel",
                      token_sha256="", scopes=SCOPES, created="")


@dataclass
class Call:
    req: Request
    peer: Peer
    device: Device | None
    params: dict[str, str]

    def body(self) -> dict:
        return self.req.json()


@dataclass
class Services:
    status: StatusCollector
    desktop: Desktop
    audio: Audio
    replay: Replay
    theme: Theme
    power: Power
    confirmations: Confirmations
    clips: Clips | None = None
    files: Files | None = None
    system: SystemInfo | None = None
    wallpapers: Wallpapers | None = None
    editor: ClipEditor | None = None


class Route(NamedTuple):
    method: str
    path: tuple[str, ...]
    # None: being a node of the owner is enough (ping); "pair": owner's node without a token;
    # anything else requires a paired device with that scope.
    scope: str | None
    handler: Callable[[Call], object]
    action: bool = False
    # Accepts a large body, read in chunks (file upload).
    upload: bool = False


def _segments(path: str) -> tuple[str, ...]:
    return tuple(path.strip("/").split("/"))


class App:
    def __init__(self, *, identity: Identity, store: DeviceStore, limiter: RateLimiter,
                 pairing: Pairing, notify, services: Services | None = None, link_config=dict):
        self.identity = identity
        self.store = store
        self.limiter = limiter
        self.pairing = pairing
        self.notify = notify
        self.link_config = link_config
        self._routes: list[Route] = []
        self.route("GET", "/v1/ping", None, self.ping)
        self.route("POST", "/v1/pair/request", "pair", self.pair_request)
        self.route("POST", "/v1/pair/confirm", "pair", self.pair_confirm)
        self.route("POST", "/v1/pair/auto", "pair", self.pair_auto)
        self.route("GET", "/v1/devices", "read", self.devices)
        self.route("DELETE", "/v1/devices/{id}", "read", self.revoke_device)
        self.services = services
        if services:
            self._desktop_routes()

    def route(self, method: str, path: str, scope: str | None, handler, *, action: bool = False,
              upload: bool = False) -> None:
        self._routes.append(Route(method, _segments(path), scope, handler, action, upload))

    def accepts_upload(self, method: str, path: str) -> bool:
        try:
            return self._match(method, path)[0].upload
        except ApiError:
            return False

    def idle_ok(self) -> bool:
        # A copy or move in progress keeps the service awake until it finishes.
        files = self.services.files if self.services else None
        return not self.pairing.pending() and not (files and files.busy())

    def close(self) -> None:
        self.store.flush()

    def handle(self, req: Request) -> Response:
        local = req.peer[0] == LOCAL_PEER
        if local:
            if req.headers.get("Origin") is not None:
                raise ApiError(403, "forbidden", "Browser requests are not accepted.")
            peer = LOCAL
        else:
            self._check_origin(req)
            peer = self._peer(req)
        route, params = self._match(req.method, req.path)
        if req.stream is not None and not route.upload:
            raise ApiError(413, "too_large", "The request body is too large.")
        device = self._authorize(req, peer, route)
        result = route.handler(Call(req, peer, device, params))
        if isinstance(result, Response):
            return result
        return Response(204) if result is None else Response(200, result)

    def _check_origin(self, req: Request) -> None:
        # Browsers always send Origin on cross-origin requests, and checking Host guards against
        # DNS rebinding. The native app sends no Origin and uses the PC's name or IP.
        if req.headers.get("Origin") is not None:
            raise ApiError(403, "forbidden", "Browser requests are not accepted.")
        host = (req.headers.get("Host") or "").lower()
        if host.startswith("["):
            host = host[1:].split("]", 1)[0]
        elif host.count(":") == 1:
            host = host.split(":", 1)[0]
        if not host or host not in self.identity.host_names():
            raise ApiError(403, "forbidden", "Unknown host.")

    def _peer(self, req: Request) -> Peer:
        # The socket only listens on the tailnet IPs, and whois does not know addresses outside it.
        ip, port = req.peer
        peer = self.identity.peer(ip, port)
        if peer is None:
            log.warn(f"denied {ip}: outside the tailnet")
            raise ApiError(403, "not_tailnet", "Only tailnet devices can use the PC.")
        if peer.user != self.identity.owner():
            log.warn(f"denied {ip} ({peer.name}): node of another user")
            raise ApiError(403, "forbidden", "This device does not belong to the PC owner.")
        return peer

    def _match(self, method: str, path: str) -> tuple[Route, dict[str, str]]:
        segments = _segments(path)
        allowed = []
        for route in self._routes:
            if len(route.path) != len(segments):
                continue
            params = {}
            for want, got in zip(route.path, segments):
                if want.startswith("{"):
                    if not got:
                        break
                    params[want[1:-1]] = got
                elif want != got:
                    break
            else:
                if route.method == method:
                    return route, params
                allowed.append(route.method)
        if allowed:
            raise ApiError(405, "method_not_allowed", "Method not allowed on this route.",
                           {"Allow": ", ".join(sorted(set(allowed)))})
        raise ApiError(404, "not_found", "Route does not exist.")

    def _authorize(self, req: Request, peer: Peer, route: Route) -> Device | None:
        if peer is LOCAL:
            if route.scope == "pair":
                raise ApiError(403, "forbidden", "The panel does not pair devices.")
            if route.scope is not None:
                self._limit("dev:panel-local", rate=20, burst=40)
                if route.action:
                    self._limit("act:panel-local", rate=2, burst=2)
            return LOCAL_DEVICE
        if route.scope in (None, "pair"):
            self._limit(f"ip:{req.peer[0]}", rate=10, burst=20)
            return None
        device = self.store.get_by_node(peer.node)
        if device is None:
            raise ApiError(403, "not_paired", "This device is not paired with the PC.")
        token = _bearer(req)
        if token is None or not token_matches(device, token):
            log.warn(f"invalid token from {peer.name}")
            raise ApiError(401, "unauthenticated", "Invalid pairing. Pair the device again.")
        if route.scope not in device.scopes:
            raise ApiError(403, "forbidden", "This device is not allowed to do that.")
        self._limit(f"dev:{device.id}", rate=20, burst=40)
        if route.action:
            self._limit(f"act:{device.id}", rate=2, burst=2)
        self.store.seen(device.id)
        return device

    def _limit(self, key: str, *, rate: float, burst: int) -> None:
        wait = self.limiter.wait_time(key, rate=rate, burst=burst)
        if wait:
            seconds = max(1, math.ceil(wait))
            raise ApiError(429, "rate_limited", "Too many requests. Try again shortly.",
                           {"Retry-After": str(seconds)})

    def ping(self, call: Call) -> dict:
        token = _bearer(call.req)
        device = self.store.get_by_node(call.peer.node) if token else None
        return {"service": "featheryone-link", "api": API_VERSION, "os": "linux",
                "paired": bool(device and token_matches(device, token))}

    def status(self, call: Call) -> dict:
        data = self.services.status.collect(call.peer)
        # The Windows name on the tailnet lets the app find the PC when it is booted there.
        if isinstance(data.get("windows"), dict):
            data["windows"]["host"] = self.link_config().get("windows_host") or None
        return data

    def linux_host(self) -> str:
        return next((n for n in self.identity.host_names() if "." not in n and ":" not in n), "")

    def export_windows(self) -> None:
        export_quietly(self.store, self.link_config(), self.linux_host())

    def pair_request(self, call: Call) -> dict:
        return {"expires_in": self.pairing.request(call.peer)}

    def pair_confirm(self, call: Call) -> dict:
        body = call.body()
        self.pairing.confirm(call.peer, body.get("code"))
        return self._paired(call, body, automatic=False)

    def pair_auto(self, call: Call) -> dict:
        # The tailnet already authenticates the device (WireGuard key) and whois has confirmed that
        # the node belongs to the PC owner; the code exists for those who prefer to approve each
        # pairing on screen.
        config = self.link_config()
        if not config.get("auto_pair") or call.peer.os not in config.get("auto_pair_os", []):
            raise ApiError(403, "auto_pair_off", "This PC requires a code to pair this device.")
        self.pairing.throttle(call.peer)
        return self._paired(call, call.body(), automatic=True)

    def _paired(self, call: Call, body: dict, *, automatic: bool) -> dict:
        name = _clean_name(body.get("device_name")) or call.peer.name
        device, token = self.store.add(name, call.peer.node, call.peer.name, SCOPES)
        log.info(f"paired{' automatically' if automatic else ''}: {name} ({call.peer.name})")
        self.notify("Phone paired", f"{name} ({call.peer.name}) can now control this PC."
                    + (" It paired by itself over the tailnet." if automatic else ""))
        self.export_windows()
        return {"device_id": device.id, "token": token, "scopes": list(device.scopes), "pc": self.linux_host()}

    def devices(self, call: Call) -> dict:
        return {"devices": [{**d.public(), "current": d.id == call.device.id} for d in self.store.list()]}

    def revoke_device(self, call: Call) -> None:
        target = call.params["id"]
        if target != call.device.id:
            raise ApiError(403, "forbidden",
                           "Revoke other devices from the PC: featheryone-link devices revoke <id>.")
        self.store.revoke(target)
        log.info(f"revoked by the device itself: {call.device.name}")
        self.export_windows()

    def _desktop_routes(self) -> None:
        sv = self.services
        self.route("GET", "/v1/status", "read", self.status)
        self.route("GET", "/v1/audio", "read", lambda c: sv.audio.state())
        # Volume and mute are exempt from the action limit: the app sends many while the finger
        # drags the control.
        self.route("POST", "/v1/audio/volume", "control", self.audio_volume)
        self.route("POST", "/v1/audio/mute", "control", self.audio_mute)
        self.route("POST", "/v1/audio/output", "control", self.audio_output, action=True)
        self.route("POST", "/v1/audio/mic", "control", self.audio_mic, action=True)
        self.route("POST", "/v1/session/lock", "control", lambda c: sv.desktop.lock(), action=True)
        self.route("GET", "/v1/replay", "read", self.replay_state)
        self.route("POST", "/v1/replay/save", "control", lambda c: sv.replay.save(), action=True)
        self.route("POST", "/v1/wallpaper/next", "control", lambda c: sv.desktop.wallpaper("next"), action=True)
        self.route("POST", "/v1/wallpaper/previous", "control", lambda c: sv.desktop.wallpaper("previous"),
                   action=True)
        self.route("GET", "/v1/theme", "read", lambda c: sv.theme.state())
        self.route("POST", "/v1/theme/light-dark", "control", self.theme_light_dark, action=True)
        self.route("POST", "/v1/theme/palette", "control", self.theme_palette, action=True)
        self.route("POST", "/v1/actions/{action}/prepare", "power", self.action_prepare)
        self.route("POST", "/v1/actions/{action}/execute", "power", self.action_execute, action=True)
        if sv.clips is not None:
            self._clip_routes(sv.clips)
        if sv.files is not None:
            self._file_routes(sv.files)
        if sv.system is not None:
            self._system_routes(sv.system)
        if sv.wallpapers is not None:
            walls = sv.wallpapers
            self.route("GET", "/v1/appearance/wallpapers", "read", lambda c: walls.list())
            self.route("GET", "/v1/appearance/wallpapers/{id}/preview", "read",
                       lambda c: walls.preview(c.params["id"], _size(c.req.query.get("size"))))
            self.route("POST", "/v1/appearance/wallpapers/{id}/apply", "control",
                       lambda c: walls.apply(c.params["id"]), action=True)

    def _system_routes(self, system: SystemInfo) -> None:
        self.route("GET", "/v1/system/status", "read", lambda c: system.status())
        self.route("GET", "/v1/system/snapshots", "read", lambda c: system.snapshots())
        self.route("GET", "/v1/system/versions", "read", lambda c: system.versions())
        self.route("GET", "/v1/system/update", "read", lambda c: system.update_state())
        self.route("POST", "/v1/system/update/prepare", "power", self.update_prepare)
        self.route("POST", "/v1/system/update/execute", "power", self.update_execute, action=True)
        self.route("POST", "/v1/system/update/check", "control", self.update_check, action=True)
        self.route("POST", "/v1/system/restart/{name}/prepare", "power", self.restart_prepare)
        self.route("POST", "/v1/system/restart/{name}/execute", "power", self.restart_execute, action=True)
        self.route("POST", "/v1/system/snapshot/prepare", "control", self.snapshot_prepare)
        self.route("POST", "/v1/system/snapshot/execute", "control", self.snapshot_execute, action=True)

    def update_prepare(self, call: Call) -> dict:
        summary = ["nobara-sync now installs whatever can be installed while the PC is running (apps and "
                   "Flatpaks) and schedules the kernel, Mesa and the like for the next reboot.",
                   "It runs at low priority; progress shows up here and the PC notifies you when it finishes."]
        _, game = self.services.desktop.clients()
        if game:
            summary.insert(0, f"A game is open: {game['title']}. You can keep playing.")
        nonce = self.services.confirmations.prepare(call.device.id, "update")
        return {"nonce": nonce, "expires_in": 30, "summary": summary}

    def update_execute(self, call: Call) -> Response:
        self.services.confirmations.consume(call.device.id, "update", call.body().get("nonce"))
        log.info(f"system update requested by {call.device.name}")
        self.services.system.start_update()
        return Response(202, {"accepted": True})

    def update_check(self, call: Call) -> Response:
        log.info(f"update check requested by {call.device.name}")
        self.services.system.check_updates()
        return Response(202, {"accepted": True})

    def restart_prepare(self, call: Call) -> dict:
        name = call.params["name"]
        if name not in RESTARTABLE:
            raise ApiError(404, "not_found", "That service cannot be restarted from the app.")
        nonce = self.services.confirmations.prepare(call.device.id, f"restart:{name}")
        return {"nonce": nonce, "expires_in": 30, "summary": [f"Restart {RESTARTABLE[name]} on the PC.", RESTART_NOTES[name]]}

    def restart_execute(self, call: Call) -> Response:
        name = call.params["name"]
        self.services.confirmations.consume(call.device.id, f"restart:{name}", call.body().get("nonce"))
        log.info(f"restart of {name} requested by {call.device.name}")
        self.services.system.restart(name)
        return Response(202, {"accepted": True})

    def snapshot_prepare(self, call: Call) -> dict:
        nonce = self.services.confirmations.prepare(call.device.id, "snapshot")
        return {"nonce": nonce, "expires_in": 30, "summary": [
            "Timeshift saves the system state now, with the note \"requested from the phone\".",
            "It takes from a few seconds to a few minutes and goes through the normal snapshot pruning."]}

    def snapshot_execute(self, call: Call) -> Response:
        self.services.confirmations.consume(call.device.id, "snapshot", call.body().get("nonce"))
        log.info(f"manual snapshot requested by {call.device.name}")
        self.services.system.create_snapshot()
        return Response(202, {"accepted": True})

    def _file_routes(self, files: Files) -> None:
        q = lambda c: c.req.query  # noqa: E731
        self.route("GET", "/v1/files/roots", "files.read", lambda c: files.roots_view())
        self.route("GET", "/v1/files/list", "files.read", lambda c: files.list(q(c)))
        self.route("GET", "/v1/files/search", "files.read", lambda c: files.search(q(c)))
        self.route("GET", "/v1/files/stat", "files.read", lambda c: files.stat(q(c)))
        self.route("GET", "/v1/files/thumb", "files.read", lambda c: files.thumb(q(c), _size(q(c).get("size"))))
        self.route("GET", "/v1/files/content", "files.read", lambda c: files.content(q(c), c.req.headers))
        self.route("GET", "/v1/files/recent", "files.read", lambda c: files.recent())
        self.route("PUT", "/v1/files/upload", "files.write",
                   lambda c: files.upload(q(c), c.req.headers, c.req.stream), upload=True)
        self.route("POST", "/v1/files/mkdir", "files.write", lambda c: files.mkdir(c.body()), action=True)
        self.route("POST", "/v1/files/rename", "files.write", lambda c: files.rename(c.body()), action=True)
        self.route("POST", "/v1/files/copy", "files.write", lambda c: files.transfer("copy", c.body()), action=True)
        self.route("POST", "/v1/files/move", "files.write", lambda c: files.transfer("move", c.body()), action=True)
        self.route("POST", "/v1/files/trash", "files.write", lambda c: files.trash(c.body()), action=True)
        self.route("GET", "/v1/tasks/{id}", "files.read", lambda c: files.task(c.params["id"]))

    def _clip_routes(self, clips: Clips) -> None:
        self.route("GET", "/v1/clips", "files.read", lambda c: clips.list(c.req.query))
        self.route("GET", "/v1/clips/games", "files.read", lambda c: clips.games())
        self.route("GET", "/v1/clips/{id}", "files.read", lambda c: clips.meta(c.params["id"]))
        self.route("GET", "/v1/clips/{id}/thumb", "files.read",
                   lambda c: clips.thumb(c.params["id"], _size(c.req.query.get("size"))))
        self.route("GET", "/v1/clips/{id}/stream", "files.read", self.clip_stream)
        self.route("GET", "/v1/clips/{id}/preview", "files.read", self.clip_preview)
        self.route("GET", "/v1/clips/{id}/export", "files.read",
                   lambda c: clips.export(c.params["id"], c.req.query.get("tracks"), c.req.query.get("download") == "1"))
        self.route("POST", "/v1/clips/{id}/trash", "files.write", lambda c: clips.trash(c.params["id"]), action=True)
        self.route("POST", "/v1/clips/{id}/delete/prepare", "files.write", self.clip_delete_prepare)
        self.route("POST", "/v1/clips/{id}/delete/execute", "files.write", self.clip_delete_execute, action=True)
        self.route("GET", "/v1/clips/{id}/frames", "files.read",
                   lambda c: clips.frames(c.params["id"], c.req.query.get("count"), c.req.query.get("height")))
        editor = self.services.editor
        if editor is not None:
            self.route("POST", "/v1/clips/{id}/edit", "files.write",
                       lambda c: Response(202, editor.start(c.params["id"], c.body())), action=True)
            self.route("GET", "/v1/edits", "files.read", lambda c: editor.list())
            self.route("GET", "/v1/edits/{id}", "files.read", lambda c: editor.get(c.params["id"]))
            self.route("POST", "/v1/edits/{id}/cancel", "files.write", lambda c: editor.cancel(c.params["id"]), action=True)

    def clip_stream(self, call: Call) -> Response:
        clip, file = self.services.clips.open(call.params["id"])
        return file_response(file, call.req.headers, VIDEO[clip.path.suffix.lower()])

    def clip_preview(self, call: Call) -> Response:
        path = self.services.clips.preview(call.params["id"])
        try:
            file = path.open("rb")
        except OSError:
            raise ApiError(404, "not_found", "The preview is gone from the cache; open the clip again.") from None
        return file_response(file, call.req.headers, "video/mp4")

    def clip_delete_prepare(self, call: Call) -> dict:
        clip = self.services.clips.describe_writable(call.params["id"])
        nonce = self.services.confirmations.prepare(call.device.id, f"clip-delete:{call.params['id']}")
        return {"nonce": nonce, "expires_in": 30,
                "summary": [f"{clip.path.name} will be deleted permanently, bypassing the trash.", "This cannot be undone."]}

    def clip_delete_execute(self, call: Call) -> dict:
        self.services.confirmations.consume(call.device.id, f"clip-delete:{call.params['id']}", call.body().get("nonce"))
        result = self.services.clips.delete(call.params["id"])
        log.info(f"clip permanently deleted by {call.device.name}")
        return result

    def audio_volume(self, call: Call) -> dict:
        body = call.body()
        self.services.audio.set_volume(volume=body.get("volume"), delta=body.get("delta"))
        return self.services.audio.volume()

    def audio_mute(self, call: Call) -> dict:
        self.services.audio.set_mute(call.body().get("muted"))
        return self.services.audio.volume()

    def audio_output(self, call: Call) -> dict:
        self.services.audio.set_output(call.body().get("name"))
        return self.services.audio.state()

    def audio_mic(self, call: Call) -> dict:
        self.services.audio.set_mic(call.body().get("muted"))
        return {"mic_muted": self.services.audio.mic()}

    def replay_state(self, call: Call) -> dict:
        replay = self.services.replay
        return {"active": Replay.active_result(replay.start_active()), "seconds": replay.seconds(),
                "latest": replay.latest()}

    def theme_light_dark(self, call: Call) -> dict:
        value = call.body().get("value")
        self.services.theme.set_light_dark(value)
        return {"light_dark": value}

    def theme_palette(self, call: Call) -> dict:
        value = call.body().get("mode")
        self.services.theme.set_palette_mode(value)
        return {"palette_mode": value}

    def _power_action(self, call: Call) -> str:
        action = call.params["action"]
        if action not in POWER_ACTIONS:
            raise ApiError(404, "not_found", "Action does not exist.")
        if action == "windows" and not self.services.power.windows_available():
            raise ApiError(409, "conflict", "This PC has no Windows entry in the boot list.")
        return action

    def action_prepare(self, call: Call) -> dict:
        action = self._power_action(call)
        sv = self.services
        replay = sv.replay.start_active()
        summary = []
        _, game = sv.desktop.clients()
        if game:
            summary.append(f"A game is open: {game['title']}.")
        if Replay.active_result(replay):
            summary.append("The replay is recording; anything not saved will be lost.")
        if action == "windows":
            summary.append("The PC reboots straight into Windows. Wallpaper and Equicord go with it.")
            summary.append("If there is a Discord call, it continues on Windows.")
            summary.append("To come back, press Numpad Enter twice on Windows.")
        else:
            summary.append("Open apps will be closed." if action == "poweroff"
                           else "The PC comes back to Linux after rebooting.")
        nonce = sv.confirmations.prepare(call.device.id, action)
        return {"nonce": nonce, "expires_in": 30, "summary": summary}

    def action_execute(self, call: Call) -> Response:
        action = self._power_action(call)
        self.services.confirmations.consume(call.device.id, action, call.body().get("nonce"))
        log.info(f"{action} requested by {call.device.name}")
        if action == "windows":
            self.services.power.switch_windows()
        else:
            self.services.power.run(action)
        return Response(202, {"accepted": True})


def _size(value) -> int:
    try:
        return max(64, min(1024, int(value or 256)))
    except ValueError:
        return 256


def _bearer(req: Request) -> str | None:
    value = req.headers.get("Authorization") or ""
    scheme, _, token = value.partition(" ")
    if scheme.lower() != "bearer" or not 20 <= len(token) <= 128:
        return None
    return token


def _clean_name(value) -> str:
    if not isinstance(value, str):
        return ""
    printable = "".join(c for c in value if not unicodedata.category(c).startswith("C"))
    return " ".join(printable.split())[:48]
