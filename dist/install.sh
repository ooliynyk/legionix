#!/bin/sh
# legionix installer — fresh install + self-update.
# Fetches the rolling-release tarball from the unlisted distribution gist,
# installs into /usr/local/bin and standard system paths, enables legionixd.

set -eu

GIST_ID="a5ee12fa3dec39b36de616b653c109aa"
BASE="https://gist.githubusercontent.com/ooliynyk/${GIST_ID}/raw"

# A local package deliberately skips self-refresh/download, but still enters
# through this same installer and lifecycle. It requires a custom prerelease
# build version so it can never masquerade as an official release.
MODE=${1:-install}
LOCAL_PACKAGE=""
BUILD_VERSION=""
if [ "$MODE" = "--local-package" ]; then
    [ "$#" -ge 3 ] || {
        echo >&2 "usage: legionix-installer --local-package ABS_PATH CUSTOM_VERSION [--skip-gui-restart]"
        exit 2
    }
    LOCAL_PACKAGE=$2
    BUILD_VERSION=$3
    MODE=update
    shift 3
fi

if [ -n "$LOCAL_PACKAGE" ] && [ "$(id -u)" -ne 0 ]; then
    # The installed, root-owned path is the exact executable authorized by
    # dev.legionix.install-local. Keep the caller-prepared package path and
    # remaining lifecycle flags intact across the privilege boundary.
    exec pkexec /usr/local/bin/legionix-installer \
        --local-package "$LOCAL_PACKAGE" "$BUILD_VERSION" "$@"
fi

# Always re-fetch the remote installer from the gist and delegate to it. Whatever
# copy sits on disk at /usr/local/bin/legionix-installer is often stale
# (users update infrequently), so bugs fixed in the gist would otherwise
# stay live until the next full reinstall. `LEGIONIX_INSTALLER_FRESH=1`
# breaks the recursion after we've exec'd the freshly-downloaded copy.
if [ -z "$LOCAL_PACKAGE" ] && [ "${LEGIONIX_INSTALLER_FRESH:-}" != "1" ]; then
    self=$(mktemp --suffix=.sh)
    # Bust Fastly's ~5-min CDN cache on the gist raw URL — unique query
    # param + no-cache header force a fresh origin fetch. Same pattern
    # as legionix-gui/src/update.rs for metadata.json.
    curl -fsSL -H 'Cache-Control: no-cache' -H 'Pragma: no-cache' \
        "$BASE/install.sh?t=$(date +%s)" -o "$self"
    chmod +x "$self"
    # Preserve every arg so --skip-gui-restart / --update reach the fresh
    # copy. When invoked non-root (`curl … | sh`), also delegate through
    # pkexec so the fresh script runs as root.
    if [ "$(id -u)" -ne 0 ]; then
        exec pkexec env LEGIONIX_INSTALLER_FRESH=1 "$self" "$@"
    fi
    exec env LEGIONIX_INSTALLER_FRESH=1 "$self" "$@"
fi

# The GUI passes --skip-gui-restart so it can show its own confirmation
# dialog and self-relaunch on the user's terms.
for arg in "$@"; do
    [ "$arg" = "--skip-gui-restart" ] && SKIP_GUI_RESTART=1
done

# Machine-readable progress markers. The GUI installer dialog parses lines
# of the form `##STEP:N/T:key` to advance a progress bar and translate the
# step label; other stdout still shows in the log tail.
STEP_TOTAL=8
step() { printf '##STEP:%s/%s:%s\n' "$1" "$STEP_TOTAL" "$2"; }
warn() { printf '##WARN:%s\n' "$1"; }

# Release component of the DKMS package name. A composite build-input hash is
# appended after extraction so rebuilt rolling packages never collide under
# one semantic version.
DKMS_MODULE="legionix-wmi-bridge"
DKMS_RELEASE="@LEGIONIX_VERSION@"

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
require install sha256sum cut runuser systemd-run xargs
if [ -z "$LOCAL_PACKAGE" ]; then
    require curl tar base64 zstd
