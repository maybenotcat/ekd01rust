fn main() {
    println!("cargo:rerun-if-changed=ui/flasher.slint");
    slint_build::compile_with_config(
        "ui/flasher.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent-dark".into()),
    )
    .expect("compile flasher UI");
}
