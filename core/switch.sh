#!/usr/bin/env bash
# The switch: featheryd starts acting (active mode) and the existing pieces it replaces are
# archived, so `./switch.sh --undo` can bring them back. Only the modules the core already has
# are switched (core, session, health, integrity, dual-boot, stream); snapshots, updates,
# palette and link stay with the existing pieces.
#
#   ./switch.sh           activates (whatever holds D-Bus names takes effect from the next login)
#   ./switch.sh --undo    puts everything back as it was, from the switch archive
#   ./switch.sh --status  says whether the switch is done and since when
#   ./switch.sh --reapply puts the units back in active mode after an ./install.sh
set -euo pipefail
cd "$(dirname "$0")"

DESTDIR=/usr/local/libexec/featheryone
BIN="$DESTDIR/featheryd"
FEATHERY="$DESTDIR/feathery"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
UNITS="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
DBUS="$DATA/dbus-1/services"
LOCALBIN="$HOME/.local/bin"
ARCHIVE="$DATA/featheryone/troca"
SYSTEM_UNITS=/etc/systemd/system
UNIT=featheryd.service

# Existing units the core replaces (any that do not exist are skipped).
OLD_UNITS=(
    hypr-game-monitor.service notif-sound.service sni-watcher.service bluetooth-agent.service
    cosmic-bridge.service discord-vc-restore.service pc-health.timer pc-health.service
    millennium-hooks.path millennium-hooks.service equicord-reinject.path equicord-reinject.service
    steam-glassdusk-sync.path steam-glassdusk-sync.service
    caelestia-icon-refresh.path caelestia-icon-refresh.service
)
# Stopped immediately: none of them holds a D-Bus name or runs apps in its own cgroup.
STOP_NOW=(
    hypr-game-monitor.service notif-sound.service pc-health.timer millennium-hooks.path
    equicord-reinject.path steam-glassdusk-sync.path caelestia-icon-refresh.path
)
# Names that become the single binary (dispatch is on argv[0]).
LINKS=(
    mic-toggle hypr-peek-desktop hypr-window-audio swappy-screenshot gsr-replay gsr-replay-saved
    os-switch os-switch-sync discord-vc pc-health hypr-monitor workspace-cycle game-mode-hook glass
    hdr-toggle
)
# D-Bus services the core serves: activation now starts featheryd.
DBUS_NAMES=(com.system76.CosmicSettingsDaemon org.freedesktop.FileManager1 org.kde.StatusNotifierWatcher)

die() { echo "switch.sh: $*" >&2; exit 1; }

game_open() {
    pgrep -af '\.exe|steam_app' | grep -v pgrep | grep -q . ||
        systemctl --user is-active --quiet gsr-replay.service
}

set_active_flag() { # $1 = add | remove
    local unit_file="$UNITS/$UNIT" root_unit="$SYSTEM_UNITS/featheryd-root.service"
    local boot_unit="$SYSTEM_UNITS/featheryd-boot.service"
    if [[ $1 == add ]]; then
        sed -i 's|^ExecStart=\(.*featheryd\)$|ExecStart=\1 --active|' "$unit_file"
        sudo -n sed -i 's|^ExecStart=\(.*featheryd root\)$|ExecStart=\1 --active|' "$root_unit"
        sudo -n sed -i 's|^ExecStart=\(.*featheryd root boot\)$|ExecStart=\1 --active|' "$boot_unit"
    else
        sed -i 's| --active$||' "$unit_file"
        sudo -n sed -i 's| --active$||' "$root_unit" "$boot_unit"
    fi
}

