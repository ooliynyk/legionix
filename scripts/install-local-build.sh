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

# A local build is often prepared while another Codex session is editing the
# same worktree.  Cargo correctly rebuilds files that changed before its
# dependency scan, but a later edit can otherwise leave us packaging an older
# target/release binary beside newer dist/DKMS sources.  Hash every tracked or
# relevant untracked build input before and after the build; a mixed snapshot
# is never safe to install under one version identity.
workspace_input_digest() {
    # A tracked-but-deleted path still appears in the index, so skip anything
    # that no longer exists on disk instead of failing the digest.
    git ls-files --cached --others --exclude-standard -z -- \
        Cargo.toml Cargo.lock crates dist |
        sort -z |
        while IFS= read -r -d '' path; do
            [[ -f "$path" ]] && printf '%s\0' "$path"
        done |
        xargs -0 sha256sum |
        sha256sum |
        cut -d' ' -f1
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
source_digest_before=$(workspace_input_digest)
LEGIONIX_BUILD_VERSION="$build_version" cargo build --release --workspace
source_digest_after=$(workspace_input_digest)
[[ "$source_digest_before" = "$source_digest_after" ]] || {
    echo "source/dist inputs changed while the local build was running; refusing to package stale artifacts" >&2
    echo "rerun the command after the active edits finish" >&2
    exit 1
}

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
