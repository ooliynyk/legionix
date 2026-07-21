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

/// Fetch latest release info. Returns None on any network/parse error.
pub fn check_latest() -> Option<UpdateInfo> {
    let mut response = ureq::get(RELEASE_API)
        .header("User-Agent", "legionix-gui")
        .call()
        .ok()?;
    let json: ReleaseJson = response.body_mut().read_json().ok()?;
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
    !remote.commit.starts_with(ours) && ours != "unknown"
}
