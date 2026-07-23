---
name: legionix-release-provenance
description: Trace Legionix release and updater provenance across workspace source, published metadata, release archive, installed binaries, and running processes. Use for version mismatch, updater, installer, tray, or release-asset reports before changing code or invoking an installer.
---

# Legionix Release Provenance

Delegate the read-only evidence pass to `release_provenance_auditor` when it is
independent of implementation. Establish one version/provenance chain in this
order:

1. Source: workspace `Cargo.toml`, HEAD commit, and the unpublished version
   bump relative to `@{upstream}`.
2. Publication: rolling metadata version, commit, timestamp, and installer
   script version stamp.
3. Archive: extract or stream-inspect each published binary's embedded package
   version; do not infer archive contents from metadata.
4. Installation: inspect `/usr/local/bin` artifact timestamps and embedded
   versions without invoking an installer or executing a Legionix binary;
   `--version` is not a supported safe probe for all binaries.
5. Runtime: resolve `/proc/<pid>/exe` for GUI/tray/daemon and compare it to
   the intended artifact.

Return a compact chain and name the first divergent layer. Do not execute,
restart, install, or kill anything until the parent explicitly chooses a repair.
