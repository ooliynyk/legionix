//! Sysfs I/O primitives shared by every legionix-* facade crate.
//!
//! Two things live here so the facades don't have to re-invent them:
//!   - `Error` / `Result` — one error type across all sysfs reads/writes and
//!     the domain-specific "unknown attribute / out-of-range" cases that
//!     bubble up through the tunables layer.
//!   - `read_i64` / `read_trimmed` / `write_str` — typed helpers so a facade
//!     never has to hand-roll trimming + parse + std::io::Error mapping.

use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("interface not found: {0}")]
    NotFound(&'static str),

    #[error("failed to read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("failed to write {path}: {source} (root required?)")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("unexpected value in {path}: {value:?}")]
    Parse { path: PathBuf, value: String },

    #[error("value {value} out of range [{min}, {max}] for attribute '{name}'")]
    OutOfRange {
        name: String,
        value: i64,
        min: i64,
        max: i64,
    },

    #[error("unknown profile '{0}'")]
    UnknownProfile(String),

    #[error("unknown attribute '{0}'")]
    UnknownAttribute(String),

    #[error("operation is not supported by this firmware: {0}")]
    NotSupported(String),

    /// A firmware command was accepted by sysfs but the controller reported
    /// that it has not taken effect.  This must not be surfaced as success:
    /// callers need the detail to tell the user what is still blocking it.
    #[error("firmware did not apply requested operation: {0}")]
    NotApplied(String),
}

pub fn read_trimmed(path: &Path) -> Result<String> {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .map_err(|source| Error::Read {
            path: path.to_path_buf(),
            source,
        })
}

pub fn read_i64(path: &Path) -> Result<i64> {
    let raw = read_trimmed(path)?;
    raw.parse().map_err(|_| Error::Parse {
        path: path.to_path_buf(),
        value: raw,
    })
}

pub fn write_str(path: &Path, value: &str) -> Result<()> {
    // Every hardware mutation goes through this primitive. Keep the audit
    // trail here so a newly-added HAL endpoint cannot accidentally become a
    // silent write. Values are firmware knobs, never credentials.
    log::info!("sysfs write request: {} <- {:?}", path.display(), value);
    match std::fs::write(path, value) {
        Ok(()) => {
            log::info!("sysfs write succeeded: {}", path.display());
            Ok(())
        }
        Err(source) => {
            log::warn!(
                "sysfs write failed: {} <- {:?}: {source}",
                path.display(),
                value
            );
            Err(Error::Write {
                path: path.to_path_buf(),
                source,
            })
        }
    }
}
