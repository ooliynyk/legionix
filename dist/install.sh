#!/bin/sh
# legionix installer — fresh install + self-update.
# Fetches the rolling-release tarball from the unlisted distribution gist,
# installs into /usr/local/bin and standard system paths, enables legionixd.

set -eu

MODE=${1:-install}
# The GUI passes --skip-gui-restart so it can show its own confirmation
# dialog and self-relaunch on the user's terms.
[ "${2:-}" = "--skip-gui-restart" ] && SKIP_GUI_RESTART=1
GIST_ID="a5ee12fa3dec39b36de616b653c109aa"
BASE="https://gist.githubusercontent.com/ooliynyk/${GIST_ID}/raw"

# When invoked as `curl … | sh`, `$0` is not a real file — `pkexec "$0"` then
# resolves to `/usr/sbin/install` off PATH and dies with "cannot execute
# binary file". Re-download self into a temp file first, then hand THAT to
# pkexec so the root run has a real script path to work with.
if [ "$(id -u)" -ne 0 ]; then
    self=$(mktemp --suffix=.sh)
    curl -fsSL "$BASE/install.sh" -o "$self"
    chmod +x "$self"
    exec pkexec "$self" "$MODE"
fi

# Gist API refuses binary uploads, so the tarball is stored base64-encoded.
# Compression is zstd (better ratio than gzip + fast decode); `tar --zstd`
# is standard on util-linux ≥ 2.32 (all mainstream distros since 2020).
ASSET_B64="legionix-latest-x86_64.tar.zst.b64"
ASSET="legionix-latest-x86_64.tar.zst"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

require() {
    for c in "$@"; do
        command -v "$c" >/dev/null 2>&1 || { echo >&2 "missing: $c"; exit 1; }
    done
}
require curl tar install base64 zstd

echo "-> downloading $ASSET"
curl -fsSL "$BASE/$ASSET_B64" | base64 -d > "$TMP/$ASSET"

echo "-> extracting"
tar --zstd -xf "$TMP/$ASSET" -C "$TMP"
PKG="$TMP/legionix-latest-x86_64"
[ -d "$PKG" ] || { echo >&2 "unexpected archive layout"; exit 1; }

echo "-> installing binaries into /usr/local/bin"
install -m755 "$PKG/bin/legionix"      /usr/local/bin/
install -m755 "$PKG/bin/legionixd"     /usr/local/bin/
install -m755 "$PKG/bin/legionix-gui"  /usr/local/bin/
install -m755 "$PKG/bin/legionix-tray" /usr/local/bin/

if [ "$MODE" = "install" ]; then
    echo "-> installing dist files"
    install -m644 "$PKG/dist/dev.legionix.conf"      /usr/share/dbus-1/system.d/
    install -m644 "$PKG/dist/dev.legionix.policy"    /usr/share/polkit-1/actions/
    install -m644 "$PKG/dist/legionixd.service"      /etc/systemd/system/
    install -m644 "$PKG/dist/legionix-gui.desktop"   /usr/share/applications/
    install -m644 "$PKG/dist/legionix-tray.desktop"  /etc/xdg/autostart/
    install -d /usr/share/icons/hicolor/scalable/apps
    install -m644 "$PKG/dist/legionix-mark.svg"      /usr/share/icons/hicolor/scalable/apps/legionix.svg
    install -m755 "$PKG/dist/install.sh"             /usr/local/bin/legionix-installer

    echo "-> daemon-reload + enable+start legionixd"
    systemctl daemon-reload
    systemctl enable --now legionixd
else
    if ! cmp -s "$PKG/dist/dev.legionix.policy" /usr/share/polkit-1/actions/dev.legionix.policy 2>/dev/null; then
        install -m644 "$PKG/dist/dev.legionix.policy"    /usr/share/polkit-1/actions/
    fi
    if ! cmp -s "$PKG/dist/legionix-mark.svg" /usr/share/icons/hicolor/scalable/apps/legionix.svg 2>/dev/null; then
        install -d /usr/share/icons/hicolor/scalable/apps
        install -m644 "$PKG/dist/legionix-mark.svg"      /usr/share/icons/hicolor/scalable/apps/legionix.svg
    fi
    if ! cmp -s "$PKG/dist/legionix-tray.desktop" /etc/xdg/autostart/legionix-tray.desktop 2>/dev/null; then
        install -m644 "$PKG/dist/legionix-tray.desktop"  /etc/xdg/autostart/
    fi
    install -m755 "$PKG/dist/install.sh"             /usr/local/bin/legionix-installer
    echo "-> restarting legionixd"
    systemctl restart legionixd
