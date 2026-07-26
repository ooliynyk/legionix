fn main() {
    use std::env;
    use std::process::Command;

    let sha = env::var("LEGIONIX_GIT_SHA")
        .or_else(|_| env::var("GITHUB_SHA"))
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.chars().take(12).collect())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "--short=12", "HEAD"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=GIT_SHA={sha}");
    println!("cargo:rerun-if-env-changed=LEGIONIX_GIT_SHA");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs/heads/main");

    let emit_debug_info = std::env::var("PROFILE").is_ok_and(|profile| profile != "release");
    let config = slint_build::CompilerConfiguration::new().with_debug_info(emit_debug_info);
    slint_build::compile_with_config("ui/app.slint", config).expect("slint compile");
}
