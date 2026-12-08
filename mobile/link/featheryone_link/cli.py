"""featheryone-link: the PC service for FeatheryOne Mobile and the pairing tools."""
from __future__ import annotations

import argparse
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
from pathlib import Path

from .app import App, Services
from .auth import DeviceStore, Identity, RateLimiter
from .config import Paths, load_link_config, save_link_config
from .confirm import Confirmations
from .pairing import CODE_TTL, Pairing, create_cli_code
from .proc import Runner, child_env
from .server import ApiError, Server, open_listeners, systemd_listeners
from .sources.audio import Audio
from .sources.desktop import Desktop
from .sources import system
from .sources.clip_edit import ClipEditor, find_vaapi
from .sources.clips import DEFAULT_LABELS, Clips
from .sources.files import Files
from .sources.power import Power, switch_windows
from .sources.system_info import SystemInfo
from .sources.wallpapers import Wallpapers
from .thumbs import Thumbnails
from .windows import export as windows_export
from .sources.replay import Replay
from .sources.system import CpuMeter
from .sources.theme import Theme
from .status import StatusCollector
from .tailscale import LocalAPI, LocalAPIError

SOCKET_UNIT = Path.home() / ".config/systemd/user/featheryone-link.socket"
TOOLS = ("qs", "wpctl", "pactl", "busctl", "systemctl", "notify-send")

# Where the Windows C: drive (dual boot) is mounted, with ntfs-3g.
WINDOWS_MOUNT = "/mnt/windows"


def build_app(paths: Paths, runner: Runner) -> App:
    identity = Identity(LocalAPI())

    def notify(title: str, body: str) -> None:
        # Critical, with a 2 min timeout: the code must show up even with "do not disturb" on.
        runner.detach(["notify-send", "-a", "FeatheryOne", "-i", "smartphone", "-u", "critical",
                       "-t", str(CODE_TTL * 1000), title, body])

    desktop = Desktop(runner, paths.hypr)
    audio = Audio(runner, paths.mic_toggle)
    replay = Replay(runner, paths.replay_conf, paths.home)
    theme = Theme(runner, paths.feathery, paths.scheme)
    power = Power(runner, paths.launcher)
    thumbs = Thumbnails(runner, paths.cache / "thumbnails", paths.thumbnailer_dirs)
    config = load_link_config(paths.link_config)
    labels = config.get("track_labels") or DEFAULT_LABELS
    # The Medal clips folder (the Windows one, on a disk Linux mounts); without the option, only GSR.
    medal = Path(config["medal_dir"]).expanduser() if config.get("medal_dir") else None
    vaapi = find_vaapi()
    clips = Clips(paths.clips, runner, thumbs, paths.cache / "featheryone-link/clips.json", labels,
                  medal=medal, medal_labels=config.get("medal_track_labels") or (),
                  frames_dir=paths.cache / "featheryone-link/frames",
                  exports_dir=paths.cache / "featheryone-link/exports", vaapi=vaapi)
    status = StatusCollector(paths=paths, runner=runner, identity=identity, desktop=desktop, audio=audio,
                             replay=replay, theme=theme, cpu=CpuMeter(paths.proc), power=power)
    services = Services(status=status, desktop=desktop, audio=audio, replay=replay, theme=theme,
                        power=power, confirmations=Confirmations(), clips=clips,
                        files=Files(paths.home, lambda: file_roots(paths, status), runner, thumbs,
                                    extra_blocked=load_link_config(paths.link_config).get("files_blocked") or ()),
                        system=SystemInfo(runner, paths.feathery, desktop, updates_file=paths.updates,
                                          pending_file=paths.desktop_pending),
                        wallpapers=Wallpapers(runner, paths.home / ".local/share/waywallen/waywallen-v2.db", thumbs),
                        editor=ClipEditor(clips, runner, paths.runtime / "edits", vaapi=vaapi))
    return App(identity=identity, store=DeviceStore(paths.devices), limiter=RateLimiter(),
               pairing=Pairing(notify, paths.pairing_code), notify=notify, services=services,
               link_config=lambda: load_link_config(paths.link_config))