fi

# GNOME (and some other DEs) cache the hicolor icon set and the .desktop
# database; skip these on systems that don't provide the tools.
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t /usr/share/icons/hicolor 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi

# Restart legionix-tray so the just-installed binary owns the SNI icon.
# On a fresh install we spawn one so users don't have to log out; on
# update we kill+respawn.
restart_tray() {
    uid="${PKEXEC_UID:-${SUDO_UID:-}}"
    [ -n "$uid" ] || return 0
    uname=$(getent passwd "$uid" | cut -d: -f1)
    pkill -u "$uid" -x legionix-tray 2>/dev/null || true
    sleep 1
    echo "-> starting legionix-tray as $uname"
    su - "$uname" -c "setsid /usr/local/bin/legionix-tray </dev/null >/dev/null 2>&1 &" || true
}
restart_tray

# Offer to restart (if running) or start (if not) legionix-gui as the
# invoking user. `SKIP_GUI_RESTART=1` skips both — used by the GUI update
# button so it can show its own confirmation dialog instead.
restart_gui() {
    [ "${SKIP_GUI_RESTART:-}" != "1" ] || return 0
    uid="${PKEXEC_UID:-${SUDO_UID:-}}"
    [ -n "$uid" ] || return 0
    uname=$(getent passwd "$uid" | cut -d: -f1)
    pid=$(pgrep -u "$uid" -x legionix-gui | head -n1 || true)

    # `[ -c /dev/tty ]` isn't enough — the device file always exists, but under
    # pkexec the process has no controlling terminal and open() fails. Probe by
    # trying to write; only prompt when the terminal is actually attached.
    have_tty=0
    if : > /dev/tty 2>/dev/null; then
        have_tty=1
    fi

    if [ -z "$pid" ]; then
        # Fresh install path — nothing running to inherit env from. Ask
        # before spawning; the su login shell picks up DISPLAY/WAYLAND from
        # the user's systemd session on modern distros.
        if [ "$have_tty" = "1" ]; then
            printf "%s" "-> legionix-gui is not running. Start it? [Y/n] " > /dev/tty
            read -r answer < /dev/tty || answer=y
            case "$answer" in
                n|N|no|No) echo "-> not starting legionix-gui"; return 0 ;;
            esac
        else
            # Non-interactive install (e.g. system provisioning script) —
            # don't spawn a GUI window uninvited.
            return 0
        fi
        echo "-> starting legionix-gui as $uname"
        su - "$uname" -c "setsid /usr/local/bin/legionix-gui </dev/null >/dev/null 2>&1 &" || true
        return 0
    fi

    if [ "$have_tty" = "1" ]; then
        printf "%s" "-> legionix-gui is running (pid $pid). Restart it? [Y/n] " > /dev/tty
        read -r answer < /dev/tty || answer=y
        case "$answer" in
            n|N|no|No) echo "-> leaving legionix-gui running (old binary until you relaunch it)"; return 0 ;;
        esac
    fi
    env_str=$(tr '\0' '\n' < "/proc/$pid/environ" \
        | grep -E '^(DISPLAY|WAYLAND_DISPLAY|DBUS_SESSION_BUS_ADDRESS|XDG_RUNTIME_DIR)=' \
        | tr '\n' ' ' || true)
    echo "-> restarting legionix-gui (pid $pid) as $uname"
    kill "$pid" 2>/dev/null || true
    sleep 1
    su - "$uname" -c "$env_str setsid /usr/local/bin/legionix-gui </dev/null >/dev/null 2>&1 &" || true
}
restart_gui

echo "-> done"
