fn main() {
    use std::process::Command;
    let sha = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=GIT_SHA={sha}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs/heads/main");

    // Optional GitHub token baked in at build time so the update-check can
    // hit the private repo's releases API. Injected by CI via a repository
    // secret; empty for local dev builds (update check then just fails
    // with 404, which is fine — we're not shipping those anyway).
    let token = std::env::var("LEGIONIX_UPDATE_TOKEN").unwrap_or_default();
    println!("cargo:rustc-env=LEGIONIX_UPDATE_TOKEN={token}");
    println!("cargo:rerun-if-env-changed=LEGIONIX_UPDATE_TOKEN");

    slint_build::compile("ui/app.slint").expect("slint compile");
}
