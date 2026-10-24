//! Windows: embeds the icon, version information and the application manifest, so that
//! Explorer, "Open with" and the Start menu show "Glance" with its icon.

fn main() {
    println!("cargo:rerun-if-changed=../../packaging/icons/glance.ico");
    println!("cargo:rerun-if-changed=../../packaging/windows/glance.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../packaging/icons/glance.ico")
        .set_manifest_file("../../packaging/windows/glance.manifest")
        .set("FileDescription", "Glance")
        .set("ProductName", "Glance")
        .set("InternalName", "glance")
        .set("OriginalFilename", "glance.exe")
        .set("LegalCopyright", "Glance developers");
    if let Err(e) = res.compile() {
        // A missing resource compiler must not break the build: the program works without.
        println!("cargo:warning=Windows resources not embedded: {e}");
    }
}
