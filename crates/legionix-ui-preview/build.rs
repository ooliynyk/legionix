fn main() {
    let config = slint_build::CompilerConfiguration::new().with_debug_info(true);
    slint_build::compile_with_config("../legionix-gui/ui/app.slint", config)
        .expect("compile shared Legionix UI for browser preview");
    let version = std::env::var("LEGIONIX_BUILD_VERSION")
        .ok()
        .or_else(|| {
            std::fs::read_to_string("../../Cargo.toml")
                .ok()
                .and_then(|manifest| {
                    manifest
                        .split_once("[workspace.package]")
                        .and_then(|(_, rest)| rest.split_once("\n["))
                        .and_then(|(section, _)| {
                            section.lines().find_map(|line| {
                                line.strip_prefix("version = \"")
                                    .and_then(|value| value.strip_suffix('"'))
                                    .map(str::to_owned)
                            })
                        })
                })
        })
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").expect("Cargo package version"));
    println!("cargo:rustc-env=LEGIONIX_BUILD_VERSION={version}");
    println!("cargo:rerun-if-env-changed=LEGIONIX_BUILD_VERSION");
    println!("cargo:rerun-if-changed=../../Cargo.toml");
}
