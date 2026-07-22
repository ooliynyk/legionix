//! Rolling-release update check via the distribution gist's metadata.json.

use serde::Deserialize;

const METADATA_URL: &str = "https://gist.githubusercontent.com/ooliynyk/a5ee12fa3dec39b36de616b653c109aa/raw/metadata.json";

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub commit: String,
    pub published_at: String,
    #[allow(dead_code)]
    pub body: String,
}

#[derive(Deserialize)]
struct MetadataJson {
    /// Every field but `commit` is optional so a metadata shape drift never
    /// prevents the client from noticing that the SHA differs and prompting
    /// the user to update.
    #[serde(default)]
    version: String,
    #[serde(default)]
    tag: String,
    commit: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    body: String,
}

pub fn current_commit() -> &'static str {
    env!("GIT_SHA")
}

/// Fetch latest release info from the distribution gist. Returns None on any
/// network/parse error; each failure path is logged so `RUST_LOG=debug`
/// reveals the cause.
pub fn check_latest() -> Option<UpdateInfo> {
    log::debug!("GET {METADATA_URL}");
    let mut response = match ureq::get(METADATA_URL)
        .header("User-Agent", "legionix-gui")
        .call()
    {
        Ok(r) => r,
        Err(e) => {
            log::warn!("update check: HTTP call failed: {e}");
            return None;
        }
    };
    let status = response.status();
    log::debug!("HTTP {status}");
    if !status.is_success() {
        log::warn!("update check: non-success status {status}");
        return None;
    }
    let json: MetadataJson = match response.body_mut().read_json() {
        Ok(j) => j,
        Err(e) => {
            log::warn!("update check: JSON parse failed: {e}");
            return None;
        }
    };
    // Prefer explicit "version" (metadata schema ≥ 0.2.23); fall back to the
    // "tag" string ("rolling") for older gist snapshots.
    let version = if json.version.is_empty() {
        json.tag
    } else {
        json.version
    };
    log::info!(
        "update check: version={} commit={} published={}",
        version,
        json.commit,
        json.published_at
    );
    Some(UpdateInfo {
        version,
        commit: json.commit,
        published_at: json.published_at,
        body: json.body,
    })
}

/// Returns true if the remote commit differs from our built-in SHA.
pub fn compare(remote: &UpdateInfo) -> bool {
    let ours = current_commit();
    let differs = !remote.commit.starts_with(ours) && ours != "unknown";
    log::info!(
        "update check: local={} remote={} → differs={}",
        ours,
        remote.commit,
        differs
    );
    differs
}
