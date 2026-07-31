#!/bin/sh
set -eu

test_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
bridge_dir=$(CDPATH= cd -- "$test_dir/.." && pwd)
fixture_bin="$test_dir/fake-bin"
scratch=$(mktemp -d /tmp/legionix-bridge-lifecycle.XXXXXX)
trap 'rm -rf -- "$scratch"' EXIT

export LEGIONIX_SYS_MODULE_ROOT="$scratch/sys/module"
export LEGIONIX_DKMS_SOURCE_ROOT="$scratch/usr/src"
export LEGIONIX_DKMS_COMMAND=dkms
mkdir -p "$LEGIONIX_SYS_MODULE_ROOT"
mkdir -p "$LEGIONIX_DKMS_SOURCE_ROOT/legionix-wmi-bridge-current"
mkdir -p "$LEGIONIX_DKMS_SOURCE_ROOT/legionix-wmi-bridge-legacy-old"
export LEGIONIX_DKMS_TREE_ROOT="$scratch/var/lib/dkms"
mkdir -p "$LEGIONIX_DKMS_TREE_ROOT"
export PATH="$fixture_bin:$PATH"

# shellcheck source=../install-lifecycle.sh
. "$bridge_dir/install-lifecycle.sh"

module=legionix-wmi-bridge
kernel=7.2-test
sys_name=legionix_wmi_bridge

printf '%s\n' 'PACKAGE_NAME="legionix-wmi-bridge"' \
    > "$LEGIONIX_DKMS_SOURCE_ROOT/legionix-wmi-bridge-current/dkms.conf"
printf '%s\n' 'PACKAGE_NAME="legionix-wmi-bridge"' \
    > "$LEGIONIX_DKMS_SOURCE_ROOT/legionix-wmi-bridge-legacy-old/dkms.conf"

export FAKE_DKMS_STATUS='legionix-wmi-bridge/current, 7.2-test, x86_64: installed
legionix-wmi-bridge-legacy/old, 7.2-test, x86_64: installed (Original modules exist)
legionix-wmi-bridge-legacy-broken/old: broken
unrelated-module/1, 7.2-test, x86_64: installed'
dkms_records=$(bridge_dkms_status_records "$module")
expected_current=$(printf 'legionix-wmi-bridge\tcurrent\t7.2-test\tinstalled')
expected_legacy=$(printf 'legionix-wmi-bridge-legacy\told\t7.2-test\tinstalled (Original modules exist)')
expected_broken=$(printf 'legionix-wmi-bridge-legacy-broken\told\t\tbroken')
printf '%s\n' "$dkms_records" | grep -Fq "$expected_current"
printf '%s\n' "$dkms_records" | grep -Fq "$expected_legacy"
printf '%s\n' "$dkms_records" | grep -Fq "$expected_broken"
if printf '%s\n' "$dkms_records" | grep -Fq 'unrelated-module'; then
    echo >&2 "unrelated DKMS registration was attributed to Legionix"
    exit 1
fi

broken_root="$LEGIONIX_DKMS_TREE_ROOT/legionix-wmi-bridge-legacy-broken/old"
mkdir -p "$broken_root/7.2-test/x86_64/module"
ln -s /does/not/exist "$broken_root/source"
if ! bridge_dkms_registration_is_dangling \
    legionix-wmi-bridge-legacy-broken old; then
    echo >&2 "dangling DKMS registration was not detected"
    exit 1
fi
bridge_dkms_remove_dangling_registration \
    legionix-wmi-bridge-legacy-broken old
if [ -e "$broken_root" ]; then
    echo >&2 "dangling DKMS registration was not removed"
    exit 1
fi

valid_root="$LEGIONIX_DKMS_TREE_ROOT/legionix-wmi-bridge-valid/old"
mkdir -p "$valid_root/source"
if bridge_dkms_remove_dangling_registration legionix-wmi-bridge-valid old; then
    echo >&2 "valid DKMS registration was removed as dangling"
    exit 1
fi

write_live_identity() {
    mkdir -p "$LEGIONIX_SYS_MODULE_ROOT/$sys_name"
    printf '%s\n' "$1" > "$LEGIONIX_SYS_MODULE_ROOT/$sys_name/version"
    printf '%s\n' "$2" > "$LEGIONIX_SYS_MODULE_ROOT/$sys_name/srcversion"
}

clear_live_identity() {
    rm -f \
        "$LEGIONIX_SYS_MODULE_ROOT/$sys_name/version" \
        "$LEGIONIX_SYS_MODULE_ROOT/$sys_name/srcversion"
    rmdir "$LEGIONIX_SYS_MODULE_ROOT/$sys_name" 2>/dev/null || true
}

export FAKE_DISK_VERSION=0.3.66+sourcehash
export FAKE_DISK_SRCVERSION=DISKSOURCE
unset FAKE_LOAD_VERSION FAKE_LOAD_SRCVERSION FAKE_LOAD_FAIL FAKE_UNLOAD_FAIL

write_live_identity "$FAKE_DISK_VERSION" "$FAKE_DISK_SRCVERSION"
bridge_loaded_matches_disk "$module" "$kernel" "$sys_name"

printf '%s\n' old-version > "$LEGIONIX_SYS_MODULE_ROOT/$sys_name/version"
if bridge_loaded_matches_disk "$module" "$kernel" "$sys_name"; then
    echo >&2 "mismatched loaded version was accepted"
    exit 1
fi

bridge_reload_from_disk "$module" "$kernel" "$sys_name"
[ "$BRIDGE_RELOAD_STATE" = reloaded ]
bridge_loaded_matches_disk "$module" "$kernel" "$sys_name"

export FAKE_UNLOAD_FAIL=1
if bridge_reload_from_disk "$module" "$kernel" "$sys_name"; then
    echo >&2 "busy module unexpectedly reloaded"
    exit 1
fi
[ "$BRIDGE_RELOAD_STATE" = unload_failed ]
bridge_loaded "$sys_name"
unset FAKE_UNLOAD_FAIL

export FAKE_LOAD_FAIL=1
if bridge_reload_from_disk "$module" "$kernel" "$sys_name"; then
    echo >&2 "failed module load unexpectedly succeeded"
    exit 1
fi
[ "$BRIDGE_RELOAD_STATE" = load_failed ]
if bridge_loaded "$sys_name"; then
    echo >&2 "module remained loaded after the fake load failure"
    exit 1
fi
unset FAKE_LOAD_FAIL

export FAKE_LOAD_VERSION=wrong-version
if bridge_reload_from_disk "$module" "$kernel" "$sys_name"; then
    echo >&2 "mismatched reload provenance unexpectedly verified"
    exit 1
fi
[ "$BRIDGE_RELOAD_STATE" = verify_failed ]
clear_live_identity

echo "bridge install lifecycle tests: PASS"
