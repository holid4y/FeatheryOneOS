#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
BIN="$HOME/.local/bin/hypr-game-monitor"
UNIT=hypr-game-monitor.service

cargo test --release
cargo build --release
[[ -e $BIN ]] && cp -a -- "$BIN" "$BIN.troca"
install -m 0755 target/release/hypr-game-monitor "$BIN.novo"
mv -f -- "$BIN.novo" "$BIN"
systemctl --user restart "$UNIT"
sleep 1
if systemctl --user is-active --quiet "$UNIT"; then
    rm -f -- "$BIN.troca"
    echo "Installed: $(stat -c %s "$BIN") bytes. Log: journalctl --user -u $UNIT"
else
    [[ -e $BIN.troca ]] && mv -f -- "$BIN.troca" "$BIN" && systemctl --user restart "$UNIT"
    echo "the new version did not come up; the previous one was restored. Log: journalctl --user -u $UNIT" >&2
    exit 1
fi
