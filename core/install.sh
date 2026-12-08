#!/usr/bin/env bash
set -euo pipefail
# Tests, builds and installs the FeatheryOne core. The mode follows the switch: before it, shadow
# (featheryd observes and compares without acting); after it, `switch.sh --reapply` puts the
# units in active mode.
#
#   ./install.sh                 installs or updates and shows the shadow report
#   ./install.sh --uninstall     removes the core from the machine (the current setup stays as is)
#
# It also installs the root service in shadow mode: socket at /run/featheryone/root.sock (the
# service starts on the first call and exits on its own), configuration in
# /etc/featheryone/root.toml and the boot step. The existing polkit rule and root units keep
# doing the work until the switch.
#
# The binary goes to /usr/local/libexec/featheryone, owned by root: every privileged step uses
# `sudo -n`, which never prompts, and without it the script stops before changing anything and
# prints the command that fixes it. Nothing goes on the PATH and ~/.local/bin is untouched: the
# Python `feathery` stays the one that runs until the switch. The previous binary only exists
# during the swap: if the new one does not start, the old one comes back on its own; if it does,
# the old one is deleted. On a first install that fails to start, everything put here is removed.

cd "$(dirname "${BASH_SOURCE[0]}")"
DESTDIR=/usr/local/libexec/featheryone
DEST="$DESTDIR/featheryd"
# The binary comes from the cargo build directory, which may be outside the repository.
BUILT="${CARGO_TARGET_DIR:-target}/release/featheryd"
OLD="$HOME/.local/opt/featheryone-core"
UNIT=featheryd.service
UNIT_FILE="$HOME/.config/systemd/user/$UNIT"
MANIFEST="$HOME/.config/featheryone/manifest.toml"
SYSTEM_UNITS=/etc/systemd/system
ROOT_CONFIG=/etc/featheryone/root.toml
ROOT_UNITS=(featheryd-root.socket featheryd-root.service featheryd-boot.service)
LINK="$(cd .. && pwd)/mobile/link"
# The unit currently in place (from the old install, if any) comes back if the new one does
# not start.
previous_unit=""
cleanup() { if [[ -n $previous_unit ]]; then rm -f -- "$previous_unit"; fi; }
# The mode the unit ended up in after `switch.sh --reapply`, read from the ExecStart line.
mode_of() { if grep -q -- '^ExecStart=.* --active$' "$1"; then echo active; else echo shadow; fi; }
trap cleanup EXIT

if ! sudo -n true 2>/dev/null; then
    echo "sudo would ask for a password, and this script never prompts (it uses sudo -n) to touch $DESTDIR" >&2
    echo "run it in a terminal, which asks for the password once and then installs:" >&2
    echo "  sudo -v && $(pwd)/install.sh" >&2
    exit 1
fi

# What install.sh put in /usr/local: the binary, the link and the folder if it ends up empty.
remove_root_files() {
    sudo -n rm -f -- "$DEST" "$DESTDIR/feathery" "$DESTDIR/featheryd.old" "$DESTDIR/featheryd.new"
    if sudo -n test -d "$DESTDIR" && ! sudo -n rmdir -- "$DESTDIR" 2>/dev/null; then
        echo "warning: $DESTDIR was not empty and was left in place"
    fi
}

# Root configuration naming this session's owner, plus the system units; the socket belongs to
# the owner's group.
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
    # A service that is still running is the previous version: once stopped, the next call
    # starts the new one.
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

# The root service answers and reads the UEFI state the same way efibootmgr does.
root_smoke_test() {
    local status current
    "$DESTDIR/feathery" root ping || return 1
    status=$("$DESTDIR/feathery" root boot.status) || return 1
    current=$(sudo -n efibootmgr | sed -n 's/^BootCurrent: //p')
    grep -q "current: $current" <<<"$status"
}

uninstall() {
    systemctl --user disable --now "$UNIT" 2>/dev/null || true
    rm -f -- "$UNIT_FILE"
    systemctl --user daemon-reload 2>/dev/null || true
    remove_root_service
    remove_root_files
    remove_audio_config
}

# Checks whether the previous version is running again and says so.
previous_running() {
    if systemctl --user is-active --quiet "$UNIT"; then
        echo "The previous version is back." >&2
    else
        echo "The previous version did not start; log: journalctl --user -u $UNIT -b" >&2
    fi
}

# The stream bus: declared to PipeWire (so it exists without the daemon) and created live when
# missing, so installing never restarts the audio of a session in use.
PIPEWIRE_CONF="${XDG_CONFIG_HOME:-$HOME/.config}/pipewire/pipewire.conf.d/60-feathery-stream.conf"
WIREPLUMBER_CONF="${XDG_CONFIG_HOME:-$HOME/.config}/wireplumber/wireplumber.conf.d/61-feathery-stream.conf"

