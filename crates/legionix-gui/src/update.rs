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

/// True when the remote version is newer than the running version.
///
/// A commit SHA is release provenance only. It must never on its own trigger
/// an update: source builds and distribution metadata may legitimately refer
/// to different commits carrying the same published version.
pub fn compare(remote: &UpdateInfo) -> bool {
    let local_version = legionix_core::BUILD_VERSION;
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
    _remote_commit: &str,
    local_version: &str,
    _local_commit: &str,
) -> bool {
    version_cmp(remote_version, local_version).is_gt()
}

fn version_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let parse = |value: &str| {
        let without_build = value.split_once('+').map_or(value, |(base, _)| base);
        let (release, prerelease) = without_build
            .split_once('-')
            .map_or((without_build, None), |(base, suffix)| (base, Some(suffix)));
        (
            release
                .split('.')
                .map(|part| part.parse::<u32>().unwrap_or(0))
                .collect::<Vec<_>>(),
            prerelease.map(str::to_owned),
        )
    };
    let (left_release, left_pre) = parse(left);
    let (right_release, right_pre) = parse(right);
    left_release.cmp(&right_release).then_with(|| {
        match (left_pre.as_deref(), right_pre.as_deref()) {
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(left), Some(right)) => left.cmp(right),
            (None, None) => std::cmp::Ordering::Equal,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::is_update;

    #[test]
    fn newer_version_is_an_update() {
        assert!(is_update("0.3.43", "new-sha", "0.3.42", "old-sha"));
    }

    #[test]
    fn different_commit_at_same_version_is_not_an_update() {
        assert!(!is_update(
            "0.3.42",
            "different-remote-sha",
            "0.3.42",
            "different-local-sha",
        ));
    }

    #[test]
    fn older_version_is_never_an_update() {
        assert!(!is_update("0.3.41", "new-sha", "0.3.42", "old-sha"));
    }

    #[test]
    fn commit_metadata_does_not_change_version_ordering() {
        assert!(is_update("0.3.43", "unknown", "0.3.42", "unknown"));
        assert!(!is_update("0.3.41", "new-sha", "0.3.42", "old-sha"));
    }

    #[test]
    fn official_release_supersedes_same_base_local_build() {
        assert!(is_update(
            "0.3.59",
            "release",
            "0.3.59-local.alex+g1234567",
            "local"
        ));
        assert!(!is_update(
            "0.3.59-local.alex+g1234567",
            "local",
            "0.3.59",
            "release"
        ));
    }
}
