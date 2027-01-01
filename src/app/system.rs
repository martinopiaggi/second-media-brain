use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(any(windows, test))]
mod windows_path;
#[cfg(windows)]
pub(super) use windows_path::for_shell;

#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "macos")]
const OPENER: &str = "/usr/bin/open";
#[cfg(not(any(windows, target_os = "macos")))]
const OPENER: &str = "xdg-open";

/// Opens a file or folder in the app the system picks for it.
pub fn open(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        Command::new("explorer").arg(native(path)).creation_flags(NO_WINDOW).spawn().map(drop)
    }
    #[cfg(not(windows))]
    {
        Command::new(OPENER).arg(path).spawn().map(drop)
    }
}

/// Opens the folder holding the file, with the file selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut select = std::ffi::OsString::from("/select,\"");
        select.push(for_shell(path));
        select.push("\"");
        Command::new("explorer").raw_arg(select).creation_flags(NO_WINDOW).spawn().map(drop)
    }
    #[cfg(target_os = "macos")]
    {
        Command::new(OPENER).args(["-R", "--"]).arg(path).spawn().map(drop)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Command::new(OPENER).arg(path.parent().unwrap_or(path)).spawn().map(drop)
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
        Command::new(OPENER).arg(url).spawn().map(drop)
    }
}

pub fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// A message box, for what must be said when there is no window to say it in.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn alert(message: &str) {
    #[cfg(windows)]
    // SAFETY: MessageBoxW only reads the two strings, which outlive the call.
    unsafe {
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::{HSTRING, w},
        };
        MessageBoxW(None, &HSTRING::from(message), w!("Second Media Brain"), MB_OK | MB_ICONERROR);
    }
    #[cfg(not(windows))]
    eprintln!("{message}");
}

/// The system's handle of a window, open while `window` is borrowed.
#[cfg(windows)]
fn hwnd(window: &gpui::Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return None };
    Some(windows::Win32::Foundation::HWND(handle.hwnd.get() as *mut _))
}

#[cfg(windows)]
pub fn title_bar(window: &gpui::Window, dark: bool, background: Option<gpui::Rgba>) {
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
    };
    let Some(hwnd) = hwnd(window) else { return };
    let set = |attribute, value: u32| {
        // SAFETY: the window is borrowed and both attributes (BOOL and COLORREF) are 32-bit values.
        // Older Windows versions keep their defaults for unsupported attributes.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, attribute, (&raw const value).cast(), size_of::<u32>() as u32) };
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark));

    // Acrylic can leave white buttons on a white title bar. A solid caption lets Windows choose contrasting glyphs.
    let caption = background.map_or(DWMWA_COLOR_DEFAULT, |rgba| {
        let [r, g, b, _] = u32::from(rgba).to_be_bytes();
        u32::from_le_bytes([r, g, b, 0])
    });
    set(DWMWA_CAPTION_COLOR, caption);
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod x11;

#[cfg(target_os = "macos")]
pub mod macos;

/// Stacking for ordinary desktop windows. Wayland uses a layer surface instead.
pub fn keep_on_top(window: &gpui::Window, on_top: bool) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use anyhow::Context as _;
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        };
        let hwnd = hwnd(window).context("the window has no handle")?;
        let place = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: the handle is this window's, open while `window` is borrowed; only its place in the stack changes.
        unsafe { SetWindowPos(hwnd, Some(place), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }
            .context("Windows wouldn't change the window's place among the others")
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        x11::keep_on_top(window, on_top)
    }
    #[cfg(target_os = "macos")]
    {
        macos::board_window(window, Some(on_top), None)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (window, on_top);
        anyhow::bail!("Use the desktop's window menu to pin this board")
    }
}

/// Changes hit testing, not the opacity of the surface GPUI composites.
pub fn click_through(window: &gpui::Window, through: bool) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use anyhow::Context as _;
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongW, SetWindowLongW, WS_EX_LAYERED, WS_EX_TRANSPARENT,
        };
        let hwnd = hwnd(window).context("the window has no handle")?;
        // A layered window with WS_EX_TRANSPARENT passes clicks across process boundaries.
        // Leave the per-pixel alpha to GPUI's DirectComposition surface.
        // GWL_EXSTYLE is a 32-bit field on both Win32 and Win64, not a pointer.
        let flags = (WS_EX_LAYERED | WS_EX_TRANSPARENT).0 as i32;
        // SAFETY: the handle belongs to the borrowed window. Only its extended styles change.
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            let wanted = if through { style | flags } else { style & !flags };
            if wanted != style {
                SetWindowLongW(hwnd, GWL_EXSTYLE, wanted);
                anyhow::ensure!(
                    GetWindowLongW(hwnd, GWL_EXSTYLE) & flags == wanted & flags,
                    "Windows wouldn't change click-through"
                );
            }
        }
        Ok(())
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        x11::click_through(window, through)
    }
    #[cfg(target_os = "macos")]
    {
        macos::board_window(window, None, Some(through))
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (window, through);
        anyhow::bail!("This desktop doesn't support click-through")
    }
}

/// Library paths mix separators (`files\<id>/<name>`); Explorer only understands backslashes.
pub fn native(path: &Path) -> PathBuf {
    path.components().collect()
}
