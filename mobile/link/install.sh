#!/usr/bin/env bash
set -euo pipefail

SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LIB="$HOME/.local/share/featheryone/link"
BIN="$HOME/.local/bin/featheryone-link"
UNITS="$HOME/.config/systemd/user"
STATE="$HOME/.config/featheryone/mobile"
RUNTIME="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/featheryone-link"
MANIFEST="$LIB/install-manifest.txt"
PORT=47800

die() { echo "install.sh: $*" >&2; exit 1; }

uninstall_link() {
    local purge="${1:-}"
    systemctl --user disable --now featheryone-link.socket 2>/dev/null || true
    systemctl --user stop featheryone-link.service 2>/dev/null || true
    rm -f -- "$UNITS/featheryone-link.socket" "$UNITS/featheryone-link.service" "$BIN"
    systemctl --user daemon-reload
    rm -rf -- "${LIB:?}"
    rm -rf -- "${RUNTIME:?}"
    if [[ "$purge" == "--purge" ]]; then
        rm -rf -- "${STATE:?}"
        echo "Removed, including paired devices."
    else
        echo "Removed. Paired devices are kept in $STATE (use --purge to delete them)."
    fi
}

listen_lines() {
    local ip
    for ip in $(tailscale ip -4 2>/dev/null) $(tailscale ip -6 2>/dev/null); do
        if [[ "$ip" == *:* ]]; then
            echo "ListenStream=[$ip]:$PORT"
        else
            echo "ListenStream=$ip:$PORT"
        fi
    done
}

install_link() {
    [[ $EUID -ne 0 ]] || die "run as your own user, not as root"
    command -v tailscale >/dev/null || die "tailscale not found"

    local listen
    listen="$(listen_lines)"
    [[ -n "$listen" ]] || die "Tailscale is not connected: no tailnet address to listen on"

    local staging="$LIB.new"
    rm -rf -- "${staging:?}"
    mkdir -p "$staging"
    cp -r "$SRC/featheryone_link" "$staging/"
    find "$staging" -name '__pycache__' -prune -exec rm -rf {} +
    python3 -I -m compileall -q "$staging/featheryone_link"
    rm -rf -- "${LIB:?}"
    mkdir -p "$(dirname "$LIB")"
    mv "$staging" "$LIB"

    mkdir -p "$(dirname "$BIN")" "$UNITS"
    cat > "$BIN" <<EOF
#!/usr/bin/python3 -IB
import sys
sys.path.insert(0, "$LIB")
from featheryone_link.cli import main
raise SystemExit(main())
EOF
    chmod 755 "$BIN"

    install -m 644 "$SRC/units/featheryone-link.service" "$UNITS/featheryone-link.service"
    LISTEN="$listen" python3 -I -c '
import os, sys
template = open(sys.argv[1]).read()
open(sys.argv[2], "w").write(template.replace("@LISTEN@", os.environ["LISTEN"]))
' "$SRC/units/featheryone-link.socket.in" "$UNITS/featheryone-link.socket"
    chmod 644 "$UNITS/featheryone-link.socket"
    systemd-analyze --user verify "$UNITS/featheryone-link.socket" "$UNITS/featheryone-link.service"

    printf '%s\n' "$LIB" "$BIN" "$UNITS/featheryone-link.socket" "$UNITS/featheryone-link.service" > "$MANIFEST"

    systemctl --user daemon-reload
    systemctl --user stop featheryone-link.service 2>/dev/null || true
    systemctl --user enable featheryone-link.socket
    systemctl --user restart featheryone-link.socket

    echo "Installed. Listening on:"
    sed -n 's/^ListenStream=/  /p' "$UNITS/featheryone-link.socket"
    "$BIN" check || true
}

case "${1:-}" in
    "") install_link ;;
    --uninstall) uninstall_link ;;
    --purge) uninstall_link --purge ;;
    *) echo "usage: ./install.sh [--uninstall | --purge]" >&2; exit 2 ;;
esac
