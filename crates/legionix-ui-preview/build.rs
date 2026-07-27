fn main() {
    let config = slint_build::CompilerConfiguration::new().with_debug_info(true);
    slint_build::compile_with_config("../legionix-gui/ui/app.slint", config)
        .expect("compile shared Legionix UI for browser preview");
}
