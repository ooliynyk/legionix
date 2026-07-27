fn main() {
    let config = slint_build::CompilerConfiguration::new().with_debug_info(true);
    slint_build::compile_with_config("../legionix-gui/ui/app.slint", config)
        .expect("compile shared Legionix UI for browser preview");
    let version = std::env::var("LEGIONIX_BUILD_VERSION")
        .or_else(|_| std::fs::read_to_string("../../VERSION").map(|value| value.trim().to_owned()))
        .unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").expect("Cargo package version"));
    println!("cargo:rustc-env=LEGIONIX_BUILD_VERSION={version}");
    println!("cargo:rerun-if-env-changed=LEGIONIX_BUILD_VERSION");
    println!("cargo:rerun-if-changed=../../VERSION");
}
