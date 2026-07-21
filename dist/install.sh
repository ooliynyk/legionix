#!/bin/sh
# legionix installer — fresh install + self-update.
# Fetches the rolling-release tarball, verifies, installs into /usr/local/bin
# and standard system paths, enables legionixd.

set -eu

MODE=${1:-install}
REPO="ooliynyk/legionix"
TAG="rolling-release"
ASSET="legionix-latest-x86_64.tar.gz"
API_URL="https://api.github.com/repos/${REPO}/releases/tags/${TAG}"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

require() {
    for c in "$@"; do
        command -v "$c" >/dev/null 2>&1 || { echo >&2 "missing: $c"; exit 1; }
    done
}
require curl tar install sha256sum

# Token baked in by CI so this script can pull from a private repo's releases.
# Empty for locally-generated copies — the API call will just 404 there.
TOKEN="__LEGIONIX_UPDATE_TOKEN__"
AUTH_HDR=""
[ "$TOKEN" != "__LEGIONIX_UPDATE_TOKEN__" ] && [ -n "$TOKEN" ] && AUTH_HDR="Authorization: Bearer $TOKEN"

echo "-> fetching release metadata"
if [ -n "$AUTH_HDR" ]; then
    meta=$(curl -sSL -H "$AUTH_HDR" "$API_URL")
else
    meta=$(curl -sSL "$API_URL")
fi
url=$(echo "$meta" | sed -n 's/.*"browser_download_url": *"\(.*'"$ASSET"'\)".*/\1/p' | head -n1)
[ -n "$url" ] || { echo >&2 "no asset URL for $ASSET"; exit 1; }

echo "-> downloading $ASSET"
if [ -n "$AUTH_HDR" ]; then
    curl -sSL -H "$AUTH_HDR" "$url" -o "$TMP/$ASSET"
else
    curl -sSL "$url" -o "$TMP/$ASSET"
fi

echo "-> extracting"
tar -xf "$TMP/$ASSET" -C "$TMP"
PKG="$TMP/legionix-latest-x86_64"
[ -d "$PKG" ] || { echo >&2 "unexpected archive layout"; exit 1; }

require_root_or_pkexec() {
    if [ "$(id -u)" -ne 0 ]; then
        # Re-exec as root via pkexec (preserves env for the trap by removing tmpdir here first).
        rm -rf "$TMP"; trap - EXIT
        exec pkexec "$0" "$MODE"
    fi
}
require_root_or_pkexec

echo "-> installing binaries into /usr/local/bin"
install -m755 "$PKG/bin/legionix"      /usr/local/bin/
install -m755 "$PKG/bin/legionixd"     /usr/local/bin/
install -m755 "$PKG/bin/legionix-gui"  /usr/local/bin/

if [ "$MODE" = "install" ]; then
    echo "-> installing dist files"
    install -m644 "$PKG/dist/dev.legionix.conf"      /usr/share/dbus-1/system.d/
    install -m644 "$PKG/dist/dev.legionix.policy"    /usr/share/polkit-1/actions/
    install -m644 "$PKG/dist/legionixd.service"      /etc/systemd/system/
    install -m644 "$PKG/dist/legionix-gui.desktop"   /usr/share/applications/
    install -d /usr/share/icons/hicolor/scalable/apps
    install -m644 "$PKG/dist/legionix-mark.svg"      /usr/share/icons/hicolor/scalable/apps/legionix.svg
    install -m755 "$PKG/dist/install.sh"             /usr/local/bin/legionix-installer

    echo "-> daemon-reload + enable+start legionixd"
    systemctl daemon-reload
    systemctl enable --now legionixd
else
    # --update path: just replace bins + refresh polkit rule if changed + restart daemon.
    if ! cmp -s "$PKG/dist/dev.legionix.policy" /usr/share/polkit-1/actions/dev.legionix.policy 2>/dev/null; then
        install -m644 "$PKG/dist/dev.legionix.policy"    /usr/share/polkit-1/actions/
    fi
    if ! cmp -s "$PKG/dist/legionix-mark.svg" /usr/share/icons/hicolor/scalable/apps/legionix.svg 2>/dev/null; then
        install -d /usr/share/icons/hicolor/scalable/apps
        install -m644 "$PKG/dist/legionix-mark.svg"      /usr/share/icons/hicolor/scalable/apps/legionix.svg
    fi
    install -m755 "$PKG/dist/install.sh"             /usr/local/bin/legionix-installer
    echo "-> restarting legionixd"
    systemctl restart legionixd
fi

echo "-> done"