else
    case "$LOCAL_PACKAGE" in
        /*) ;;
        *) echo >&2 "local package path must be absolute"; exit 2 ;;
    esac
    case "$BUILD_VERSION" in
        *-local.*) ;;
        *) echo >&2 "local build version must contain the -local. prerelease marker"; exit 2 ;;
    esac
    case "$BUILD_VERSION" in
        *[!0-9A-Za-z.+-]*|'') echo >&2 "invalid local build version"; exit 2 ;;
    esac
    [ -d "$LOCAL_PACKAGE" ] && [ ! -L "$LOCAL_PACKAGE" ] || {
        echo >&2 "local package directory is missing or is a symlink"
        exit 2
    }
    for relative in \
        bin/legionix bin/legionixd bin/legionix-gui bin/legionix-tray \
        dist/install.sh \
        dist/legionix-wmi-bridge/legionix-wmi-bridge.c \
        dist/legionix-wmi-bridge/bios-graphics-transaction.h \
        dist/legionix-wmi-bridge/gpu-mode-transaction.h \
        dist/legionix-wmi-bridge/install-lifecycle.sh \
        dist/legionix-wmi-bridge/Makefile \
        dist/legionix-wmi-bridge/dkms.conf; do
        [ -f "$LOCAL_PACKAGE/$relative" ] && [ ! -L "$LOCAL_PACKAGE/$relative" ] || {
            echo >&2 "local package file is missing or is a symlink: $relative"
            exit 2
        }
    done
    DKMS_RELEASE=$BUILD_VERSION
fi

# Build + install the optional legionix-wmi-bridge kernel module via DKMS.
# The module publishes /sys/class/hwmon/hwmonN/fan{1,2}_input for Legion
# Gaming AMD firmware. Mainline support evolves per endpoint, not per kernel
# version: native v7.2+ attributes do not replace the legacy GPU working-mode
# protocol. Install it whenever the firmware probe accepts it; systems without
# dkms/headers simply keep all other Legionix features minus bridge controls.
#
# Declared BEFORE the main install/update branches call it — bash resolves
# function names at call time, not parse time, so a call at line 83 would
# fail with `command not found` if the definition lived at line 122.
install_dkms_module() {
    KVER=$(uname -r)
    if ! command -v dkms >/dev/null 2>&1; then
        step 6 step_dkms_skip
        echo "-> dkms not installed; skipping fan-RPM bridge (install 'dkms' + kernel headers to enable)"
        warn dkms
        return 0
    fi
    if [ ! -d "/lib/modules/$KVER/build" ]; then
        step 6 step_dkms_skip
        echo "-> kernel headers for $KVER not installed; skipping fan-RPM bridge"
        warn dkms
        return 0
    fi
    require awk cmp find grep head modinfo modprobe readlink sed
    step 6 step_dkms

    bridge_dir="$PKG/dist/legionix-wmi-bridge"
    bridge_lifecycle="$bridge_dir/install-lifecycle.sh"
    [ -f "$bridge_lifecycle" ] || {
        echo >&2 "-> bridge lifecycle helper is missing"
        return 1
    }
    # shellcheck source=legionix-wmi-bridge/install-lifecycle.sh
    . "$bridge_lifecycle"
    KMOD_MODULE="legionix_wmi_bridge"

    activate_installed_bridge() {
        if bridge_loaded "$KMOD_MODULE" &&
            bridge_loaded_matches_disk "$DKMS_MODULE" "$KVER" "$KMOD_MODULE"; then
            echo "-> running bridge matches the installed module"
            return 0
        fi

        if bridge_loaded "$KMOD_MODULE"; then
            echo "-> running bridge differs from the installed module: $(bridge_identity_summary "$DKMS_MODULE" "$KVER" "$KMOD_MODULE")"
        else
            echo "-> bridge is not loaded; activating the installed module"
        fi

        if bridge_reload_from_disk "$DKMS_MODULE" "$KVER" "$KMOD_MODULE"; then
            echo "-> bridge activated and verified: $(bridge_identity_summary "$DKMS_MODULE" "$KVER" "$KMOD_MODULE")"
            return 0
        fi

        case "$BRIDGE_RELOAD_STATE" in
            unload_failed)
                echo "-> bridge is busy; the running copy remains intact and the installed copy will activate after reboot"
                ;;
            load_failed)
                echo >&2 "-> bridge unloaded but the installed copy could not be loaded"
                warn dkms
                ;;
            verify_failed)
                echo >&2 "-> bridge reloaded but loaded-vs-disk provenance did not verify"
                warn dkms
                ;;
            *)
                echo >&2 "-> bridge activation failed with an unknown lifecycle state"
                warn dkms
                ;;
        esac
        echo "##REBOOT_REQUIRED:kernel_bridge"
        return 0
    }

    bridge_hash=$(
        for input in \
            legionix-wmi-bridge.c bios-graphics-transaction.h \
            gpu-mode-transaction.h \
            install-lifecycle.sh Makefile dkms.conf; do
            sha256sum "$bridge_dir/$input" | cut -d' ' -f1
        done |
            sha256sum |
            cut -c1-12
    )
    DKMS_VERSION="${DKMS_RELEASE}+${bridge_hash}"
    DKMS_ARCH=$(uname -m)
    DKMS_TREE="/var/lib/dkms/$DKMS_MODULE"

    dkms_bridge_records() {
        bridge_dkms_status_records "$DKMS_MODULE"
    }

    dkms_installed_versions() {
        dkms_bridge_records |
            awk -F '\t' -v module="$DKMS_MODULE" -v kernel="$KVER" \
                '$1 == module && $3 == kernel && $4 ~ /^installed/ { print $2 }'
    }

    dkms_version_ready() {
        version=$1
        [ -f "/usr/src/${DKMS_MODULE}-${version}/dkms.conf" ] || return 1
        active=$(readlink "$DKMS_TREE/kernel-$KVER-$DKMS_ARCH" 2>/dev/null || true)
        [ "$active" = "$version/$KVER/$DKMS_ARCH" ] || return 1
        dkms_installed_versions | grep -Fxq "$version" || return 1

        built=$(find "$DKMS_TREE/$version/$KVER/$DKMS_ARCH/module" \
            -maxdepth 1 -type f -name "${DKMS_MODULE}.ko*" -print 2>/dev/null |
            head -n1)
        resolved=$(modinfo -k "$KVER" -n "$DKMS_MODULE" 2>/dev/null || true)
        [ -n "$built" ] && [ -f "$built" ] || return 1
        [ -n "$resolved" ] && [ -f "$resolved" ] || return 1
        cmp -s "$built" "$resolved"
    }

    dkms_inputs_match() {
        version=$1
        registered="/usr/src/${DKMS_MODULE}-${version}"
        [ -f "$registered/legionix-wmi-bridge.c" ] &&
            [ -f "$registered/bios-graphics-transaction.h" ] &&
            [ -f "$registered/gpu-mode-transaction.h" ] &&
            [ -f "$registered/install-lifecycle.sh" ] &&
            [ -f "$registered/Makefile" ] &&
            [ -f "$registered/dkms.conf" ] || return 1
        cmp -s "$bridge_dir/legionix-wmi-bridge.c" \
            "$registered/legionix-wmi-bridge.c" &&
            cmp -s "$bridge_dir/bios-graphics-transaction.h" \
                "$registered/bios-graphics-transaction.h" &&
            cmp -s "$bridge_dir/gpu-mode-transaction.h" \
                "$registered/gpu-mode-transaction.h" &&
            cmp -s "$bridge_dir/install-lifecycle.sh" \
                "$registered/install-lifecycle.sh" &&
            cmp -s "$bridge_dir/Makefile" "$registered/Makefile" &&
            sed 's/^PACKAGE_VERSION=.*/PACKAGE_VERSION="@PACKAGE_VERSION@"/' \
                "$registered/dkms.conf" |
                cmp -s - "$bridge_dir/dkms.conf"
    }

    bridge_was_loaded=0
    bridge_sysfs_was_present=0
    grep -q '^legionix_wmi_bridge ' /proc/modules && bridge_was_loaded=1
    [ -d /sys/devices/platform/legionix-wmi-bridge ] &&
        bridge_sysfs_was_present=1

    resident_bridge_intact() {
        [ "$bridge_was_loaded" = "0" ] ||
            grep -q '^legionix_wmi_bridge ' /proc/modules || return 1
        [ "$bridge_sysfs_was_present" = "0" ] ||
            [ -d /sys/devices/platform/legionix-wmi-bridge ]
    }

    previous_installed=""
    for installed_version in $(dkms_installed_versions); do
        [ -n "$previous_installed" ] ||
            previous_installed=$installed_version
        if dkms_inputs_match "$installed_version" &&
            dkms_version_ready "$installed_version" &&
            resident_bridge_intact; then
            echo "-> kernel bridge payload unchanged; keeping installed DKMS ${installed_version}"
            activate_installed_bridge
            return 0
        fi
    done

    if [ -n "$previous_installed" ] &&
        ! dkms_version_ready "$previous_installed"; then
        echo >&2 "-> existing DKMS bridge cannot be verified; refusing an unsafe replacement"
        return 1
    fi

    src="/usr/src/${DKMS_MODULE}-${DKMS_VERSION}"
    echo "-> staging DKMS source tree at $src"
    install -d "$src"
    install -m644 "$bridge_dir/legionix-wmi-bridge.c" "$src/"
    install -m644 "$bridge_dir/bios-graphics-transaction.h" "$src/"
    install -m644 "$bridge_dir/gpu-mode-transaction.h" "$src/"
    install -m644 "$bridge_dir/install-lifecycle.sh" "$src/"
    install -m644 "$bridge_dir/Makefile" "$src/"
    # dkms.conf ships with a @PACKAGE_VERSION@ placeholder so a single
    # source file drives every stamped version consistently.
    sed "s/@PACKAGE_VERSION@/${DKMS_VERSION}/" \
        "$bridge_dir/dkms.conf" > "$src/dkms.conf"

    # Keep every previously working registration until the new source has
    # built. If this exact source hash is already registered, resume its
    # build/install instead of deleting it first.
    if ! dkms status 2>/dev/null |
        grep -Fq "${DKMS_MODULE}/${DKMS_VERSION}"; then
        if ! dkms add "${DKMS_MODULE}/${DKMS_VERSION}"; then
            echo >&2 "-> DKMS registration failed; previous bridge remains available"
            return 1
        fi
    fi

    if ! dkms build "${DKMS_MODULE}/${DKMS_VERSION}" -k "$KVER"; then
        echo >&2 "-> DKMS build failed; previous bridge remains installed"
        return 1
    fi

    dkms_install_ok=1
    # Always force the freshly built artifact into the target path. This is
    # required when a legacy registration has the same BUILT_MODULE_NAME but a
    # different DKMS module name; the exact-module status query cannot see it.
    dkms install "${DKMS_MODULE}/${DKMS_VERSION}" -k "$KVER" --force ||
        dkms_install_ok=0

    # Registrations are kept until the new source has built and installed,
    # which is what makes rollback possible. After that point every older
    # registration must go: DKMS has no semantic notion of "the current
    # Legionix source", and all registrations write the same .ko filename.
    # The old installer also created module names containing the version, so
    # cleanup must inspect PACKAGE_NAME rather than matching one literal name.
    prune_stale_dkms_versions() {
        keep_new=$1
        stale_failed=0
        records=$(dkms_bridge_records || true)
        while IFS="$(printf '\t')" read -r stale_module stale_version stale_kernel stale_state; do
            [ -n "$stale_module" ] || continue
            [ "$stale_module/$stale_version" != "$DKMS_MODULE/$keep_new" ] ||
                continue
            if [ "$stale_state" = broken ]; then
                stale_root="${DKMS_TREE%/*}/$stale_module/$stale_version"
                # A broken status has no kernel in dkms output. Preserve the
                # same replacement-before-removal rule by reinstalling the
                # verified source for every old kernel that still has an
                # artifact in this exact registration.
                for stale_kernel_dir in "$stale_root"/*; do
                    [ -d "$stale_kernel_dir" ] || continue
                    stale_kernel=${stale_kernel_dir##*/}
                    stale_module_dir="$stale_kernel_dir/$DKMS_ARCH/module"
                    find "$stale_module_dir" -maxdepth 1 -type f \
                        -name "${DKMS_MODULE}.ko*" -print -quit 2>/dev/null |
                        grep -q . || continue
                    if [ ! -d "/lib/modules/$stale_kernel/build" ]; then
                        echo >&2 "-> cannot clean ${stale_module}/${stale_version}: kernel headers missing for ${stale_kernel}"
                        stale_failed=1
                        continue
                    fi
                    if ! dkms install "${DKMS_MODULE}/${keep_new}" -k "$stale_kernel" --force \
                        >/dev/null 2>&1; then
                        echo >&2 "-> could not stage ${DKMS_MODULE}/${keep_new} for ${stale_kernel}"
                        stale_failed=1
                    fi
                done
                if [ "$stale_failed" = 0 ] &&
                    bridge_dkms_remove_dangling_registration "$stale_module" "$stale_version"; then
                    echo "-> removed broken DKMS bookkeeping ${stale_module}/${stale_version}"
                else
                    echo >&2 "-> could not remove broken DKMS bookkeeping ${stale_module}/${stale_version}"
                    stale_failed=1
                fi
                continue
            fi
            case "$stale_state" in
                installed*|built*) ;;
                *) continue ;;
            esac

            echo "-> pruning stale DKMS registration ${stale_module}/${stale_version} for ${stale_kernel}"
            # Do not remove the old copy from a kernel tree that cannot accept
            # the verified replacement. Leaving a stale registration is safer
            # than leaving that boot entry without a bridge at all; the next
            # installer run can retry once its headers are present.
            if [ ! -d "/lib/modules/$stale_kernel/build" ]; then
                echo >&2 "-> cannot clean ${stale_kernel}: kernel headers are missing"
                stale_failed=1
                continue
            fi
            if ! dkms install "${DKMS_MODULE}/${keep_new}" -k "$stale_kernel" --force \
                >/dev/null 2>&1; then
                echo >&2 "-> could not stage ${DKMS_MODULE}/${keep_new} for ${stale_kernel}"
                stale_failed=1
                continue
            fi
            if ! dkms remove -m "$stale_module" -v "$stale_version" \
                -k "$stale_kernel" >/dev/null 2>&1; then
                if bridge_dkms_remove_dangling_registration "$stale_module" "$stale_version"; then
                    echo "-> removed broken DKMS bookkeeping ${stale_module}/${stale_version}"
                else
                    echo >&2 "-> could not unregister ${stale_module}/${stale_version} for ${stale_kernel}"
                    stale_failed=1
                    continue
                fi
            fi

            # Removing a registration can restore an archived module at the
            # same destination. Reinstall the verified source immediately for
            # every kernel that still has headers, including the running one.
            if ! dkms install "${DKMS_MODULE}/${keep_new}" -k "$stale_kernel" --force \
                >/dev/null 2>&1; then
                echo >&2 "-> could not restore ${DKMS_MODULE}/${keep_new} for ${stale_kernel}"
                stale_failed=1
            fi

            stale_source="/usr/src/${stale_module}-${stale_version}"
            if [ -d "$stale_source" ] && [ ! -L "$stale_source" ] &&
                ! dkms_bridge_records |
                    awk -F '\t' -v m="$stale_module" -v v="$stale_version" \
                        '$1 == m && $2 == v { found=1 } END { exit found }'; then
                rm -rf -- "$stale_source"
            fi
        done <<EOF
