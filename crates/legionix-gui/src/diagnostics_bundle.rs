//! User-owned support archive combining desktop and system diagnostics.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

fn user_log_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        })
        .join("legionix")
}

fn copy_log_files(source: &Path, destination: &Path) -> Result<usize, String> {
    let entries = match std::fs::read_dir(source) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("cannot read {}: {error}", source.display())),
    };
    std::fs::create_dir_all(destination)
        .map_err(|error| format!("cannot create {}: {error}", destination.display()))?;
    let mut copied = 0;
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("cannot enumerate {}: {error}", source.display()))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect {}: {error}", entry.path().display()))?;
        if !file_type.is_file() || entry.path().extension().is_none_or(|ext| ext != "log") {
            continue;
        }
        let target = destination.join(entry.file_name());
        std::fs::copy(entry.path(), &target).map_err(|error| {
            format!(
                "cannot copy {} to {}: {error}",
                entry.path().display(),
                target.display()
            )
        })?;
        copied += 1;
    }
    Ok(copied)
}

fn command_snapshot(program: &str, args: &[&str]) -> String {
    match Command::new(program).args(args).output() {
        Ok(output) => {
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            if !output.stderr.is_empty() {
                text.push_str("\n--- stderr ---\n");
                text.push_str(&String::from_utf8_lossy(&output.stderr));
            }
            if !output.status.success() {
                text.push_str(&format!("\n--- exit status: {} ---\n", output.status));
            }
            text
        }
        Err(error) => format!("<unavailable: {error}>\n"),
    }
}

pub fn export(destination: &Path) -> Result<(), String> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let stage = std::env::temp_dir().join(format!(
        "legionix-diagnostics-{}-{stamp}-{nonce}",
        std::process::id(),
    ));
    std::fs::create_dir(&stage)
        .map_err(|error| format!("cannot create {}: {error}", stage.display()))?;
    let archive_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("legionix-diagnostics.tar.gz");
    let partial_archive = destination.with_file_name(format!(
        ".{archive_name}.{}.partial-{nonce}",
        std::process::id()
    ));

    let result = (|| {
        let user_logs = user_log_dir();
        let daemon_logs = Path::new("/var/log/legionix");
        let user_count = copy_log_files(&user_logs, &stage.join("logs/user"))?;
        let daemon_count = copy_log_files(daemon_logs, &stage.join("logs/system"))?;

        std::fs::write(
            stage.join("legionix-status.txt"),
            command_snapshot("/usr/local/bin/legionix", &["status"]),
        )
        .map_err(|error| format!("cannot write status snapshot: {error}"))?;
        std::fs::write(
            stage.join("journal-legionixd.txt"),
            command_snapshot(
                "journalctl",
                &["-u", "legionixd", "--no-pager", "-n", "1000"],
            ),
        )
        .map_err(|error| format!("cannot write daemon journal: {error}"))?;
        std::fs::write(
            stage.join("journal-gui.txt"),
            command_snapshot(
                "journalctl",
                &["--user", "_COMM=legionix-gui", "--no-pager", "-n", "500"],
            ),
        )
        .map_err(|error| format!("cannot write GUI journal: {error}"))?;
        std::fs::write(
            stage.join("journal-tray.txt"),
            command_snapshot(
                "journalctl",
                &["--user", "_COMM=legionix-tray", "--no-pager", "-n", "500"],
            ),
        )
        .map_err(|error| format!("cannot write tray journal: {error}"))?;

        let mut manifest = String::new();
        let _ = writeln!(
            manifest,
            "generated_at={}",
            chrono::Local::now().to_rfc3339()
        );
        let _ = writeln!(
            manifest,
            "legionix_version={}",
            legionix_core::BUILD_VERSION
        );
        let _ = writeln!(manifest, "git_commit={}", env!("GIT_SHA"));
        let _ = writeln!(manifest, "user_log_source={}", user_logs.display());
        let _ = writeln!(manifest, "user_log_files={user_count}");
        let _ = writeln!(manifest, "daemon_log_source={}", daemon_logs.display());
        let _ = writeln!(manifest, "daemon_log_files={daemon_count}");
        std::fs::write(stage.join("manifest.txt"), manifest)
            .map_err(|error| format!("cannot write diagnostics manifest: {error}"))?;

        let output = Command::new("tar")
            .args(["--create", "--gzip", "--file"])
            .arg(&partial_archive)
            .args(["--directory"])
            .arg(&stage)
            .arg(".")
            .output()
            .map_err(|error| format!("cannot start tar: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "tar failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        std::fs::rename(&partial_archive, destination).map_err(|error| {
            format!(
                "cannot publish {} as {}: {error}",
                partial_archive.display(),
                destination.display()
            )
        })?;
        Ok(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&partial_archive);
    }
    if let Err(error) = std::fs::remove_dir_all(&stage) {
        log::warn!(
            "diagnostics staging cleanup failed for {}: {error}",
            stage.display()
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{copy_log_files, export};

    #[test]
    fn collects_only_log_files() {
        let root =
            std::env::temp_dir().join(format!("legionix-diagnostics-test-{}", std::process::id()));
        let source = root.join("source");
        let destination = root.join("destination");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("legionix.log"), "gui").unwrap();
        std::fs::write(source.join("legionix-tray_r00001.log"), "tray").unwrap();
        std::fs::write(source.join("ignore.txt"), "not a log").unwrap();

        assert_eq!(copy_log_files(&source, &destination).unwrap(), 2);
        assert_eq!(
            std::fs::read_to_string(destination.join("legionix.log")).unwrap(),
            "gui"
        );
        assert_eq!(
            std::fs::read_to_string(destination.join("legionix-tray_r00001.log")).unwrap(),
            "tray"
        );
        assert!(!destination.join("ignore.txt").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn writes_readable_archive_with_provenance() {
        let archive = std::env::temp_dir().join(format!(
            "legionix-diagnostics-test-{}.tar.gz",
            std::process::id()
        ));
        export(&archive).unwrap();
        let output = std::process::Command::new("tar")
            .args(["--list", "--gzip", "--file"])
            .arg(&archive)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "archive listing failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let listing = String::from_utf8_lossy(&output.stdout);
        assert!(listing.lines().any(|line| line.ends_with("manifest.txt")));
        assert!(
            listing
                .lines()
                .any(|line| line.ends_with("legionix-status.txt"))
        );
        assert!(
            listing
                .lines()
                .any(|line| line.ends_with("journal-legionixd.txt"))
        );
        std::fs::remove_file(archive).unwrap();
    }
}
