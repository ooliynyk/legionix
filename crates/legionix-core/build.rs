fn main() {
    let version = std::env::var("LEGIONIX_BUILD_VERSION")
        .or_else(|_| std::fs::read_to_string("../../VERSION").map(|value| value.trim().to_owned()))
        .unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").expect("Cargo package version"));
    println!("cargo:rustc-env=LEGIONIX_BUILD_VERSION={version}");
    println!("cargo:rerun-if-env-changed=LEGIONIX_BUILD_VERSION");
    println!("cargo:rerun-if-changed=../../VERSION");
    println!("cargo:rerun-if-changed=locales/en.yml");
    println!("cargo:rerun-if-changed=locales/uk.yml");
}