def cmd_serve(args) -> int:
    listeners = open_listeners(args.listen) if args.listen else systemd_listeners()
    if not listeners:
        print("No socket: run through featheryone-link.socket or use --listen IP:PORT.", file=sys.stderr)
        return 2
    paths = Paths.default(args.state_dir)
    app = build_app(paths, Runner(child_env(paths.home)))
    # SIGTERM becomes SystemExit, and the finally block records when each device was last seen.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    try:
        Server(app, listeners, idle_timeout=args.idle).serve()
    finally:
        app.close()
    return 0


def cmd_pair(args) -> int:
    code = create_cli_code(Paths.default(args.state_dir).pairing_code)
    print(f"Pairing code: {code}")
    print(f"Valid for {CODE_TTL // 60} minutes. In the app, tap Pair and enter the code.")
    return 0


def cmd_devices(args) -> int:
    devices = DeviceStore(Paths.default(args.state_dir).devices).list()
    if not devices:
        print("No paired devices.")
    for d in devices:
        print(f"{d.id}  {d.name}  (node {d.node_name})  scopes: {', '.join(d.scopes)}  "
              f"paired on {d.created}  last seen {d.last_seen or 'never'}")
    return 0


def cmd_revoke(args) -> int:
    device = DeviceStore(Paths.default(args.state_dir).devices).revoke(args.id)
    if device is None:
        print(f"No device with id {args.id}.", file=sys.stderr)
        return 1
    print(f"Revoked: {device.name} ({device.id}). Its token is no longer valid.")
    export_for_windows(args, quiet=True)
    return 0


def cmd_auto_pair(args) -> int:
    path = Paths.default(args.state_dir).link_config
    config = load_link_config(path)
    if args.state is not None:
        config["auto_pair"] = args.state == "on"
        save_link_config(path, config)
    systems = ", ".join(config.get("auto_pair_os", [])) or "none"
    print(f"Auto-pair: {'on' if config['auto_pair'] else 'off'} (systems: {systems}).")
    return 0


def file_roots(paths: Paths, status: StatusCollector) -> list[tuple[str, str, str, bool]]:
    """File roots besides the home: the backup HDD and the other volumes mounted by the user
    (writable) and the Windows C: drive, read-only in the app."""
    mounted = system.mount_points(paths.proc)
    roots = [(vid, label, path, True) for vid, label, path in
             system.volumes(mounted, backup=status.backup_mount(), media_root=str(paths.media_root))
             if vid != "system" and path in mounted]
    if WINDOWS_MOUNT in mounted:
        roots.append(("windows", "Windows (C:)", WINDOWS_MOUNT, False))
    return roots


def cmd_scopes(args) -> int:
    """Show or change the scopes of a device: +files.read adds one, -power removes one."""
    from .app import SCOPES
    store = DeviceStore(Paths.default(args.state_dir).devices)
    device = next((d for d in store.list() if d.id == args.id), None)
    if device is None:
        print(f"No device with id {args.id}.", file=sys.stderr)
        return 1
    scopes = list(device.scopes)
    for change in args.changes:
        name = change[1:]
        if change[:1] not in "+-" or name not in SCOPES:
            print(f"Use +scope or -scope, with one of: {', '.join(SCOPES)}", file=sys.stderr)
            return 2
        if change[0] == "+" and name not in scopes:
            scopes.append(name)
        elif change[0] == "-" and name in scopes:
            scopes.remove(name)
    if args.changes:
        store.set_scopes(device.id, tuple(scopes))
        export_for_windows(args, quiet=True)
    print(f"{device.name} ({device.id}): {', '.join(scopes)}")
    return 0


def export_for_windows(args, *, quiet: bool = False) -> int:
    paths = Paths.default(args.state_dir)
    config = load_link_config(paths.link_config)
    try:
        host = next((n for n in Identity(LocalAPI()).host_names() if "." not in n and ":" not in n), "")
    except ApiError:  # Tailscale being down must not block the export
        print("Tailscale did not respond; the Linux host name will be left blank.", file=sys.stderr)
        host = ""
    target = windows_export(DeviceStore(paths.devices), config, host)
    if target is None:
        if not quiet:
            print("Nothing exported: windows_dir is missing from link.json or C: is not mounted.", file=sys.stderr)
        return 0 if quiet else 1
    if not quiet:
        print(f"Devices exported to {target}.")
    return 0


def cmd_windows_export(args) -> int:
    return export_for_windows(args)


