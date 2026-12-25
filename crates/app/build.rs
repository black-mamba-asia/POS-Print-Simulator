//! Embeds the icon and version info in the Windows .exe.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "POS Print Simulator");
        res.set("FileDescription", "POS Print Simulator");
        res.set("CompanyName", "Black Mamba Asia");
        // Public domain: the field states that rather than claiming a right.
        res.set("LegalCopyright", "Public domain (Unlicense) - no rights reserved");
        res.compile().expect("embed Windows icon");
    }
}