$records
EOF
        [ "$stale_failed" = 0 ]
    }

    if [ "$dkms_install_ok" = "1" ] &&
        dkms_version_ready "$DKMS_VERSION" &&
        resident_bridge_intact; then
        echo "-> fan-RPM bridge built + installed as ${DKMS_VERSION}"
        if ! prune_stale_dkms_versions "$DKMS_VERSION"; then
            echo >&2 "-> stale DKMS bridge registrations remain; refusing to claim a clean install"
            warn dkms
            return 1
        fi
        # This is a platform module, so it has no hardware modalias that
        # would make kmod load it again after the next boot.
        install -d /etc/modules-load.d
        install -m644 "$PKG/dist/legionix-wmi-bridge/modules-load.conf" \
            /etc/modules-load.d/legionix-wmi-bridge.conf
        # sysfs removal synchronizes with in-flight readers and the bridge has
        # no background work. A normal (never forced) modprobe reload therefore
        # activates the new module immediately when kernel reference tracking
        # permits it. Reboot is only the fallback for a busy/failed reload.
        activate_installed_bridge
    else
        echo >&2 "-> DKMS install/read-back failed"
        if [ -n "$previous_installed" ]; then
            if dkms_version_ready "$previous_installed" &&
                resident_bridge_intact; then
                echo "-> previous DKMS bridge remained installed"
            else
                echo "-> restoring previous DKMS bridge ${previous_installed}"
                if dkms install "${DKMS_MODULE}/${previous_installed}" \
                    -k "$KVER" --force &&
                    dkms_version_ready "$previous_installed" &&
                    resident_bridge_intact; then
                    echo "-> previous DKMS bridge restored"
                else
                    echo >&2 "-> DKMS rollback failed; inspect dkms status before reboot"
                fi
            fi
        fi
        return 1
    fi
}

