//! Embeds the app icon and version information into the Windows executable.
//!
//! GPUI takes the window and taskbar icon from the executable's icon resource with ID 1, which is what `set_icon`
//! writes. The version fields feed the file's Properties dialog and the lists of apps Windows shows.

const ICON: &str = "assets/icons/second-media-brain.ico";

fn main() {
    println!("cargo::rerun-if-changed={ICON}");
    println!("cargo::rustc-check-cfg=cfg(has_mpv)");
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo::rerun-if-changed=src/video/macos.m");
        println!("cargo::rerun-if-changed=src/app/system/macos.m");
        cc::Build::new().files(["src/video/macos.m", "src/app/system/macos.m"]).flag("-fobjc-arc").compile("smb_macos");
        for framework in ["AppKit", "AVFoundation", "CoreMedia", "CoreVideo", "ImageIO", "Accelerate"] {
            println!("cargo::rustc-link-lib=framework={framework}");
        }
    }
    #[cfg(target_os = "linux")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo::rerun-if-changed=src/video/mpv.c");
        if std::process::Command::new("pkg-config").args(["--exists", "mpv"]).status().is_ok_and(|s| s.success()) {
            cc::Build::new().file("src/video/mpv.c").compile("smb_mpv");
            println!("cargo::rustc-link-lib=mpv");
            println!("cargo::rustc-cfg=has_mpv");
        } else {
            println!("cargo::warning=Install libmpv development files and pkg-config to enable video playback");
        }
    }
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
