// Writes the product name and version into the exe. Needs the Windows SDK's rc.exe,
// which comes with the MSVC toolchain that release builds use.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let mut r = winresource::WindowsResource::new();
        r.set("ProductName", "Sweep").set("FileDescription", "Sweep").set("LegalCopyright", "Sweep contributors, MIT License");
        r.compile().expect("rc.exe failed");
    }
}
