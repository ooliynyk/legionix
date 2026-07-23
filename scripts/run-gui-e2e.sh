#!/usr/bin/env bash
# Start the real GUI with Slint's loopback-only inspection MCP endpoint.
# This is a development helper: never use it for packaged/release builds.
set -euo pipefail

port="${LEGIONIX_E2E_PORT:-17880}"

if ! [[ "$port" =~ ^[0-9]+$ ]] || (( port < 1024 || port > 65535 )); then
    echo "LEGIONIX_E2E_PORT must be an unprivileged TCP port (1024-65535), got: $port" >&2
    exit 2
fi

if pgrep -x legionix-gui >/dev/null; then
    cat >&2 <<'EOF'
legionix-gui is already running. Close the installed GUI before starting a live E2E session.
Running two GUI instances would race over the same daemon and firmware state.
EOF
    exit 1
fi

if ss -ltn "sport = :$port" | grep -q LISTEN; then
    echo "TCP port $port is already in use; choose another LEGIONIX_E2E_PORT." >&2
    exit 1
fi

export SLINT_EMIT_DEBUG_INFO=1
export SLINT_MCP_PORT="$port"
export RUST_LOG="${RUST_LOG:-debug,slint=info,zbus=warn,tracing=warn}"

echo "Legionix live E2E MCP: http://127.0.0.1:$port/mcp"
echo "This development process controls real hardware. Stop it with Ctrl-C when the scenario is complete."
exec cargo run -p legionix-gui --features slint/mcp