activate() {
    [[ -e $ARCHIVE ]] && die "the switch was already done on $(cat "$ARCHIVE/when"); undo it with --undo first"
    [[ -x $BIN ]] || die "featheryd is not installed (run ./install.sh)"
    systemctl --user is-active --quiet "$UNIT" || die "$UNIT is not running"
    game_open && die "a game is open or replay is on; the switch waits for the game to close"
    if "$FEATHERY" doctor | grep -q '^error:'; then
        "$FEATHERY" doctor | grep '^error:' >&2
        die "doctor reports errors; fix them before the switch"
    fi

    mkdir -p "$ARCHIVE"/{units,dbus,bin,system}
    date -Iseconds >"$ARCHIVE/when"
    : >"$ARCHIVE/enabled.list"
    for unit in "${OLD_UNITS[@]}"; do
        [[ -e $UNITS/$unit ]] || continue
        state=$(systemctl --user is-enabled "$unit" 2>/dev/null || true)
        echo "$unit $state" >>"$ARCHIVE/enabled.list"
        cp -a -- "$UNITS/$unit" "$ARCHIVE/units/"
    done
    for name in "${DBUS_NAMES[@]}"; do
        file="$DBUS/$name.service"
        [[ -e $file ]] && cp -a -- "$file" "$ARCHIVE/dbus/"
        printf '[D-BUS Service]\nName=%s\nExec=/bin/false\nSystemdService=%s\n' "$name" "$UNIT" >"$file"
    done
    for name in "${LINKS[@]}"; do
        target="$LOCALBIN/$name"
        [[ -e $target || -L $target ]] && mv -- "$target" "$ARCHIVE/bin/"
        ln -s "$BIN" "$target"
    done
    # The NTFS repair moves out of the mount's OnFailure: the daemon watches the mount unit and
    # requests the action.
    for dropin in "$SYSTEM_UNITS"/*.mount.d/ntfs-dirty-fix.conf; do
        [[ -e $dropin ]] || continue
        mount_dir=$(basename "$(dirname "$dropin")")
        mkdir -p "$ARCHIVE/system/$mount_dir"
        sudo -n cp -a -- "$dropin" "$ARCHIVE/system/$mount_dir/"
        sudo -n rm -f -- "$dropin"
    done
    sudo -n cp -a -- "$SYSTEM_UNITS/featheryd-root.service" "$SYSTEM_UNITS/featheryd-boot.service" "$ARCHIVE/system/"
    set_active_flag add

    while read -r unit _; do
        systemctl --user disable "$unit" >/dev/null 2>&1 || true
    done <"$ARCHIVE/enabled.list"
    for unit in "${STOP_NOW[@]}"; do
        systemctl --user stop "$unit" 2>/dev/null || true
    done
    sudo -n systemctl daemon-reload
    systemctl --user daemon-reload
    systemctl --user restart "$UNIT"
    sleep 2
    if ! systemctl --user is-active --quiet "$UNIT"; then
        echo "featheryd did not start in active mode; undoing" >&2
        undo
        exit 1
    fi
    echo "Switch done: featheryd in active mode. Old pieces archived in $ARCHIVE."
    echo "The tray, COSMIC and Bluetooth pairing move to the core at the next login."
}

undo() {
    [[ -e $ARCHIVE ]] || die "there is no switch to undo"
    for file in "$ARCHIVE"/bin/*; do
        [[ -e $file || -L $file ]] || continue
        rm -f -- "$LOCALBIN/$(basename "$file")"
        mv -- "$file" "$LOCALBIN/"
    done
    for name in "${DBUS_NAMES[@]}"; do
        if [[ -e $ARCHIVE/dbus/$name.service ]]; then
            cp -a -- "$ARCHIVE/dbus/$name.service" "$DBUS/"
        else
            rm -f -- "$DBUS/$name.service"
        fi
    done
    for dir in "$ARCHIVE"/system/*.mount.d; do
        [[ -d $dir ]] || continue
        sudo -n mkdir -p "$SYSTEM_UNITS/$(basename "$dir")"
        sudo -n cp -a -- "$dir"/. "$SYSTEM_UNITS/$(basename "$dir")/"
    done
    set_active_flag remove
    sudo -n systemctl daemon-reload
    systemctl --user daemon-reload
    while read -r unit state; do
        case $state in
            enabled) systemctl --user enable "$unit" >/dev/null 2>&1 || true ;;
        esac
    done <"$ARCHIVE/enabled.list"
    for unit in "${STOP_NOW[@]}"; do
        grep -q "^$unit enabled" "$ARCHIVE/enabled.list" && systemctl --user start "$unit" 2>/dev/null || true
    done
    systemctl --user restart "$UNIT"
    mv -- "$ARCHIVE" "$ARCHIVE.undone-$(date +%Y%m%d-%H%M%S)"
    echo "Switch undone: the previous pieces are back and featheryd is in shadow mode."
    echo "The tray, COSMIC and Bluetooth pairing go back to the previous pieces at the next login."
}

case "${1:-}" in
    "") activate ;;
    --undo) undo ;;
    --reapply)
        if [[ -e $ARCHIVE ]]; then
            set_active_flag remove
            set_active_flag add
            # A new name in the list (e.g. workspace-cycle) gets its link without redoing the
            # switch.
            for name in "${LINKS[@]}"; do
                target="$LOCALBIN/$name"
                [[ $(readlink -- "$target") == "$BIN" ]] && continue
                [[ -e $target || -L $target ]] && mv -- "$target" "$ARCHIVE/bin/"
                ln -s "$BIN" "$target"
            done
        fi
        ;;
    --status)
        if [[ -e $ARCHIVE ]]; then
            echo "switch done on $(cat "$ARCHIVE/when"); archive: $ARCHIVE"
        else
            echo "no switch: featheryd in shadow mode"
        fi
        ;;
    *) die "usage: ./switch.sh [--undo|--status|--reapply]" ;;
esac
