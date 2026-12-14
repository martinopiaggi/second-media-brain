//! Embeds the app icon and version information into the Windows executable.
//!
//! GPUI takes the window and taskbar icon from the executable's icon resource with ID 1, which is what `set_icon`
//! writes. The version fields feed the file's Properties dialog and the lists of apps Windows shows.

const ICON: &str = "assets/icons/second-media-brain.ico";

fn main() {
    println!("cargo::rerun-if-changed={ICON}");
    // Cargo runs build scripts on the host, so the target has to come from the environment.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        embed_windows_resources();
    }
}

#[cfg(windows)]
fn embed_windows_resources() {
    if let Err(err) = winresource::WindowsResource::new()
        .set_icon(ICON)
        .set("ProductName", "Second Media Brain")
        .set("FileDescription", "Second Media Brain")
        .set("OriginalFilename", "second-media-brain.exe")
        .compile()
    {
        panic!("embedding the Windows icon and version information: {err}");
    }
}

#[cfg(not(windows))]
fn embed_windows_resources() {
    println!("cargo::warning=building for Windows from another OS: the icon and version information are not embedded");
}
