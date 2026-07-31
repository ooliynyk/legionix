//! Removal of display-routing files earlier versions of this product
//! installed.
//!
//! That is the entire job. The product no longer steers the compositor —
//! firmware's `boot_vga` already tells every compositor which GPU to prefer —
//! so these files are deleted on upgrade and nothing takes their place.
//!
//! Third-party compositor configuration is never read, moved or rewritten. An
//! earlier version quarantined whole user files (`~/.zprofile`,
//! `~/.config/hypr/*`) whose device pin named a `cardN` node missing from the
//! current boot; since `cardN` numbering is per-boot and this product's own
//! iGPU-only mode legitimately removes a card, that could rename a login
//! profile or a compositor config and leave the next session unusable.

use std::path::{Path, PathBuf};

/// Files previous versions installed. Removing them is the migration.
const MANAGED_SYSTEM_FILES: [&str; 3] = [
    "/etc/X11/xorg.conf.d/20-legionix-igpu-primary.conf",
    "/run/udev/rules.d/99-legionix-gpu-guard.rules",
    "/usr/local/lib/systemd/user-environment-generators/99-legionix-gpu-guard",
];

/// Directory that held quarantined copies of the Xorg policy.
const MANAGED_BACKUP_DIR: &str = "/etc/X11/xorg.conf.d";
const MANAGED_BACKUP_PREFIX: &str = "20-legionix-igpu-primary.conf.legionix-disabled-";

/// Persisted iGPU-primary intent, meaningless now that nothing is imposed.
const LEGACY_SYSTEM_INTENT: &str = "/var/lib/legionix/gpu-primary.intent";

/// Per-user leftovers. The GUI removes these as the session owner; the daemon
/// runs as root and must not guess whose home to touch.
pub const LEGACY_USER_FILES: [&str; 2] = [
    "legionix/gpu-primary.intent",
    "environment.d/50-legionix-igpu-primary.conf",
];

/// Quarantined copies of our own Xorg policy from earlier repairs. A directory
/// that cannot be enumerated is reported, never silently treated as empty.
fn backup_copies(targets: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(MANAGED_BACKUP_DIR) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(MANAGED_BACKUP_PREFIX)
        {
            targets.push(entry.path());
        }
    }
    Ok(())
}

