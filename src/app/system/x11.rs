//! X11 and XWayland. Stacking is a window-manager request; input is a separate shape on the X server.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::protocol::{
    shape::{self, SK, SO},
    xproto::{ClientMessageEvent, ClipOrdering, ConnectionExt, EventMask},
};

fn xid(window: &gpui::Window) -> anyhow::Result<u32> {
    match HasWindowHandle::window_handle(window)?.as_raw() {
        RawWindowHandle::Xcb(handle) => Ok(handle.window.get()),
        RawWindowHandle::Xlib(handle) => Ok(handle.window.try_into()?),
        _ => anyhow::bail!("Not an X11 window"),
    }
}

pub(super) fn keep_on_top(window: &gpui::Window, on_top: bool) -> anyhow::Result<()> {
    let id = xid(window)?;
    let (connection, _) = x11rb::connect(None)?;
    let root = connection.get_geometry(id)?.reply()?.root;
    let state = connection.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
    let above = connection.intern_atom(false, b"_NET_WM_STATE_ABOVE")?.reply()?.atom;
    // EWMH: add (1) or remove (0) ABOVE, source = application (1). Leave other states alone.
    let message = ClientMessageEvent::new(32, id, state, [u32::from(on_top), above, 0, 1, 0]);
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    connection.send_event(false, root, mask, message)?.check()?;
    Ok(())
}

pub(super) fn click_through(window: &gpui::Window, through: bool) -> anyhow::Result<()> {
    let id = xid(window)?;
    let (connection, _) = x11rb::connect(None)?;
    if through {
        shape::rectangles(&connection, SO::SET, SK::INPUT, ClipOrdering::UNSORTED, id, 0, 0, &[])?.check()?;
    } else {
        // Reset to the default shape so the clickable area follows future resizes.
        shape::mask(&connection, SO::SET, SK::INPUT, id, 0, 0, x11rb::NONE)?.check()?;
    }
    Ok(())
}
