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

/// Fetch latest release info from the distribution gist. Returns None on any
/// network/parse error; each failure path is logged so `RUST_LOG=debug`
/// reveals the cause.
pub fn check_latest() -> Option<UpdateInfo> {
    // Bust Fastly's ~5-min CDN cache on the gist raw URL — unique query
    // param forces a fresh origin fetch. Otherwise a newly-published
    // metadata.json is invisible to clients until the cache expires,
    // which for a 15-min auto-check timer means users could miss two
    // consecutive checks after a push.
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let url = format!("{METADATA_URL}?t={epoch}");
    log::debug!("GET {url}");
    let mut response = match ureq::get(&url)
        .header("User-Agent", "legionix-gui")
        .header("Cache-Control", "no-cache")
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

/// True when the remote build is newer than the running build.
///
/// This is a rolling distribution: multiple published builds can deliberately
/// share one Cargo version. A remote SHA different from the SHA embedded in
/// the running GUI therefore counts as an update when versions are equal.
/// A lower version never counts as an update, even if its SHA differs.
pub fn compare(remote: &UpdateInfo) -> bool {
    let local_version = env!("CARGO_PKG_VERSION");
    let local_commit = env!("GIT_SHA");
    let newer = is_update(&remote.version, &remote.commit, local_version, local_commit);
    log::info!(
        "update check: local=v{local_version} sha={local_commit} remote=v{} sha={} → newer={newer}",
        remote.version,
        remote.commit
    );
    newer
}

fn is_update(
    remote_version: &str,
    remote_commit: &str,
    local_version: &str,
    local_commit: &str,
) -> bool {
    match version_cmp(remote_version, local_version) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => {
            // Do not prompt indefinitely for legacy metadata with no SHA, or
            // for a source archive build where Cargo could not embed one.
            !remote_commit.is_empty()
                && remote_commit != "unknown"
                && !local_commit.is_empty()
                && local_commit != "unknown"
                && !same_commit(remote_commit, local_commit)
        }
    }
}

/// `git rev-parse --short` is a valid abbreviated object name. Older GUI
/// builds embedded such a short SHA while metadata always carries GitHub's
/// full SHA, so compare their shared prefix rather than requiring byte-for-
/// byte equality.
fn same_commit(left: &str, right: &str) -> bool {
    const MIN_ABBREV_LEN: usize = 7;
    let shorter = left.len().min(right.len());
    shorter >= MIN_ABBREV_LEN && left[..shorter] == right[..shorter]
}

fn version_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let parts = |s: &str| -> Vec<u32> { s.split('.').filter_map(|p| p.parse().ok()).collect() };
    parts(left).cmp(&parts(right))
}

#[cfg(test)]
mod tests {
    use super::is_update;

    #[test]
    fn newer_version_is_an_update() {
        assert!(is_update("0.3.43", "new-sha", "0.3.42", "old-sha"));
    }

    #[test]
    fn new_commit_at_same_version_is_an_update() {
        assert!(is_update("0.3.42", "new-sha", "0.3.42", "old-sha"));
        assert!(!is_update("0.3.42", "same-sha", "0.3.42", "same-sha"));
    }

    #[test]
    fn abbreviated_local_sha_matches_full_published_sha() {
        assert!(!is_update(
            "0.3.42",
            "2e8aaca12d8d5b5873ccc37618a8f7c7fd3e844a",
            "0.3.42",
            "2e8aaca12d8d",
        ));
    }

    #[test]
    fn older_version_is_never_an_update() {
        assert!(!is_update("0.3.41", "new-sha", "0.3.42", "old-sha"));
    }

    #[test]
    fn unknown_commit_does_not_cause_an_endless_prompt() {
        assert!(!is_update("0.3.42", "unknown", "0.3.42", "old-sha"));
        assert!(!is_update("0.3.42", "new-sha", "0.3.42", "unknown"));
    }
}
