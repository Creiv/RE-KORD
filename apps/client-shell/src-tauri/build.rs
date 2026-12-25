fn main() {
    // `capabilities/mobile.json` is the permission of the QR scanner, and a
    // capability that names a plugin the build does not have is an error.
    let attributes = tauri_build::Attributes::new();
    let attributes = if std::env::var_os("CARGO_FEATURE_SCANNER").is_some() {
        attributes
    } else {
        println!("cargo:rerun-if-changed=capabilities");
        attributes.capabilities_path_pattern("./capabilities/default.json")
    };
    tauri_build::try_build(attributes).expect("tauri-build failed");
}
