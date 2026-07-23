#!/usr/bin/env bash
# Start the real GUI with Slint's loopback-only inspection MCP endpoint.
# This is a development helper: never use it for packaged/release builds.
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

port="${LEGIONIX_E2E_PORT:-17880}"
tray_bin="$repo_root/target/debug/legionix-tray"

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

# `cargo run -p legionix-gui` does not rebuild the separate tray binary. A
# stale target/debug tray can otherwise retain the session D-Bus singleton and
# make the fresh E2E GUI silently use an old tray. Only stop that exact dev
# companion; an installed /usr/local/bin tray belongs to the user's session.
for pid in $(pgrep -x legionix-tray || true); do
    if [ "$(readlink -f "/proc/$pid/exe" 2>/dev/null || true)" = "$tray_bin" ]; then
        echo "Stopping stale dev tray (pid $pid)"
        kill -TERM "$pid"
        for _ in $(seq 1 20); do
            kill -0 "$pid" 2>/dev/null || break
            sleep 0.1
        done
    fi
done

# The tray singleton is intentionally session-wide. Do not let the dev GUI
# silently attach to a production or another-worktree tray: that would make
# E2E assertions observe a different binary than the one just built above.
# We never terminate a non-companion tray automatically; its owner must decide
# when it is safe to stop it before starting an isolated E2E session.
if pgrep -x legionix-tray >/dev/null; then
    cat >&2 <<'EOF'
legionix-tray is already running outside this E2E companion runtime.
Stop it manually before running live E2E; the launcher will not terminate an
installed or another-worktree tray because it belongs to the active session.
EOF
    exit 1
fi

echo "Building E2E tray companion"
cargo build -p legionix-tray

export SLINT_EMIT_DEBUG_INFO=1
export SLINT_MCP_PORT="$port"
export LEGIONIX_TRAY_BIN="$tray_bin"
export RUST_LOG="${RUST_LOG:-debug,slint=info,zbus=warn,tracing=warn}"

echo "Legionix live E2E MCP: http://127.0.0.1:$port/mcp"
echo "This development process controls real hardware. Stop it with Ctrl-C when the scenario is complete."
exec cargo run -p legionix-gui --features slint/mcp