if [ -n "$LOCAL_PACKAGE" ]; then
    step 1 step_download
    echo "-> using local build $BUILD_VERSION from $LOCAL_PACKAGE"
    step 2 step_extract
    echo "-> local package already prepared"
    PKG=$LOCAL_PACKAGE
else
    step 1 step_download
    echo "-> downloading $ASSET"
    curl -fsSL -H 'Cache-Control: no-cache' -H 'Pragma: no-cache' \
        "$BASE/$ASSET_B64?t=$(date +%s)" | base64 -d > "$TMP/$ASSET"

    step 2 step_extract
    echo "-> extracting"
    tar --zstd -xf "$TMP/$ASSET" -C "$TMP"
    PKG="$TMP/legionix-latest-x86_64"
    [ -d "$PKG" ] || { echo >&2 "unexpected archive layout"; exit 1; }
fi

step 3 step_binaries
echo "-> installing binaries into /usr/local/bin"
install -m755 "$PKG/bin/legionix"      /usr/local/bin/
install -m755 "$PKG/bin/legionixd"     /usr/local/bin/
install -m755 "$PKG/bin/legionix-gui"  /usr/local/bin/
install -m755 "$PKG/bin/legionix-tray" /usr/local/bin/

if [ "$MODE" = "install" ]; then
    step 4 step_dist
    echo "-> installing dist files"
    install -m644 "$PKG/dist/dev.legionix.conf"      /usr/share/dbus-1/system.d/
    install -m644 "$PKG/dist/dev.legionix.policy"    /usr/share/polkit-1/actions/
    install -m644 "$PKG/dist/legionixd.service"      /etc/systemd/system/
    install -m644 "$PKG/dist/legionix-gui.desktop"   /usr/share/applications/
    install -m644 "$PKG/dist/legionixd.desktop"      /usr/share/applications/
    install -m644 "$PKG/dist/legionix-tray.desktop"  /etc/xdg/autostart/
    install -d /usr/share/icons/hicolor/scalable/apps
    install -m644 "$PKG/dist/legionix-mark.svg"      /usr/share/icons/hicolor/scalable/apps/legionix.svg
    install -m755 "$PKG/dist/install.sh" /usr/local/bin/legionix-installer

    step 5 step_daemon
    echo "-> daemon-reload + enable+start legionixd"
    systemctl daemon-reload
    systemctl enable --now legionixd
    install_dkms_module
