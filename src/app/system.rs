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

/// Paints the title bar dark or light, as the appearance is: Windows otherwise follows the system, whatever the
/// app wears.
pub fn title_bar(window: &gpui::Window, dark: bool) {
    #[cfg(windows)]
    {
        use windows::{
            Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
            core::BOOL,
        };
        let Some(hwnd) = hwnd(window) else { return };
        let dark = BOOL::from(dark);
        // SAFETY: the handle is this window's, open while `window` is borrowed, and the attribute is the BOOL its
        // size says.
        let painted = unsafe {
            DwmSetWindowAttribute(
                hwnd,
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

/// Keeps a window above every other program's, or lets it go back among them.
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
    #[cfg(not(windows))]
    {
        let _ = (window, on_top);
        anyhow::bail!("keeping a window on top is only done on Windows")
    }
}

/// Makes the whole window see-through, composited as one picture, and when `through`, lets clicks on it fall to
/// the window below.
pub fn set_layering(window: &gpui::Window, opacity: f32, through: bool) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use anyhow::Context as _;
        use windows::Win32::{
            Foundation::COLORREF,
            UI::WindowsAndMessaging::{
                GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW,
                WS_EX_LAYERED, WS_EX_TRANSPARENT,
            },
        };
        let hwnd = hwnd(window).context("the window has no handle")?;
        let layered = opacity < 1. || through;
        let (layer, transparent) = (WS_EX_LAYERED.0 as isize, WS_EX_TRANSPARENT.0 as isize);
        // SAFETY: the handle is this window's, open while `window` is borrowed; only its extended style and its
        // alpha change.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let mut wanted = style & !(layer | transparent);
            if layered {
                wanted |= layer;
            }
            if through {
                wanted |= transparent;
            }
            if wanted != style {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
            }
            if layered {
                let alpha = (opacity.clamp(0., 1.) * 255.).round() as u8;
                SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA)
                    .context("Windows wouldn't make the window see-through")?;
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (window, opacity, through);
        anyhow::bail!("see-through windows are only made on Windows")
    }
}

/// Library paths mix separators (`files\<id>/<name>`); Explorer only understands backslashes.
pub fn native(path: &Path) -> PathBuf {
    path.components().collect()
}
