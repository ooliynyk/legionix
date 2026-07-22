#!/bin/sh
# legionix installer — fresh install + self-update.
# Fetches the rolling-release tarball from the unlisted distribution gist,
# installs into /usr/local/bin and standard system paths, enables legionixd.

set -eu

GIST_ID="a5ee12fa3dec39b36de616b653c109aa"
BASE="https://gist.githubusercontent.com/ooliynyk/${GIST_ID}/raw"

# Always re-fetch the installer from the gist and delegate to it. Whatever
# copy sits on disk at /usr/local/bin/legionix-installer is often stale
# (users update infrequently), so bugs fixed in the gist would otherwise
# stay live until the next full reinstall. `LEGIONIX_INSTALLER_FRESH=1`
# breaks the recursion after we've exec'd the freshly-downloaded copy.
if [ "${LEGIONIX_INSTALLER_FRESH:-}" != "1" ]; then
    self=$(mktemp --suffix=.sh)
    curl -fsSL "$BASE/install.sh" -o "$self"
    chmod +x "$self"
    # Preserve every arg so --skip-gui-restart / --update reach the fresh
    # copy. When invoked non-root (`curl … | sh`), also delegate through
    # pkexec so the fresh script runs as root.
    if [ "$(id -u)" -ne 0 ]; then
        exec pkexec env LEGIONIX_INSTALLER_FRESH=1 "$self" "$@"
    fi
    exec env LEGIONIX_INSTALLER_FRESH=1 "$self" "$@"
fi

MODE=${1:-install}
# The GUI passes --skip-gui-restart so it can show its own confirmation
# dialog and self-relaunch on the user's terms.
[ "${2:-}" = "--skip-gui-restart" ] && SKIP_GUI_RESTART=1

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
    install -m644 "$PKG/dist/legionixd.desktop"      /usr/share/applications/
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

# Restart / start legionix-gui after install. The GUI owns tray lifecycle
# (spawns it on startup, kills+respawns on its own "Restart now" flow), so
# the installer never touches the tray directly — restarting the GUI is
# enough to bring the whole app onto the new binary.
# `SKIP_GUI_RESTART=1` skips this entirely (GUI update button sets it
# because it drives its own Slint restart dialog).
restart_processes() {
    [ "${SKIP_GUI_RESTART:-}" != "1" ] || return 0
    uid="${PKEXEC_UID:-${SUDO_UID:-}}"
    [ -n "$uid" ] || return 0
    uname=$(getent passwd "$uid" | cut -d: -f1)
    gui_pid=$(pgrep -u "$uid" -x legionix-gui | head -n1 || true)

    have_tty=0
    if : > /dev/tty 2>/dev/null; then
        have_tty=1
    fi
    if [ "$have_tty" != "1" ]; then
        return 0
    fi

    if [ -z "$gui_pid" ]; then
        printf "%s" "-> legionix-gui is not running. Start it? [Y/n] " > /dev/tty
        read -r answer < /dev/tty || answer=y
        case "$answer" in
            n|N|no|No) echo "-> not starting legionix-gui"; return 0 ;;
        esac
        echo "-> starting legionix-gui as $uname"
        su - "$uname" -c "setsid /usr/local/bin/legionix-gui </dev/null >/dev/null 2>&1 &" || true
        return 0
    fi

    printf "%s" "-> legionix-gui is running (pid $gui_pid). Restart? [Y/n] " > /dev/tty
    read -r answer < /dev/tty || answer=y
    case "$answer" in
        n|N|no|No) echo "-> leaving legionix-gui running on the old binary"; return 0 ;;
    esac

    # Snapshot the GUI's env so the relaunched process finds the same
    # Wayland/X11/DBus session — pkexec strips these when it re-execs us
    # as root, so we can't read them from our own environment.
    env_str=$(tr '\0' '\n' < "/proc/$gui_pid/environ" \
        | grep -E '^(DISPLAY|WAYLAND_DISPLAY|DBUS_SESSION_BUS_ADDRESS|XDG_RUNTIME_DIR)=' \
        | tr '\n' ' ' || true)
    echo "-> restarting legionix-gui (pid $gui_pid) as $uname"
    kill "$gui_pid" 2>/dev/null || true
    sleep 1
    su - "$uname" -c "$env_str setsid /usr/local/bin/legionix-gui </dev/null >/dev/null 2>&1 &" || true
}
restart_processes

echo "-> done"
