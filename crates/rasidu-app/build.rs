fn main() {
    // The release workflow sets RASIDU_VERSION from the tag (src/updater.rs, APP_VERSION).
    println!("cargo:rerun-if-env-changed=RASIDU_VERSION");
    // The UI entry file imports all other .slint files.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    if let Err(e) = slint_build::compile_with_config("ui/main.slint", config) {
        eprintln!("slint compile error: {e}");
        std::process::exit(1);
    }
}
