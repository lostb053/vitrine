fn main() {
    let cfg = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", cfg).expect("ui");
    println!("cargo:rerun-if-changed=assets");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico")
        .set("ProductName", "Vitrine")
        .set("FileDescription", "Vitrine");
    r.compile().expect("icon resource");
}
