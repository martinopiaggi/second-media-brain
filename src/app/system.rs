use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

/// Opens a file or folder in the app the system picks for it.
pub fn open(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        Command::new("explorer").arg(native(path)).creation_flags(NO_WINDOW).spawn().map(drop)
    }
    #[cfg(not(windows))]
    {
        Command::new("xdg-open").arg(path).spawn().map(drop)
    }
}

/// Opens the folder holding the file, with the file selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", native(path).display()))
            .creation_flags(NO_WINDOW)
            .spawn()
            .map(drop)
    }
    #[cfg(not(windows))]
    {
        Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn().map(drop)
    }
}

/// Only web addresses: a link in a library must not be able to run a program.
pub fn open_url(url: &str) -> io::Result<()> {
    if !is_web(url) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a web address"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).creation_flags(NO_WINDOW).spawn().map(drop)
    }
    #[cfg(not(windows))]
    {
        Command::new("xdg-open").arg(url).spawn().map(drop)
    }
}

pub fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// A message box, for what must be said when there is no window to say it in.
pub fn alert(message: &str) {
    #[cfg(windows)]
    // SAFETY: MessageBoxW only reads the two strings, which outlive the call.
    unsafe {
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::{HSTRING, w},
        };
        MessageBoxW(None, &HSTRING::from(message), w!("Abacus"), MB_OK | MB_ICONERROR);
    }
    #[cfg(not(windows))]
    eprintln!("{message}");
}

/// Paints the title bar dark or light, as the appearance is: Windows otherwise follows the system, whatever the
/// app wears.
pub fn title_bar(window: &gpui::Window, dark: bool) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::{
            Win32::{
                Foundation::HWND,
                Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
            },
            core::BOOL,
        };
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
        let dark = BOOL::from(dark);
        // SAFETY: the handle is this window's, open while `window` is borrowed, and the attribute is the BOOL its
        // size says.
        let painted = unsafe {
            DwmSetWindowAttribute(
                HWND(handle.hwnd.get() as *mut _),
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                size_of::<BOOL>() as u32,
            )
        };
        // Only the colour of the title bar is at stake: the system's stays.
        drop(painted);
    }
    #[cfg(not(windows))]
    let _ = (window, dark);
}

/// Library paths mix separators (`files\<id>/<name>`); Explorer only understands backslashes.
pub fn native(path: &Path) -> PathBuf {
    path.components().collect()
}