else
    step 4 step_dist
    if ! cmp -s "$PKG/dist/dev.legionix.conf" /usr/share/dbus-1/system.d/dev.legionix.conf 2>/dev/null; then
        install -m644 "$PKG/dist/dev.legionix.conf" /usr/share/dbus-1/system.d/
    fi
    if ! cmp -s "$PKG/dist/dev.legionix.policy" /usr/share/polkit-1/actions/dev.legionix.policy 2>/dev/null; then
        install -m644 "$PKG/dist/dev.legionix.policy"    /usr/share/polkit-1/actions/
    fi
    if ! cmp -s "$PKG/dist/legionixd.service" /etc/systemd/system/legionixd.service 2>/dev/null; then
        install -m644 "$PKG/dist/legionixd.service" /etc/systemd/system/
    fi
    if ! cmp -s "$PKG/dist/legionix-gui.desktop" /usr/share/applications/legionix-gui.desktop 2>/dev/null; then
        install -m644 "$PKG/dist/legionix-gui.desktop" /usr/share/applications/
    fi
    if ! cmp -s "$PKG/dist/legionix-mark.svg" /usr/share/icons/hicolor/scalable/apps/legionix.svg 2>/dev/null; then
        install -d /usr/share/icons/hicolor/scalable/apps
        install -m644 "$PKG/dist/legionix-mark.svg"      /usr/share/icons/hicolor/scalable/apps/legionix.svg
    fi
    if ! cmp -s "$PKG/dist/legionix-tray.desktop" /etc/xdg/autostart/legionix-tray.desktop 2>/dev/null; then
        install -m644 "$PKG/dist/legionix-tray.desktop"  /etc/xdg/autostart/
    fi
    # Local packages must update the CLI installer too; otherwise the first
    # build containing a new local-package contract can never bootstrap it.
    # Official invocations still self-refresh from the rolling source first.
    install -m755 "$PKG/dist/install.sh" /usr/local/bin/legionix-installer
    step 5 step_daemon
    echo "-> daemon-reload + restarting legionixd"
    systemctl daemon-reload
    systemctl restart legionixd
    install_dkms_module