def cmd_switch_windows(args) -> int:
    export_for_windows(args, quiet=True)
    paths = Paths.default(args.state_dir)
    runner = Runner(child_env(paths.home))

    def notify(title: str, body: str) -> None:
        runner.detach(["notify-send", "-a", "FeatheryOne", "-i", "dialog-error", title, body])

    return 0 if switch_windows(runner, paths.home / ".local/bin", notify) else 1


def socket_addresses(unit_text: str) -> set[str]:
    found = set()
    for value in re.findall(r"^ListenStream=(.+)$", unit_text, re.M):
        host = value.strip().rpartition(":")[0]
        found.add(host.strip("[]"))
    return found


def cmd_check(args) -> int:
    paths = Paths.default(args.state_dir)
    problems = []

    def check(ok: bool, good: str, bad: str) -> None:
        print(("ok    " if ok else "fail  ") + (good if ok else bad))
        if not ok:
            problems.append(bad)

    try:
        ips = set(LocalAPI().status()["Self"]["TailscaleIPs"])
    except (LocalAPIError, KeyError) as e:
        ips = set()
        check(False, "", f"Tailscale did not respond: {e}")
    try:
        listening = socket_addresses(SOCKET_UNIT.read_text())
    except OSError:
        listening = set()
    if ips:
        check(listening == ips, f"socket listens on the tailnet IPs ({', '.join(sorted(ips))})",
              f"socket listens on {sorted(listening) or 'nothing'}, but the tailnet uses {sorted(ips)}: run install.sh")
    active = subprocess.run(["systemctl", "--user", "is-active", "featheryone-link.socket"],
                            capture_output=True, text=True).stdout.strip()
    check(active == "active", "featheryone-link.socket active", f"featheryone-link.socket is {active or 'missing'}")
    path = child_env(paths.home)["PATH"]
    for tool in TOOLS:
        check(shutil.which(tool, path=path) is not None, f"{tool} found", f"{tool} not found")
    for script in (paths.mic_toggle, paths.feathery):
        check(os.access(script, os.X_OK), f"{script} executable", f"{script} missing or not executable")
    if paths.devices.exists():
        mode = stat.S_IMODE(paths.devices.stat().st_mode)
        folder = stat.S_IMODE(paths.state.stat().st_mode)
        check(mode == 0o600 and folder == 0o700, "paired devices file has private permissions",
              f"permissions too open: file {oct(mode)}, folder {oct(folder)}")
    count = len(DeviceStore(paths.devices).list())
    print(f"      {count} paired device(s)")
    return 1 if problems else 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="featheryone-link", description=__doc__)
    parser.add_argument("--state-dir", type=Path, help="folder for paired devices (tests)")
    sub = parser.add_subparsers(dest="command", required=True)
    serve = sub.add_parser("serve", help="serve the app (normally started by systemd)")
    serve.add_argument("--listen", action="append", metavar="IP:PORT",
                       help="listen on this address instead of the systemd sockets (development)")
    serve.add_argument("--idle", type=float, default=60.0, help="idle seconds before exiting (default 60)")
    sub.add_parser("pair", help="show a pairing code in the terminal")
    sub.add_parser("devices", help="list paired devices")
    revoke = sub.add_parser("revoke", help="revoke a device")
    revoke.add_argument("id")
    sub.add_parser("check", help="check the installation")
    scopes = sub.add_parser("scopes", help="show or change the scopes of a device")
    scopes.add_argument("id")
    scopes.add_argument("changes", nargs="*", metavar="+SCOPE|-SCOPE")
    sub.add_parser("switch-windows", help="switch to Windows (called by the service in a transient unit)")
    sub.add_parser("windows-export", help="write the paired devices to C: for the Windows service")
    auto = sub.add_parser("auto-pair", help="show, enable or disable auto-pairing")
    auto.add_argument("state", nargs="?", choices=("on", "off"))
    args = parser.parse_args(argv)
    commands = {"serve": cmd_serve, "pair": cmd_pair, "devices": cmd_devices, "revoke": cmd_revoke,
                "check": cmd_check, "auto-pair": cmd_auto_pair, "switch-windows": cmd_switch_windows,
                "scopes": cmd_scopes, "windows-export": cmd_windows_export}
    return commands[args.command](args)
