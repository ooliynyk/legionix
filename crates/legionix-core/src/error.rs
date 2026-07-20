use std::path::PathBuf;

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
}

pub(crate) fn read_trimmed(path: &std::path::Path) -> Result<String> {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .map_err(|source| Error::Read {
            path: path.to_path_buf(),
            source,
        })
}

pub(crate) fn read_i64(path: &std::path::Path) -> Result<i64> {
    let raw = read_trimmed(path)?;
    raw.parse().map_err(|_| Error::Parse {
        path: path.to_path_buf(),
        value: raw,
    })
}

pub(crate) fn write_str(path: &std::path::Path, value: &str) -> Result<()> {
    std::fs::write(path, value).map_err(|source| Error::Write {
        path: path.to_path_buf(),
        source,
    })
}
