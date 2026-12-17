use std::ffi::c_void;

use gpui::{AnyWindowHandle, App, KeyBinding, Menu, MenuItem, Window, actions};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use second_media_brain::appearance::Scheme;

unsafe extern "C" {
    fn smb_board_window(view: *mut c_void, pin: i32, through: i32) -> bool;
    fn smb_title_bar(view: *mut c_void, dark: i32);
    fn smb_close_window(view: *mut c_void);
}

// GPUI owns the NSView for the duration of the window borrow on the UI thread.
fn view(window: &Window) -> Option<*mut c_void> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(view) = handle.as_raw() else { return None };
    Some(view.ns_view.as_ptr())
}

pub(super) fn board_window(window: &Window, pin: Option<bool>, through: Option<bool>) -> anyhow::Result<()> {
    let view = view(window).ok_or_else(|| anyhow::anyhow!("No AppKit view for this board"))?;
    let ok = unsafe { smb_board_window(view, pin.map_or(-1, i32::from), through.map_or(-1, i32::from)) };
    anyhow::ensure!(ok, "No window for this board");
    Ok(())
}

pub fn title_bar(window: &Window, scheme: Scheme) {
    if let Some(view) = view(window) {
        let dark = match scheme {
            Scheme::Light => 0,
            Scheme::Dark => 1,
            Scheme::System => -1,
        };
        unsafe { smb_title_bar(view, dark) };
    }
}

fn close(handle: AnyWindowHandle, cx: &mut App) {
    // A keyboard shortcut already borrows the active window during action dispatch.
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, _| {
            if let Some(view) = view(window) {
                unsafe { smb_close_window(view) };
            }
        });
    });
}

actions!(second_media_brain, [Hide, Close, Quit]);

pub fn mac_menu(cx: &mut App, main: AnyWindowHandle) {
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &Close, cx| {
        if let Some(active) = cx.active_window() {
            close(active, cx);
        }
    });
    // Closing the gallery first lets it save the camera and floating boards before quitting.
    cx.on_action(move |_: &Quit, cx| close(main, cx));
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-w", Close, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    cx.set_menus([
        Menu::new("Second Media Brain").items([
            MenuItem::action("Hide Second Media Brain", Hide),
            MenuItem::separator(),
            MenuItem::action("Quit Second Media Brain", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("Close Window", Close)]),
    ]);
}
