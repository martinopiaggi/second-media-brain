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
        for name in ["PKG_CONFIG_PATH", "PKG_CONFIG_LIBDIR"] {
            println!("cargo::rerun-if-env-changed={name}");
        }
        if pkg_config(&["--exists", "mpv"]).is_some() {
            if let Some(dir) = pkg_config(&["--variable=pcfiledir", "mpv"]) {
                println!("cargo::rerun-if-changed={dir}/mpv.pc");
            }
            cc::Build::new().file("src/video/mpv.c").compile("smb_mpv");
            println!("cargo::rustc-link-lib=mpv");
            println!("cargo::rustc-cfg=has_mpv");
        } else {
            println!("cargo::warning=Install libmpv development files and pkg-config to enable video playback");
            watch_for_mpv();
        }
    }
    // Cargo runs build scripts on the host, so the target has to come from the environment.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        embed_windows_resources();
    }
}

/// What pkg-config prints for `args`, or None when it is missing or fails.
#[cfg(target_os = "linux")]
fn pkg_config(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("pkg-config").args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Cargo keeps the result of this script until a file it names changes, so a build without libmpv names the folders
/// where installing it adds `mpv.pc`.
#[cfg(target_os = "linux")]
fn watch_for_mpv() {
    let search = std::env::var("PKG_CONFIG_LIBDIR").ok().or_else(|| pkg_config(&["--variable=pc_path", "pkg-config"]));
    let extra = std::env::var("PKG_CONFIG_PATH").unwrap_or_default();
    let mut watched = false;
    for dir in search.iter().flat_map(|dirs| dirs.split(':')).chain(extra.split(':')) {
        if std::path::Path::new(dir).is_dir() {
            println!("cargo::rerun-if-changed={dir}");
            watched = true;
        }
    }
    if search.is_none() || !watched {
        // Without pkg-config the folders are unknown. Naming a file that doesn't exist runs the script on every build.
        println!("cargo::rerun-if-changed=mpv.pc-not-found");
    }
}

#[cfg(windows)]
fn embed_windows_resources() {
    println!("cargo::rerun-if-env-changed=BUILD_NUMBER");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(ICON)
        .set("ProductName", "Second Media Brain")
        .set("FileDescription", "Second Media Brain")
        .set("OriginalFilename", "second-media-brain.exe");
    // The packaging script sets BUILD_NUMBER, which ties the executable to the commit it was built from.
    if let Ok(build) = std::env::var("BUILD_NUMBER") {
        let build: u16 = build.parse().unwrap_or_else(|_| panic!("BUILD_NUMBER must be 0 to 65535, not {build:?}"));
        let part = |name: &str| std::env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap().parse::<u64>().unwrap();
        let (major, minor, patch) = (part("MAJOR"), part("MINOR"), part("PATCH"));
        resource.set("FileVersion", &format!("{major}.{minor}.{patch}.{build}")).set_version_info(
            winresource::VersionInfo::FILEVERSION,
            major << 48 | minor << 32 | patch << 16 | u64::from(build),
        );
    }
    if let Err(err) = resource.compile() {
        panic!("embedding the Windows icon and version information: {err}");
    }
}

#[cfg(not(windows))]
fn embed_windows_resources() {
    println!("cargo::warning=building for Windows from another OS: the icon and version information are not embedded");
}
