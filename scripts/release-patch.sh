#!/usr/bin/env bash
# Create and push one Legionix patch release checkpoint.
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: ./scripts/release-patch.sh [--dry-run] [--no-push]

  --dry-run  Verify release preconditions and print the next patch version.
  --no-push  Create the release commit but leave it local.
EOF
}

dry_run=0
push_release=1
for arg in "$@"; do
    case "$arg" in
        --dry-run) dry_run=1 ;;
        --no-push) push_release=0 ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            usage >&2
            exit 2
            ;;
    esac
done

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

for command in cargo git sed; do
    if ! command -v "$command" >/dev/null; then
        echo "missing required command: $command" >&2
        exit 1
    fi
done

if [[ $(git branch --show-current) != "main" ]]; then
    echo "release refused: current branch is not main" >&2
    exit 1
fi
if [[ -n $(git status --porcelain) ]]; then
    echo "release refused: worktree is not clean" >&2
    exit 1
fi

git fetch --quiet origin main
local_head=$(git rev-parse HEAD)
remote_head=$(git rev-parse refs/remotes/origin/main)
# Being ahead of origin is the normal case: work is committed locally, then the
# release commit goes on top and the whole thing is pushed once. What must be
# refused is divergence — releasing onto a history the remote does not contain
# would produce a tag nobody else can reach. So require that origin/main is an
# ancestor of HEAD rather than equal to it.
if [[ "$local_head" != "$remote_head" ]] &&
    ! git merge-base --is-ancestor "$remote_head" "$local_head"; then
    echo "release refused: local main has diverged from origin/main" >&2
    echo "local:  $local_head" >&2
    echo "remote: $remote_head" >&2
    echo "rebase or reset onto origin/main before releasing" >&2
    exit 1
fi
if [[ "$local_head" != "$remote_head" ]]; then
    ahead=$(git rev-list --count "$remote_head..$local_head")
    echo "note: releasing $ahead unpushed commit(s) together with the bump"
fi

current_version=$(
    sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml |
        head -n1
)
if [[ ! "$current_version" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
    echo "release refused: invalid workspace version: $current_version" >&2
    exit 1
fi
next_version="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}.$((BASH_REMATCH[3] + 1))"

echo "Legionix patch release: $current_version -> $next_version"
if [[ "$local_head" == "$remote_head" ]]; then
    echo "Source: $local_head (main == origin/main)"
else
    echo "Source: $local_head ($ahead commit(s) ahead of origin/main)"
fi
if (( dry_run )); then
    echo "Dry run complete; no files changed."
    exit 0
fi

backup_dir=$(mktemp -d)
cp Cargo.toml "$backup_dir/"
committed=0

cleanup() {
    status=$?
    if (( status != 0 && committed == 0 )); then
        git restore --staged -- Cargo.toml 2>/dev/null || true
        cp "$backup_dir/Cargo.toml" Cargo.toml
        echo "Release failed before commit; Cargo.toml was restored." >&2
    fi
    rm -rf -- "$backup_dir"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

sed -i \
    "/^\[workspace.package\]/,/^\[/s/^version = \"$current_version\"$/version = \"$next_version\"/" \
    Cargo.toml

# Run the same local gates expected before the version-triggered GitHub release
# workflow. The workspace/product version changes, while crate package
# versions remain stable and explicit in their own manifests.
cargo metadata --no-deps --format-version 1 >/dev/null
cargo fmt --all --check
cargo check --workspace
sh -n dist/install.sh
make -C dist/legionix-wmi-bridge test
git diff --check

changed_files=$(git diff --name-only)
if [[ "$changed_files" != Cargo.toml ]]; then
    echo "release refused: unexpected changed files after validation:" >&2
    printf '%s\n' "$changed_files" >&2
    exit 1
fi

git add Cargo.toml
git commit \
    -m "chore(release): bump version to $next_version" \
    -m "Create the validated patch release checkpoint and trigger the heavy build, audit, and rolling publish jobs."
committed=1

if (( push_release )); then
    git push origin main
    echo "Released $next_version from $(git rev-parse HEAD)."
else
    echo "Created local release commit for $next_version; push was skipped."
fi
