#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<EOF
usage: ./install.sh [--uninstall]

Installs the FeatheryOne desktop tools for the current user.
Files that need root (featheryone-snapshot and the dnf hook) are copied with sudo.

The Android link service, the Windows service, the game monitor and the core
have their own install.sh in mobile/link, mobile/windows, desktop/game-monitor and core.
EOF
}

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
D="$REPO/desktop"
BIN="$HOME/.local/bin"
SHARE="$HOME/.local/share/featheryone"
UNITS="$HOME/.config/systemd/user"
ROOT_BIN=/usr/local/bin/featheryone-snapshot
DNF_HOOK=/etc/dnf/libdnf5-plugins/actions.d/featheryone-snapshot.actions
TOOLS=(feathery featheryone-nexus-install caelestia-scheme-from-waywallen wallpaper-sync featheryone-notify mic-toggle)
USER_UNITS=(featheryone-backup.service featheryone-backup.timer featheryone-nexus-install.service)

install_all() {
    for cmd in python3 jq; do
        command -v "$cmd" >/dev/null || { echo "missing dependency: $cmd" >&2; exit 1; }
    done

    mkdir -p "$BIN" "$SHARE/nexus" "$SHARE/branding" "$UNITS/wallpaper-sync.service.d"
    for t in "${TOOLS[@]}"; do
        install -m 755 "$D/bin/$t" "$BIN/$t"
    done
    install -m 644 "$D/nexus/FeatheryColours.qml" "$D/nexus/nexus-registry.patch" "$SHARE/nexus/"
    install -m 644 "$D"/branding/* "$SHARE/branding/"
    for u in "${USER_UNITS[@]}"; do
        install -m 644 "$D/systemd/$u" "$UNITS/$u"
    done
    install -m 644 "$D/systemd/wallpaper-sync.service.d/featheryone.conf" "$UNITS/wallpaper-sync.service.d/"

    sudo install -m 755 "$D/sbin/featheryone-snapshot" "$ROOT_BIN"
    sudo install -D -m 644 "$D/dnf/featheryone-snapshot.actions" "$DNF_HOOK"

    systemctl --user daemon-reload
    systemctl --user enable --now featheryone-backup.timer
    systemctl --user enable featheryone-nexus-install.service

    echo "Done. Set up ~/.config/featheryone/local.json before the first backup (see the wiki)."
}

uninstall_all() {
    systemctl --user disable --now featheryone-backup.timer featheryone-nexus-install.service 2>/dev/null || true
    for t in "${TOOLS[@]}"; do rm -f "$BIN/$t"; done
    for u in "${USER_UNITS[@]}"; do rm -f "$UNITS/$u"; done
    rm -f "$UNITS/wallpaper-sync.service.d/featheryone.conf"
    rmdir "$UNITS/wallpaper-sync.service.d" 2>/dev/null || true
    rm -rf "$SHARE/nexus" "$SHARE/branding"
    sudo rm -f "$ROOT_BIN" "$DNF_HOOK"
    systemctl --user daemon-reload
    echo "Removed. Settings in ~/.config/featheryone were kept."
}

case "${1:-}" in
    "") install_all ;;
    --uninstall) uninstall_all ;;
    -h|--help) usage ;;
    *) usage >&2; exit 2 ;;
esac
