#!/bin/sh
# Shared, testable lifecycle helpers for the DKMS bridge installer.
#
# Callers provide the installed module name (`legionix-wmi-bridge`), kernel
# release and sysfs module name (`legionix_wmi_bridge`). `modprobe -r` is
# deliberately never forced: kernel reference tracking and synchronous sysfs
# teardown decide whether the module is safe to remove.

bridge_sys_module_root() {
    printf '%s\n' "${LEGIONIX_SYS_MODULE_ROOT:-/sys/module}"
}

bridge_loaded() {
    sys_name=$1
    [ -d "$(bridge_sys_module_root)/$sys_name" ]
}

bridge_live_field() {
    sys_name=$1
    field=$2
    path="$(bridge_sys_module_root)/$sys_name/$field"
    [ -r "$path" ] || return 1
    value=$(sed -n '1{s/[[:space:]]*$//;p;}' "$path")
    [ -n "$value" ] || return 1
    printf '%s\n' "$value"
}

bridge_disk_field() {
    module=$1
    kernel=$2
    field=$3
    value=$(modinfo -k "$kernel" -F "$field" "$module" 2>/dev/null |
        sed -n '/[^[:space:]]/{s/[[:space:]]*$//;p;q;}')
    [ -n "$value" ] || return 1
    printf '%s\n' "$value"
}

# True only with positive identity evidence. New bridge builds expose an exact
# source-hashed MODULE_VERSION; srcversion keeps this compatible with older
# modules during the transition.
bridge_loaded_matches_disk() {
    module=$1
    kernel=$2
    sys_name=$3
    bridge_loaded "$sys_name" || return 1

    live=$(bridge_live_field "$sys_name" version 2>/dev/null || true)
    disk=$(bridge_disk_field "$module" "$kernel" version 2>/dev/null || true)
    if [ -n "$live" ] && [ -n "$disk" ]; then
        [ "$live" = "$disk" ]
        return
    fi

    live=$(bridge_live_field "$sys_name" srcversion 2>/dev/null || true)
    disk=$(bridge_disk_field "$module" "$kernel" srcversion 2>/dev/null || true)
    [ -n "$live" ] && [ -n "$disk" ] && [ "$live" = "$disk" ]
}

bridge_identity_summary() {
    module=$1
    kernel=$2
    sys_name=$3
    live_version=$(bridge_live_field "$sys_name" version 2>/dev/null || true)
    disk_version=$(bridge_disk_field "$module" "$kernel" version 2>/dev/null || true)
    live_srcversion=$(bridge_live_field "$sys_name" srcversion 2>/dev/null || true)
    disk_srcversion=$(bridge_disk_field "$module" "$kernel" srcversion 2>/dev/null || true)
    printf 'live_version=%s disk_version=%s live_srcversion=%s disk_srcversion=%s\n' \
        "${live_version:-<none>}" "${disk_version:-<none>}" \
        "${live_srcversion:-<none>}" "${disk_srcversion:-<none>}"
}

# Reload the exact module currently resolved by modinfo/modprobe and verify that
# it is resident afterward. When identities are exported they must match.
#
# BRIDGE_RELOAD_STATE:
#   reloaded       — unload/load and read-back succeeded
#   unload_failed  — old module remains resident; reboot can activate disk copy
#   load_failed    — old module was removed but disk copy did not load
#   verify_failed  — a module loaded, but its exported identity is not disk's
bridge_reload_from_disk() {
    module=$1
    kernel=$2
    sys_name=$3
    BRIDGE_RELOAD_STATE=""

    if bridge_loaded "$sys_name"; then
        if ! modprobe -r "$module"; then
            BRIDGE_RELOAD_STATE=unload_failed
            return 1
        fi
    fi

    if ! modprobe "$module"; then
        BRIDGE_RELOAD_STATE=load_failed
        return 1
    fi
    if ! bridge_loaded "$sys_name"; then
        BRIDGE_RELOAD_STATE=load_failed
        return 1
    fi

    live_version=$(bridge_live_field "$sys_name" version 2>/dev/null || true)
    disk_version=$(bridge_disk_field "$module" "$kernel" version 2>/dev/null || true)
    live_srcversion=$(bridge_live_field "$sys_name" srcversion 2>/dev/null || true)
    disk_srcversion=$(bridge_disk_field "$module" "$kernel" srcversion 2>/dev/null || true)
    if { [ -n "$live_version" ] && [ -n "$disk_version" ] &&
         [ "$live_version" != "$disk_version" ]; } ||
       { [ -n "$live_srcversion" ] && [ -n "$disk_srcversion" ] &&
         [ "$live_srcversion" != "$disk_srcversion" ]; }; then
        BRIDGE_RELOAD_STATE=verify_failed
        return 1
    fi

    BRIDGE_RELOAD_STATE=reloaded
    return 0
}
