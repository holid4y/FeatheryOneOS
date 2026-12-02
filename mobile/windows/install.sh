#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}/featheryone/mobile/link.json"
TAILSCALE_PKGS=https://pkgs.tailscale.com/stable

die() { echo "install.sh: $*" >&2; exit 1; }

dir="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("windows_dir", ""))' "$CONFIG" 2>/dev/null)" \
    || die "could not read $CONFIG"
[[ -n "$dir" ]] || die "missing \"windows_dir\" in $CONFIG (the service folder inside the mounted C: drive)"
[[ -d "$(dirname "$dir")" ]] || die "$(dirname "$dir") does not exist: is the Windows C: drive mounted?"

if [[ "${1:-}" == "--check" ]]; then
    ls -la "$dir"
    exit 0
fi

command -v go >/dev/null || die "Go is required to build (sudo dnf install golang)"
version="$(tr -d '[:space:]' < "$HERE/VERSION")"
(
    cd "$HERE"
    GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go build -trimpath -ldflags "-s -w -X main.version=$version" \
        -o dist/featheryone-link.exe ./cmd/featheryone-link
)
mkdir -p "$dir"
cp -f "$HERE/dist/featheryone-link.exe" "$HERE/install.ps1" "$dir/"

msi="$(curl -fsS --max-time 30 "$TAILSCALE_PKGS/?mode=json" | python3 -c 'import json, sys; print(json.load(sys.stdin)["MSIs"]["amd64"])')" \
    || die "could not query the current Tailscale version"
if [[ ! -f "$dir/$msi" ]]; then
    tmp="$(mktemp -d)"
    trap 'rm -rf -- "$tmp"' EXIT
    curl -fsSL --max-time 300 -o "$tmp/$msi" "$TAILSCALE_PKGS/$msi"
    expected="$(curl -fsS --max-time 30 "$TAILSCALE_PKGS/$msi.sha256" | awk '{print $1}')"
    echo "$expected  $tmp/$msi" | sha256sum -c --quiet - || die "hash mismatch for $msi"
    find "$dir" -maxdepth 1 -name 'tailscale-setup-*-amd64.msi' -delete
    cp "$tmp/$msi" "$dir/"
fi

featheryone-link windows-export
echo "Done: service $version and $msi in $dir. It installs at the next Windows login."