fi

# The tray is an SNI/StatusNotifierItem icon; KDE and most other DEs host
# those natively, but GNOME only shows them through the AppIndicator
# extension. Best-effort: when GNOME is running and no known SNI extension
# is present (system-wide, per-user, or Ubuntu's preinstalled fork), pull
# the distro package so the tray isn't silently invisible after install.
ensure_gnome_tray_host() {
    pgrep -x gnome-shell >/dev/null 2>&1 || return 0
    uuid="appindicatorsupport@rgcjonas.gmail.com"
    uid="${PKEXEC_UID:-${SUDO_UID:-}}"
    user_home=""
    [ -n "$uid" ] && user_home=$(getent passwd "$uid" | cut -d: -f6)
    for d in \
        "/usr/share/gnome-shell/extensions/$uuid" \
        "/usr/share/gnome-shell/extensions/ubuntu-appindicator@ubuntu.com" \
        "$user_home/.local/share/gnome-shell/extensions/$uuid"; do
        [ -d "$d" ] && return 0
    done
    echo "-> GNOME without the AppIndicator extension: the tray icon would be invisible"
    if command -v apt-get >/dev/null 2>&1; then
        apt-get install -y gnome-shell-extension-appindicator || true
    elif command -v dnf >/dev/null 2>&1; then
        dnf install -y gnome-shell-extension-appindicator || true
    elif command -v pacman >/dev/null 2>&1; then
        pacman -S --noconfirm gnome-shell-extension-appindicator || true
    else
        echo "   no known package manager; install it from https://extensions.gnome.org/extension/615/"
        return 0
    fi
    echo "   installed. After your next login enable it with:"
    echo "     gnome-extensions enable $uuid"
}
ensure_gnome_tray_host

