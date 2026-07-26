#!/usr/bin/env bash
# Build current source with a non-release identity and update through the
# installed Legionix updater/polkit lifecycle.
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: ./scripts/install-local-build.sh <label> [--skip-gui-restart]

Example result: 0.3.59-local.fan-e2e.gee0c2e0[.dirty]
The prerelease marker prevents collision with official release versions.
--skip-gui-restart is only for the GUI-owned restart dialog or an explicit
user request; do not use it for installed-build E2E.
EOF
}

if (( $# < 1 || $# > 2 )); then
    usage >&2
    exit 2
fi
label=$1
skip_restart=${2:-}
[[ "$label" =~ ^[0-9A-Za-z][0-9A-Za-z-]{0,39}$ ]] || {
    echo "label must match [0-9A-Za-z][0-9A-Za-z-]{0,39}" >&2
    exit 2
}
[[ -z "$skip_restart" || "$skip_restart" == "--skip-gui-restart" ]] || {
    usage >&2
    exit 2
}

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"
[[ -x /usr/local/bin/legionix-installer ]] || {
    echo "/usr/local/bin/legionix-installer is not installed" >&2
    exit 1
}

base_version=$(
    sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml |
        head -n1
)
sha=$(git rev-parse --short=8 HEAD)
dirty=""
[[ -z $(git status --porcelain) ]] || dirty=".dirty"
build_version="${base_version}-local.${label}.g${sha}${dirty}"

echo "Building Legionix ${build_version}"
LEGIONIX_BUILD_VERSION="$build_version" cargo build --release --workspace

staging=$(mktemp -d)
trap 'rm -rf -- "$staging"' EXIT
package="$staging/legionix-local-build"
install -d "$package/bin" "$package/dist"
install -m755 \
    target/release/legionix \
    target/release/legionixd \
    target/release/legionix-gui \
    target/release/legionix-tray \
    "$package/bin/"
cp -a dist/. "$package/dist/"
sed -i "s/@LEGIONIX_VERSION@/${build_version}/g" "$package/dist/install.sh"
chmod +x "$package/dist/install.sh"

args=(/usr/local/bin/legionix-installer --local-package "$package" "$build_version")
[[ -z "$skip_restart" ]] || args+=("$skip_restart")
pkexec "${args[@]}"
