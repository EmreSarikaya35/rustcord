//! Puts the app icon inside rustcord.exe, so Windows shows it on the file,
//! the window and the taskbar. Does nothing for other systems.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/windows/rustcord.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../../assets/windows/rustcord.ico");
        resource.set("ProductName", "rustcord");
        resource.set("FileDescription", "rustcord");
        if let Err(error) = resource.compile() {
            // An exe without an icon is better than no exe.
            println!("cargo:warning=could not embed the icon: {error}");
        }
    }
}
