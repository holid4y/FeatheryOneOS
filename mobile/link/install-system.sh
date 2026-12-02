#!/usr/bin/env bash
set -euo pipefail

SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/system"
LIBEXEC=/usr/local/libexec/featheryone
UNITS=/etc/systemd/system
RULE=/etc/polkit-1/rules.d/60-featheryone-mobile.rules
NAMES=(featheryone-bootnext-windows.service featheryone-bootnext-clear.service
       featheryone-snapshot-status.service featheryone-snapshot-mobile.service
       featheryone-update-check.service)
TEMPLATED=(featheryone-update.service featheryone-update-revalidate.service)
RESTARTS=(bluetooth rede tailscale)
SCRIPTS=(featheryone-bootnext featheryone-snapshot-export featheryone-update featheryone-restart
         featheryone-update-check featheryone-update-revalidate)
ACTIONS=/etc/dnf/libdnf5-plugins/actions.d/featheryone-update-revalidate.actions

die() { echo "install-system.sh: $*" >&2; exit 1; }
[[ $EUID -eq 0 ]] || die "run with sudo"

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -f -- "$RULE" "$ACTIONS"
    for s in "${SCRIPTS[@]}"; do rm -f -- "$LIBEXEC/$s"; done
    for n in "${NAMES[@]}" "${TEMPLATED[@]}"; do rm -f -- "$UNITS/$n"; done
    for r in "${RESTARTS[@]}"; do rm -f -- "$UNITS/featheryone-restart-$r.service"; done
    rmdir --ignore-fail-on-non-empty "$LIBEXEC" 2>/dev/null || true
    systemctl daemon-reload
    echo "Removed: featheryone-link units and polkit rule."
    exit 0
fi

user="${1:-${SUDO_USER:-}}"
[[ "$user" =~ ^[a-z_][a-z0-9_-]*$ ]] || die "usage: sudo ./install-system.sh <user>"
id "$user" >/dev/null 2>&1 || die "user $user does not exist"
command -v efibootmgr >/dev/null || die "efibootmgr not found"
[[ -x /usr/local/bin/featheryone-snapshot ]] || die "featheryone-snapshot not found in /usr/local/bin"

for s in "${SCRIPTS[@]}"; do install -D -m 0755 "$SRC/$s" "$LIBEXEC/$s"; done
for n in "${NAMES[@]}"; do install -m 0644 "$SRC/$n" "$UNITS/$n"; done
for n in "${TEMPLATED[@]}"; do
    sed "s/@USER@/$user/" "$SRC/$n.in" > "$UNITS/$n"
    chmod 0644 "$UNITS/$n"
done
for r in "${RESTARTS[@]}"; do
    sed "s/@NAME@/$r/" "$SRC/featheryone-restart.service.in" > "$UNITS/featheryone-restart-$r.service"
    chmod 0644 "$UNITS/featheryone-restart-$r.service"
done
install -D -m 0644 "$SRC/featheryone-update-revalidate.actions" "$ACTIONS"
sed "s/@USER@/$user/" "$SRC/60-featheryone-mobile.rules.in" > "$RULE.tmp"
chmod 0644 "$RULE.tmp"
mv -f "$RULE.tmp" "$RULE"
systemctl daemon-reload
check=()
for n in "${NAMES[@]}" "${TEMPLATED[@]}"; do check+=("$UNITS/$n"); done
for r in "${RESTARTS[@]}"; do check+=("$UNITS/featheryone-restart-$r.service"); done
systemd-analyze verify "${check[@]}" || die "the units did not pass systemd-analyze"
echo "Installed. Test without rebooting:"
echo "  systemctl --no-ask-password start featheryone-bootnext-windows.service && efibootmgr | grep BootNext"
echo "  systemctl --no-ask-password start featheryone-bootnext-clear.service"
echo "  systemctl --no-ask-password start featheryone-snapshot-status.service && head -c 200 /run/featheryone/snapshots.json"
echo "  systemctl --no-ask-password start featheryone-update-check.service && cat /var/lib/featheryone/system-updates.json"
