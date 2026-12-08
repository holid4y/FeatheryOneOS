#!/usr/bin/env bash
# Builds the liquid glass plugin (hyprglass) for the running Hyprland and installs it where
# `glass apply` looks for it. The plugin commit comes from the pins in the project's own
# hyprpm.toml, matched against the running Hyprland commit. With no pin for this Hyprland
# nothing changes: a plugin built for the wrong version pauses itself instead of taking the
# compositor down, and the colour settings fall back to plain transparency.
#
#   ./glass-build.sh          builds if Hyprland or the pin changed
#   ./glass-build.sh --force  builds again regardless
set -euo pipefail

SRC="${FEATHERYONE_SRC:-$HOME/src}/hyprglass"
REPO=https://github.com/hyprnux/hyprglass.git
DEST="${XDG_DATA_HOME:-$HOME/.local/share}/featheryone/plugins"
STAMP="$DEST/hyprglass.build"

die() { echo "glass-build: $*" >&2; exit 1; }

command -v hyprctl >/dev/null || die "hyprctl not found (run inside the Hyprland session)"
hypr=$(hyprctl version -j | python3 -c 'import json,sys; print(json.load(sys.stdin)["commit"])') ||
    die "Hyprland did not respond"

if [[ ! -d $SRC/.git ]]; then
    git clone -q "$REPO" "$SRC" || die "could not download hyprglass"
fi
# The newest pins come from the repository; offline, the ones already on disk are used.
git -C "$SRC" fetch -q origin 2>/dev/null || echo "glass-build: offline, using the local pins" >&2
pins=$(git -C "$SRC" show origin/main:hyprpm.toml 2>/dev/null || cat "$SRC/hyprpm.toml")
pin=$(grep -oE "\[\"$hypr\", *\"[0-9a-f]{40}\"\]" <<<"$pins" | grep -oE '[0-9a-f]{40}' | tail -1) ||
    die "hyprglass has no version for this Hyprland yet ($hypr)"

if [[ ${1:-} != --force && -f $DEST/hyprglass.so && $(cat "$STAMP" 2>/dev/null) == "$hypr $pin" ]]; then
    echo "glass-build: plugin is up to date"
    exit 0
fi

git -C "$SRC" fetch -q origin "$pin" 2>/dev/null || true
git -C "$SRC" -c advice.detachedHead=false checkout -q "$pin" || die "commit $pin not found"
version=$(git -C "$SRC" describe --tags 2>/dev/null | sed 's/^v//' || echo "$pin")
make -C "$SRC" -s clean >/dev/null
make -C "$SRC" -s -j"$(nproc)" HYPRGLASS_VERSION="$version" >/dev/null || die "build failed"
mkdir -p "$DEST"
strip --strip-debug -o "$DEST/hyprglass.so.part" "$SRC/hyprglass.so"
mv -f "$DEST/hyprglass.so.part" "$DEST/hyprglass.so"
echo "$hypr $pin" >"$STAMP"
echo "glass-build: hyprglass $version installed for Hyprland $hypr"
