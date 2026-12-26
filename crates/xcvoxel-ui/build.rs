//! Icon and details of the program file on Windows.

fn main() {
    const ICON: &str = "../../packaging/icons/xcvoxel.ico";
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    // The script itself can run on another system than the program.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        winresource::WindowsResource::new()
            // GPUI uses the icon with this number for the window.
            .set_icon_with_id(ICON, "1")
            .set("ProductName", "XCVoxel")
            .set("FileDescription", "XCVoxel")
            .set("LegalCopyright", "GPL-3.0-only")
            .compile()
            .expect("the resource compiler of the Windows SDK is needed");
    }
}
