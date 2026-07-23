#!/usr/bin/env bash
# Read-only preflight for a Legionix live E2E run. It deliberately does not
# start another GUI, touch firmware, or restart a user service.
set -euo pipefail

port="${LEGIONIX_E2E_PORT:-17880}"
failed=0

ok() { printf 'ok    %s\n' "$*"; }
fail() { printf 'fail  %s\n' "$*" >&2; failed=1; }

for command in cargo busctl ss; do
    command -v "$command" >/dev/null && ok "found $command" || fail "missing $command"
done

if systemctl is-active --quiet legionixd; then
    ok "legionixd is active"
else
    fail "legionixd is not active"
fi

if busctl --system introspect dev.legionix /dev/legionix dev.legionix.Manager1 >/dev/null 2>&1; then
    ok "daemon D-Bus interface is reachable"
else
    fail "daemon D-Bus interface is not reachable"
fi

if pgrep -x legionix-gui >/dev/null; then
    fail "installed legionix-gui is running; close it before starting the MCP development GUI"
else
    ok "no installed GUI instance is running"
fi

if ss -ltn "sport = :$port" | grep -q LISTEN; then
    fail "port $port is already in use"
else
    ok "MCP port $port is free"
fi

if command -v virsh >/dev/null && virsh -c qemu:///system uri >/dev/null 2>&1; then
    ok "libvirt system connection is available (VM-only scenarios can run after a test guest is provisioned)"
else
    fail "libvirt system connection is unavailable (host hardware scenarios still work)"
fi

if [[ -r /sys/module/kvm_amd/parameters/nested || -r /sys/module/kvm_intel/parameters/nested ]]; then
    ok "KVM module is loaded"
else
    fail "KVM module is not loaded"
fi

printf '\n'
if (( failed )); then
    printf 'Preflight failed. Resolve the failed checks before running ./scripts/run-gui-e2e.sh.\n' >&2
    exit 1
fi
printf 'Ready: ./scripts/run-gui-e2e.sh\n'
