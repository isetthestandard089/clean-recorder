//! Puts icon and version information into the .exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "Clean Recorder")
            .set("FileDescription", "Clean Recorder")
            .set("LegalCopyright", "MIT License")
            .compile()
            .expect("cannot add the icon to the program");
    }
}