install_audio_config() {
    mkdir -p "$(dirname "$PIPEWIRE_CONF")" "$(dirname "$WIREPLUMBER_CONF")"
    install -m 0644 config/pipewire/60-feathery-stream.conf "$PIPEWIRE_CONF"
    install -m 0644 config/wireplumber/61-feathery-stream.conf "$WIREPLUMBER_CONF"
    if command -v pw-cli >/dev/null && ! pw-cli ls Node 2>/dev/null | grep -q 'node.name = "feathery_stream"'; then
        pw-cli create-node adapter '{ factory.name=support.null-audio-sink node.name=feathery_stream node.description="FeatheryOne Stream" media.class=Audio/Source/Virtual audio.position=[FL FR] priority.session=0 monitor.channel-volumes=true object.linger=true }' >/dev/null ||
            echo "warning: the stream bus will appear the next time PipeWire starts" >&2
    fi
}

remove_audio_config() {
    rm -f -- "$PIPEWIRE_CONF" "$WIREPLUMBER_CONF"
}

if [[ ${1:-} == --uninstall ]]; then
    uninstall
    rm -rf -- "$OLD"
    echo "Core removed. The manifest at $MANIFEST was kept (delete it by hand if you want)."
    exit 0
fi

cargo test --workspace
# The phone app talks to the link service: its tests must pass before anything is installed.
if ! (cd "$LINK" && python3 -m unittest discover -q -s tests -t .); then
    echo "the link tests (phone app) failed; nothing was installed" >&2
    exit 1
fi
cargo build --release
# The single binary dispatches on argv[0]: invoked as feathery, it is the CLI.
(exec -a feathery "$BUILT" manifest check manifest.toml)

first=0
sudo -n test -x "$DEST" || first=1
mkdir -p "$(dirname "$UNIT_FILE")" "$(dirname "$MANIFEST")"
sudo -n install -d -m 0755 -o root -g root "$DESTDIR"
if (( ! first )); then
    sudo -n cp -a -- "$DEST" "$DESTDIR/featheryd.old"
fi
sudo -n install -m 0755 -o root -g root "$BUILT" "$DESTDIR/featheryd.new"
sudo -n mv -f -- "$DESTDIR/featheryd.new" "$DEST"
sudo -n ln -sfn featheryd "$DESTDIR/feathery"
if (( first )) && [[ -e $UNIT_FILE ]]; then
    previous_unit=$(mktemp)
    cp -a -- "$UNIT_FILE" "$previous_unit"
fi
install -m 0644 units/featheryd.service "$UNIT_FILE"
install_audio_config

# The machine's manifest is never overwritten: if it exists and differs from the repository, warn.
manifest_created=0
if [[ ! -e $MANIFEST ]]; then
    install -m 0644 manifest.toml "$MANIFEST"
    manifest_created=1
elif ! cmp -s manifest.toml "$MANIFEST"; then
    echo "warning: $MANIFEST differs from the repository manifest.toml; kept the machine's copy"
fi

# After the switch, the freshly written units go back to active mode.
./switch.sh --reapply
systemctl --user daemon-reload 2>/dev/null || true
systemctl --user enable "$UNIT" >/dev/null 2>&1 || true
systemctl --user restart "$UNIT" || true
sleep 1
if systemctl --user is-active --quiet "$UNIT"; then
    sudo -n rm -f -- "$DESTDIR/featheryd.old"
    if [[ -e $OLD ]]; then
        rm -rf -- "$OLD"
        echo "The old installation at $OLD was removed."
    fi
    echo "Installed in $DESTDIR ($(mode_of "$UNIT_FILE") mode). Log: journalctl --user -u $UNIT -b"
    install_root_service
    ./switch.sh --reapply
    sudo -n systemctl daemon-reload
    if ! root_smoke_test; then
        echo "the root service did not respond as expected; removed the root units (the current setup is unchanged)" >&2
        echo "  log: journalctl -u featheryd-root.service -b" >&2
        remove_root_service
        exit 1
    fi
    echo "Root service ready on its socket ($(mode_of "$SYSTEM_UNITS/featheryd-root.service") mode). Log: journalctl -u featheryd-root.service -b"
    # Liquid glass (optional in the colour settings): plugin built for the running Hyprland
    # and applied.
    if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
        ./glass-build.sh || echo "warning: liquid glass was skipped; the colour settings fall back to plain transparency" >&2
        "$HOME/.local/bin/glass" apply || true
    fi
    "$DESTDIR/feathery" shadow report || true
    exit 0
fi

echo "featheryd did not start; log: journalctl --user -u $UNIT -b" >&2
if (( first )); then
    if [[ -n $previous_unit ]]; then
        # Migration from the old install: the new binary is removed and the previous unit goes
        # back in place.
        remove_root_files
        mv -f -- "$previous_unit" "$UNIT_FILE"
        previous_unit=""
        systemctl --user daemon-reload 2>/dev/null || true
        systemctl --user enable "$UNIT" >/dev/null 2>&1 || true
        systemctl --user restart "$UNIT" || true
        previous_running
    else
        uninstall
        echo "First install rolled back: nothing was left behind." >&2
    fi
    (( manifest_created )) && rm -f -- "$MANIFEST"
else
    if sudo -n test -e "$DESTDIR/featheryd.old"; then
        sudo -n mv -f -- "$DESTDIR/featheryd.old" "$DEST"
    fi
    systemctl --user restart "$UNIT" || true
    previous_running
fi
exit 1
