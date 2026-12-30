#!/bin/sh
# Run only inside a disposable Linux VM with two unprivileged users and Xvfb.
# sh scripts/test-linux-vault.sh /absolute/path/to/linux_vault_loopback user1 user2
set -eu
if [ "${1:-}" = --session ]; then
    [ "$(id -u)" != 0 ] && [ -f "$HOME/.yl-disposable" ] || exit 1
    export YL_DISPOSABLE_VAULT=1 YUANLIAN_CONFIG_DIR="$HOME/profile"
    export XDG_RUNTIME_DIR="$HOME/run" XDG_DATA_HOME="$HOME/.local/share" XDG_CONFIG_HOME="$HOME/.config"
    mkdir -p "$XDG_RUNTIME_DIR"
    chmod 700 "$XDG_RUNTIME_DIR"
    printf '%s' "disposable VM only" | gnome-keyring-daemon --unlock --components=secrets >/dev/null
    check_error() {
        if "$2" fingerprint >"$HOME/error" 2>&1; then exit 1; fi
        grep -q "$1" "$HOME/error"
    }
    case "$3" in
        first)
            "$2" seed
            "$2" crud
            "$2" invalid
            echo 'L0.1 create, read, replace, delete, duplicate and corrupt records OK'
            "$2" fingerprint >"$HOME/fp" &
            other=$!
            "$2" fingerprint >"$HOME/fp2"
            wait "$other"
            cmp "$HOME/fp" "$HOME/fp2"
            "$2" restore
            "$2" loopback >"$HOME/before"
            "$2" loopback >"$HOME/after"
            cmp "$HOME/before" "$HOME/after"
            echo "L0.2 $(id -u) restart OK $(cat "$HOME/after")"
            (unset DISPLAY WAYLAND_DISPLAY; check_error '图形桌面' "$2")
            (export DBUS_SESSION_BUS_ADDRESS="unix:path=$HOME/no-bus"; check_error 'Secret Service' "$2")
            (export DBUS_SESSION_BUS_ADDRESS="unix:path=/dev/null"; check_error '拒绝访问' "$2")
            "$2" locked
            echo 'L0.4 locked, unavailable, missing identity, restore and concurrent creation OK'
            ;;
        other)
            "$2" isolate
            "$2" crud
            "$2" loopback >"$HOME/second"
            echo "L0.3 $(id -u) isolated OK $(cat "$HOME/second")"
            ;;
        recheck)
            "$2" check
            "$2" fingerprint >"$HOME/restored"
            cmp "$HOME/fp" "$HOME/restored"
            "$2" loopback >"$HOME/restarted"
            cmp "$HOME/before" "$HOME/restarted"
            echo "L0.3 $(id -u) keyring restart and original credential OK"
            ;;
    esac
    exit 0
fi

[ "$(id -u)" = 0 ] && [ "${YL_ISOLATED_VM:-}" = 1 ] || {
    echo "Requires YL_ISOLATED_VM=1 in a disposable test VM" >&2
    exit 1
}
: "${DISPLAY:?Start Xvfb first}"
test -x "$1"
a=$(id -u "$2")
b=$(id -u "$3")
[ "$a" != "$b" ] && [ "$a" != 0 ] && [ "$b" != 0 ] || exit 1
root=$(mktemp -d)
chmod 711 "$root"
cp "$0" "$root/session"
cp "$1" "$root/fixture"
chmod 755 "$root/session" "$root/fixture"
for uid in "$a" "$b"; do
    mkdir -m 700 "$root/$uid"
    touch "$root/$uid/.yl-disposable"
    chown "$uid" "$root/$uid"
done
run_session() {
    su "$1" -s /bin/sh -c "export HOME='$root/$2' DISPLAY='$DISPLAY'
        unset DBUS_SESSION_BUS_ADDRESS GNOME_KEYRING_CONTROL
        exec dbus-run-session -- sh '$root/session' --session '$root/fixture' '$3'"
}
run_session "$2" "$a" first
run_session "$3" "$b" other
run_session "$2" "$a" recheck
echo "linux_vault_loopback PASS"
