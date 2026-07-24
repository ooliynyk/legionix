#!/usr/bin/env bash
# Start the real GUI with Slint's loopback-only inspection MCP endpoint.
# This is a development helper: never use it for packaged/release builds.
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

port="${LEGIONIX_E2E_PORT:-17880}"
tray_bin="$repo_root/target/debug/legionix-tray"
gui_bin="$repo_root/target/debug/legionix-gui"

if ! [[ "$port" =~ ^[0-9]+$ ]] || (( port < 1024 || port > 65535 )); then
    echo "LEGIONIX_E2E_PORT must be an unprivileged TCP port (1024-65535), got: $port" >&2
    exit 2
fi

stop_legionix_process() {
    pid="$1"
    label="$2"
    echo "Stopping $label (pid $pid)"
    kill -TERM "$pid"
    for _ in $(seq 1 30); do
        kill -0 "$pid" 2>/dev/null || return 0
        sleep 0.1
    done
    echo "$label (pid $pid) did not stop after SIGTERM" >&2
    return 1
}

for pid in $(pgrep -x legionix-gui || true); do
    exe=$(readlink -f "/proc/$pid/exe" 2>/dev/null || true)
    case "$exe" in
        /usr/local/bin/legionix-gui|"$gui_bin")
            stop_legionix_process "$pid" "Legionix GUI"
            ;;
        *)
            echo "Refusing to stop unknown Legionix GUI executable: $exe (pid $pid)" >&2
            exit 1
            ;;
    esac
done

if ss -ltn "sport = :$port" | grep -q LISTEN; then
    echo "TCP port $port is already in use; choose another LEGIONIX_E2E_PORT." >&2
    exit 1
fi

# `cargo run -p legionix-gui` does not rebuild the separate tray binary. Stop
# the exact installed tray or this repository's stale companion so the fresh
# E2E GUI cannot silently attach to an old session singleton.
for pid in $(pgrep -x legionix-tray || true); do
    exe=$(readlink -f "/proc/$pid/exe" 2>/dev/null || true)
    case "$exe" in
        /usr/local/bin/legionix-tray|"$tray_bin")
            stop_legionix_process "$pid" "Legionix tray"
            ;;
        *)
            echo "Refusing to stop unknown Legionix tray executable: $exe (pid $pid)" >&2
            exit 1
            ;;
    esac
done

# The tray singleton is intentionally session-wide. Do not let the dev GUI
# silently attach to an unknown or another-worktree tray: that would make E2E
# assertions observe a different binary than the one just built above.
if pgrep -x legionix-tray >/dev/null; then
    cat >&2 <<'EOF'
legionix-tray is already running outside this E2E companion runtime.
The launcher stopped known installed/current-worktree processes but refuses
unknown or another-worktree executables.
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
