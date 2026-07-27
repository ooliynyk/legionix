#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
preview_root="$repo_root/crates/legionix-ui-preview"

wasm_pack=$(command -v wasm-pack 2>/dev/null || true)
if [[ -z "$wasm_pack" ]]; then
    user_dir=$(getent passwd "$(id -u)" | cut -d: -f6)
    wasm_pack="$user_dir/.cargo/bin/wasm-pack"
fi
[[ -x "$wasm_pack" ]] || {
    echo "wasm-pack is required; install it with: cargo install wasm-pack --locked" >&2
    exit 1
}

cd "$preview_root"
"$wasm_pack" build --dev --target web --out-dir web/pkg
echo "Legionix UI visual lab: http://127.0.0.1:4173"
exec python3 -m http.server 4173 --bind 127.0.0.1 --directory web
