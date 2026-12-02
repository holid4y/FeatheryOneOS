#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
DESTDIR=/usr/local/libexec/featheryone
DEST="$DESTDIR/featheryd"
OLD="$HOME/.local/opt/featheryone-core"
UNIT=featheryd.service
UNIT_FILE="$HOME/.config/systemd/user/$UNIT"
MANIFEST="$HOME/.config/featheryone/manifest.toml"
SYSTEM_UNITS=/etc/systemd/system
ROOT_CONFIG=/etc/featheryone/root.toml
ROOT_UNITS=(featheryd-root.socket featheryd-root.service featheryd-boot.service)
LINK="$(cd .. && pwd)/mobile/link"
previous_unit=""
cleanup() { [[ -n $previous_unit ]] && rm -f -- "$previous_unit"; }
trap cleanup EXIT

if ! sudo -n true 2>/dev/null; then
    echo "o sudo pediria senha, e este script nunca pergunta nada (usa sudo -n) para mexer em $DESTDIR" >&2
    echo "rode num terminal, que pede a senha uma vez e instala em seguida:" >&2
    echo "  sudo -v && $(pwd)/install.sh" >&2
    exit 1
fi

remove_root_files() {
    sudo -n rm -f -- "$DEST" "$DESTDIR/feathery" "$DESTDIR/featheryd.troca" "$DESTDIR/featheryd.novo"
    if sudo -n test -d "$DESTDIR" && ! sudo -n rmdir -- "$DESTDIR" 2>/dev/null; then
        echo "warning: $DESTDIR was not empty and was left in place"
    fi
}

install_root_service() {
    sudo -n install -d -m 0755 -o root -g root /etc/featheryone
    printf 'user = "%s"\nuid = %s\n' "$(id -un)" "$(id -u)" |
        sudo -n install -m 0644 -o root -g root /dev/stdin "$ROOT_CONFIG"
    sed "s/@GROUP@/$(id -gn)/" units/featheryd-root.socket |
        sudo -n install -m 0644 -o root -g root /dev/stdin "$SYSTEM_UNITS/featheryd-root.socket"
    sudo -n install -m 0644 -o root -g root units/featheryd-root.service units/featheryd-boot.service "$SYSTEM_UNITS/"
    sudo -n systemctl daemon-reload
    sudo -n systemctl enable featheryd-root.socket featheryd-boot.service >/dev/null 2>&1
    sudo -n systemctl restart featheryd-root.socket
    sudo -n systemctl stop featheryd-root.service 2>/dev/null || true
}

remove_root_service() {
    sudo -n systemctl disable --now featheryd-root.socket featheryd-boot.service >/dev/null 2>&1 || true
    sudo -n systemctl stop featheryd-root.service 2>/dev/null || true
    for unit in "${ROOT_UNITS[@]}"; do
        sudo -n rm -f -- "$SYSTEM_UNITS/$unit"
    done
    sudo -n rm -f -- "$ROOT_CONFIG"
    sudo -n rmdir -- /etc/featheryone 2>/dev/null || true
    sudo -n systemctl daemon-reload
}

root_smoke_test() {
    local status current
    "$DESTDIR/feathery" root ping || return 1
    status=$("$DESTDIR/feathery" root boot.status) || return 1
    current=$(sudo -n efibootmgr | sed -n 's/^BootCurrent: //p')
    grep -q "atual: $current" <<<"$status"
}

uninstall() {
    systemctl --user disable --now "$UNIT" 2>/dev/null || true
    rm -f -- "$UNIT_FILE"
    systemctl --user daemon-reload 2>/dev/null || true
    remove_root_service
    remove_root_files
}

previous_running() {
    if systemctl --user is-active --quiet "$UNIT"; then
        echo "The previous version is back." >&2
    else
        echo "The previous version did not come up; log: journalctl --user -u $UNIT -b" >&2
    fi
}

if [[ ${1:-} == --uninstall ]]; then
    uninstall
    rm -rf -- "$OLD"
    echo "Core removed. The manifest at $MANIFEST was kept (delete it by hand if you want)."
    exit 0
fi

cargo test --workspace
if ! (cd "$LINK" && python3 -m unittest discover -q -s tests -t .); then
    echo "os testes do link (app do celular) falharam; nada foi instalado" >&2
    exit 1
fi
cargo build --release
(exec -a feathery target/release/featheryd manifest check manifest.toml)

first=0
sudo -n test -x "$DEST" || first=1
mkdir -p "$(dirname "$UNIT_FILE")" "$(dirname "$MANIFEST")"
sudo -n install -d -m 0755 -o root -g root "$DESTDIR"
if (( ! first )); then
    sudo -n cp -a -- "$DEST" "$DESTDIR/featheryd.troca"
fi
sudo -n install -m 0755 -o root -g root target/release/featheryd "$DESTDIR/featheryd.novo"
sudo -n mv -f -- "$DESTDIR/featheryd.novo" "$DEST"
sudo -n ln -sfn featheryd "$DESTDIR/feathery"
if (( first )) && [[ -e $UNIT_FILE ]]; then
    previous_unit=$(mktemp)
    cp -a -- "$UNIT_FILE" "$previous_unit"
fi
install -m 0644 units/featheryd.service "$UNIT_FILE"

manifest_created=0
if [[ ! -e $MANIFEST ]]; then
    install -m 0644 manifest.toml "$MANIFEST"
    manifest_created=1
elif ! cmp -s manifest.toml "$MANIFEST"; then
    echo "warning: $MANIFEST differs from the repository manifest.toml; kept the machine one"
fi

systemctl --user daemon-reload 2>/dev/null || true
systemctl --user enable "$UNIT" >/dev/null 2>&1 || true
systemctl --user restart "$UNIT" || true
sleep 1
if systemctl --user is-active --quiet "$UNIT"; then
    sudo -n rm -f -- "$DESTDIR/featheryd.troca"
    if [[ -e $OLD ]]; then
        rm -rf -- "$OLD"
        echo "The old install at $OLD is gone."
    fi
    echo "Instalado em $DESTDIR (modo sombra). Log: journalctl --user -u $UNIT -b"
    install_root_service
    if ! root_smoke_test; then
        echo "the root service did not answer as it should; removed the root units (the system of today is unchanged)" >&2
        echo "  log: journalctl -u featheryd-root.service -b" >&2
        remove_root_service
        exit 1
    fi
    echo "Root service ready over the socket (shadow mode). Log: journalctl -u featheryd-root.service -b"
    "$DESTDIR/feathery" shadow report || true
    exit 0
fi

echo "featheryd did not come up; log: journalctl --user -u $UNIT -b" >&2
if (( first )); then
    if [[ -n $previous_unit ]]; then
        remove_root_files
        mv -f -- "$previous_unit" "$UNIT_FILE"
        previous_unit=""
        systemctl --user daemon-reload 2>/dev/null || true
        systemctl --user enable "$UNIT" >/dev/null 2>&1 || true
        systemctl --user restart "$UNIT" || true
        previous_running
    else
        uninstall
        echo "First install undone: nothing was left behind." >&2
    fi
    (( manifest_created )) && rm -f -- "$MANIFEST"
else
    if sudo -n test -e "$DESTDIR/featheryd.troca"; then
        sudo -n mv -f -- "$DESTDIR/featheryd.troca" "$DEST"
    fi
    systemctl --user restart "$UNIT" || true
    previous_running
fi
exit 1