# Versions before the GPU guard cleanup installed this user-environment
# generator. It is Legionix-owned and no longer part of the package; remove
# exactly that orphan so it cannot keep steering a compositor after update.
rm -f -- /usr/local/lib/systemd/user-environment-generators/99-legionix-gpu-guard

step 7 step_caches
# GNOME (and some other DEs) cache the hicolor icon set and the .desktop
# database; skip these on systems that don't provide the tools.
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t /usr/share/icons/hicolor 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi

# Restart / start legionix-gui after install. A plain fresh GUI would preserve
# any existing tray D-Bus owner, even when that owner still executes the
# replaced `(deleted)` binary. Relaunch through the GUI's restart handoff so
# it acquires the GUI singleton, stops the exact session tray owner, and then
# spawns the newly installed tray companion.
# `SKIP_GUI_RESTART=1` skips this entirely (GUI update button sets it
# because it drives its own Slint restart dialog).
restart_processes() {
    [ "${SKIP_GUI_RESTART:-}" != "1" ] || return 0
    uid="${PKEXEC_UID:-${SUDO_UID:-}}"
    [ -n "$uid" ] || return 0
    uname=$(getent passwd "$uid" | cut -d: -f1)
    gui_pid=$(pgrep -u "$uid" -x legionix-gui | head -n1 || true)
    tray_pid=$(pgrep -u "$uid" -x legionix-tray | head -n1 || true)

    have_tty=0
    if : > /dev/tty 2>/dev/null; then
        have_tty=1
    fi
    if [ "$have_tty" != "1" ]; then
        return 0
    fi

    # Emit the active desktop session's launch environment as NUL-delimited
    # argv entries. pkexec strips Wayland/X11 and session-bus variables, while
    # `su -` creates a fresh login environment that is not attached to the
    # already-running desktop. Prefer the user manager and then override it
    # with an actual compositor/shell process when one is available.
    session_environment() {
        runtime_dir="/run/user/$uid"
        printf 'XDG_RUNTIME_DIR=%s\0' "$runtime_dir"
        printf 'DBUS_SESSION_BUS_ADDRESS=unix:path=%s/bus\0' "$runtime_dir"

        env \
            XDG_RUNTIME_DIR="$runtime_dir" \
            DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime_dir/bus" \
            runuser -u "$uname" -- systemctl --user show-environment \
            2>/dev/null |
            while IFS= read -r entry; do
                case "$entry" in
                    DISPLAY=*|WAYLAND_DISPLAY=*|DBUS_SESSION_BUS_ADDRESS=*|\
                    XDG_RUNTIME_DIR=*|XAUTHORITY=*|XDG_CURRENT_DESKTOP=*|\
                    XDG_SESSION_DESKTOP=*|XDG_SESSION_TYPE=*)
                        printf '%s\0' "$entry"
                        ;;
                esac
            done

        session_pid=""
        for process in \
            plasmashell gnome-shell cinnamon mate-session xfce4-session \
            lxqt-session kwin_wayland kwin_x11 sway Hyprland wayfire labwc river; do
            session_pid=$(pgrep -u "$uid" -x "$process" | head -n1 || true)
            [ -z "$session_pid" ] || break
        done
        [ -n "$session_pid" ] || return 0
        tr '\0' '\n' < "/proc/$session_pid/environ" 2>/dev/null |
            while IFS= read -r entry; do
                case "$entry" in
                    DISPLAY=*|WAYLAND_DISPLAY=*|DBUS_SESSION_BUS_ADDRESS=*|\
                    XDG_RUNTIME_DIR=*|XAUTHORITY=*|XDG_CURRENT_DESKTOP=*|\
                    XDG_SESSION_DESKTOP=*|XDG_SESSION_TYPE=*)
                        printf '%s\0' "$entry"
                        ;;
                esac
            done
    }

    launch_gui() {
        restart_pid=${1:-}
        session_environment |
            xargs -0 sh -c '
                user=$1
                restart_pid=$2
                shift 2
                # `runuser` is only the privilege drop here. Starting the GUI
                # directly through it creates a new background logind session
                # (State=closing), so polkit no longer sees the GUI as part of
                # the active desktop session on the next update. Submit the
                # GUI to the target user manager instead; its transient unit
                # stays in the existing user session environment.
                unit="legionix-gui-restart-${restart_pid:-start}-$$"
                if [ -n "$restart_pid" ]; then
                    exec runuser -u "$user" -- env "$@" \
                        systemd-run --user --quiet --collect \
                        "--unit=$unit" --property=Type=exec -- \
                        /usr/local/bin/legionix-gui \
                        --restart-after-pid "$restart_pid"
                fi
                exec runuser -u "$user" -- env "$@" \
                    systemd-run --user --quiet --collect \
                    "--unit=$unit" --property=Type=exec -- \
                    /usr/local/bin/legionix-gui
            ' sh "$uname" "$restart_pid" >/dev/null 2>&1
    }

    wait_for_gui() {
        previous_pid=${1:-}
        attempt=0
        while [ "$attempt" -lt 30 ]; do
            current_pid=$(pgrep -u "$uid" -x legionix-gui | head -n1 || true)
            if [ -n "$current_pid" ] && [ "$current_pid" != "$previous_pid" ]; then
                sleep 0.5
                if kill -0 "$current_pid" 2>/dev/null; then
                    return 0
                fi
            fi
            attempt=$((attempt + 1))
            sleep 0.1
        done
        return 1
    }

    wait_for_tray() {
        previous_pid=${1:-}
        attempt=0
        while [ "$attempt" -lt 50 ]; do
            current_pid=$(pgrep -u "$uid" -x legionix-tray | head -n1 || true)
            if [ -n "$current_pid" ] && [ "$current_pid" != "$previous_pid" ]; then
                sleep 0.5
                if kill -0 "$current_pid" 2>/dev/null; then
                    return 0
                fi
            fi
            attempt=$((attempt + 1))
            sleep 0.1
        done
        return 1
    }

    stop_existing_tray() {
        [ -n "$tray_pid" ] || return 0
        kill "$tray_pid" 2>/dev/null || true
        attempt=0
        while [ "$attempt" -lt 20 ]; do
            kill -0 "$tray_pid" 2>/dev/null || return 0
            attempt=$((attempt + 1))
            sleep 0.1
        done
        kill -KILL "$tray_pid" 2>/dev/null || true
    }

    if [ -z "$gui_pid" ]; then
        printf "%s" "-> legionix-gui is not running. Start it? [Y/n] " > /dev/tty
        read -r answer < /dev/tty || answer=y
        case "$answer" in
            n|N|no|No) echo "-> not starting legionix-gui"; return 0 ;;
        esac
        echo "-> starting legionix-gui as $uname"
        stop_existing_tray
        if ! launch_gui "" || ! wait_for_gui "" || ! wait_for_tray "$tray_pid"; then
            warn "legionix GUI/tray were installed but did not attach to the active graphical session"
        fi
        return 0
    fi

    printf "%s" "-> legionix-gui is running (pid $gui_pid). Restart? [Y/n] " > /dev/tty
    read -r answer < /dev/tty || answer=y
    case "$answer" in
        n|N|no|No) echo "-> leaving legionix-gui running on the old binary"; return 0 ;;
    esac

    echo "-> restarting legionix-gui (pid $gui_pid) as $uname"
    kill "$gui_pid" 2>/dev/null || true
    sleep 1
    if ! launch_gui "$gui_pid" \
        || ! wait_for_gui "$gui_pid" \
        || ! wait_for_tray "$tray_pid"; then
        warn "legionix GUI/tray were updated but did not restart in the active graphical session"
    fi
}
restart_processes

step 8 step_done
echo "-> done"
