//! Rolling-release update check via GitHub REST API.

use serde::Deserialize;

const RELEASE_API: &str =
    "https://api.github.com/repos/ooliynyk/legionix/releases/tags/rolling-release";

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub tag: String,
    pub commit: String,
    pub published_at: String,
    #[allow(dead_code)]
    pub body: String,
}

#[derive(Deserialize)]
struct ReleaseJson {
    tag_name: String,
    target_commitish: String,
    published_at: String,
    body: String,
}

pub fn current_commit() -> &'static str {
    env!("GIT_SHA")
}

/// Fetch latest release info. Returns None on any network/parse error;
/// each failure path is logged so `RUST_LOG=debug` reveals the cause.
pub fn check_latest() -> Option<UpdateInfo> {
    log::debug!("GET {RELEASE_API}");
    let mut req = ureq::get(RELEASE_API).header("User-Agent", "legionix-gui");
    // Fine-grained PAT baked in by CI so the update endpoint on a private
    // repo returns 200 instead of 404. Only granted `Contents: Read` on
    // this repo; can be revoked/rotated without app-side changes.
    let token = env!("LEGIONIX_UPDATE_TOKEN");
    if !token.is_empty() {
        req = req.header("Authorization", &format!("Bearer {token}"));
    }
    let mut response = match req.call() {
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
    let json: ReleaseJson = match response.body_mut().read_json() {
        Ok(j) => j,
        Err(e) => {
            log::warn!("update check: JSON parse failed: {e}");
            return None;
        }
    };
    log::info!(
        "update check: release tag={} commit={} published={}",
        json.tag_name,
        json.target_commitish,
        json.published_at
    );
    Some(UpdateInfo {
        tag: json.tag_name,
        commit: json.target_commitish,
        published_at: json.published_at,
        body: json.body,
    })
}

/// Returns true if the remote commit differs from our built-in SHA.
pub fn compare(remote: &UpdateInfo) -> bool {
    let ours = current_commit();
    // remote.commit is the full SHA; compare against our short prefix.
    let differs = !remote.commit.starts_with(ours) && ours != "unknown";
    log::info!(
        "update check: local={} remote={} → differs={}",
        ours,
        remote.commit,
        differs
    );
    differs
}