fn remove_if_present(path: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Delete the system-wide files this product installed to steer display
/// routing, reporting one action per removal.
///
/// Every removal is attempted even if an earlier one fails, so a read-only
/// `/run` cannot hide the work that did succeed; the first error is returned
/// alongside the actions already performed.
pub fn purge_managed_files() -> (Vec<String>, Option<String>) {
    let mut targets: Vec<PathBuf> = MANAGED_SYSTEM_FILES.iter().map(PathBuf::from).collect();
    targets.push(PathBuf::from(LEGACY_SYSTEM_INTENT));
    let mut actions = Vec::new();
    let mut failure = None;
    if let Err(error) = backup_copies(&mut targets) {
        failure.get_or_insert(format!("{MANAGED_BACKUP_DIR}: {error}"));
    }
    for target in targets {
        match remove_if_present(&target) {
            Ok(true) => actions.push(format!(
                "removed managed display-routing file {}",
                target.display()
            )),
            Ok(false) => {}
            Err(error) => {
                failure.get_or_insert(format!("{}: {error}", target.display()));
            }
        }
    }
    (actions, failure)
}

/// Delete this product's per-user leftovers under the given config directory.
pub fn purge_user_files(config_dir: &Path) -> (Vec<String>, Option<String>) {
    let mut actions = Vec::new();
    let mut failure = None;
    for relative in LEGACY_USER_FILES {
        let path = config_dir.join(relative);
        match remove_if_present(&path) {
            Ok(true) => actions.push(format!("removed managed user file {}", path.display())),
            Ok(false) => {}
            Err(error) => {
                failure.get_or_insert(format!("{}: {error}", path.display()));
            }
        }
    }
    if let Err(error) = quarantined_user_copies(config_dir, &mut actions) {
        failure.get_or_insert(error);
    }
    (actions, failure)
}

/// Remove the quarantine copies an earlier version made of its own pin file.
///
/// `environment.d` only reads `*.conf`, so a copy renamed to
/// `…conf.disabled-dgpu-only-20260726` is already inert — but it still contains
/// a `KWIN_DRM_DEVICES` line naming a per-boot `cardN`, which is exactly the
/// thing that once left a session unable to start. Only our own prefix is
/// matched, so a file someone else renamed is never touched.
fn quarantined_user_copies(config_dir: &Path, actions: &mut Vec<String>) -> Result<(), String> {
    const QUARANTINE_PREFIX: &str = "50-legionix-igpu-primary.conf.disabled";
    let dir = config_dir.join("environment.d");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{}: {error}", dir.display())),
    };
    for entry in entries {
        let path = entry
            .map_err(|error| format!("{}: {error}", dir.display()))?
            .path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(QUARANTINE_PREFIX))
        {
            continue;
        }
        match remove_if_present(&path) {
            Ok(true) => actions.push(format!("removed quarantined pin copy {}", path.display())),
            Ok(false) => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_list_covers_every_routing_mechanism_we_ever_installed() {
        let joined = MANAGED_SYSTEM_FILES.join(" ");
        assert!(joined.contains("xorg.conf.d"), "Xorg policy");
        assert!(joined.contains("udev/rules.d"), "Mutter tagging");
        assert!(
            joined.contains("user-environment-generators"),
            "compositor device list"
        );
    }

    #[test]
    fn every_managed_path_is_one_this_product_authored() {
        // A path outside these prefixes would mean deleting someone else's
        // configuration, which this module must never do.
        for path in MANAGED_SYSTEM_FILES
            .iter()
            .chain([LEGACY_SYSTEM_INTENT].iter())
        {
            assert!(path.contains("legionix"), "{path} is not ours");
        }
        for path in LEGACY_USER_FILES {
            assert!(path.contains("legionix"), "{path} is not ours");
        }
    }

    #[test]
    fn removing_an_absent_file_is_not_an_action() {
        let dir = std::env::temp_dir().join(format!("legionix-hygiene-{}", std::process::id()));
        let (actions, failure) = purge_user_files(&dir);
        assert!(actions.is_empty());
        assert_eq!(failure, None);
    }
}

#[cfg(test)]
mod quarantine_tests {
    use super::*;

    fn config_dir() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "legionix-hygiene-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(root.join("environment.d")).expect("temp dir");
        root
    }

    #[test]
    fn quarantined_copies_of_our_own_pin_are_removed() {
        // Inert, because environment.d only reads *.conf — but each still names
        // a per-boot cardN in KWIN_DRM_DEVICES, which is the stale pin that
        // once left a session unable to start.
        let root = config_dir();
        let env_dir = root.join("environment.d");
        for name in [
            "50-legionix-igpu-primary.conf.disabled",
            "50-legionix-igpu-primary.conf.disabled-dgpu-only-20260726",
        ] {
            std::fs::write(env_dir.join(name), "KWIN_DRM_DEVICES=/dev/dri/card2\n").unwrap();
        }
        let (actions, failure) = purge_user_files(&root);
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            actions
                .iter()
                .filter(|action| action.contains("quarantined pin copy"))
                .count(),
            2,
            "{actions:?}"
        );
        assert!(std::fs::read_dir(&env_dir).unwrap().next().is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_file_someone_else_named_is_left_alone() {
        let root = config_dir();
        let env_dir = root.join("environment.d");
        let theirs = env_dir.join("90-my-own.conf.disabled");
        std::fs::write(&theirs, "FOO=1\n").unwrap();
        let (actions, failure) = purge_user_files(&root);
        assert!(failure.is_none(), "{failure:?}");
        assert!(actions.is_empty(), "{actions:?}");
        assert!(theirs.exists(), "another owner's file must survive");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_missing_environment_directory_is_not_a_failure() {
        let root =
            std::env::temp_dir().join(format!("legionix-hygiene-empty-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (actions, failure) = purge_user_files(&root);
        assert!(failure.is_none(), "{failure:?}");
        assert!(actions.is_empty());
        std::fs::remove_dir_all(&root).ok();
    }
}
