use gpui::{
    Context, Entity, FontWeight, MouseButton, ScrollHandle, Subscription, WeakEntity, Window, div, prelude::*, px,
};

use super::{
    Gallery,
    input::{InputEvent, TextInput},
    theme::*,
};

impl Gallery {
    pub(super) fn show_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let gallery = cx.entity().downgrade();
        self.dialog = Some(cx.new(|cx| Shortcuts::new(gallery, window, cx)).into());
        cx.notify();
    }
}

struct Shortcuts {
    gallery: WeakEntity<Gallery>,
    search: Entity<TextInput>,
    scroll: ScrollHandle,
    _events: Subscription,
}

impl Shortcuts {
    fn new(gallery: WeakEntity<Gallery>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::search("Search by key or action", window, cx));
        search.update(cx, |field, cx| field.focus(window, cx));
        let events = cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
            InputEvent::Edited => {
                this.scroll.set_offset(Default::default());
                cx.notify();
            }
            InputEvent::Cancelled => this.close(window, cx),
            _ => {}
        });
        Self { gallery, search, scroll: ScrollHandle::new(), _events: events }
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.gallery.update(cx, |gallery, cx| {
            gallery.dismiss(cx);
            window.focus(&gallery.focus, cx);
        });
    }
}

fn matching(query: &str) -> Vec<(&'static str, &'static str)> {
    let query = query.to_lowercase().replace('−', "-").replace("command", "ctrl").replace("cmd", "ctrl");
    SHORTCUTS
        .iter()
        .copied()
        .filter(|(keys, what)| {
            let keys = keys.to_lowercase().replace('−', "-");
            let what = what.to_lowercase();
            query.split_whitespace().all(|word| {
                if word.len() == 1 && word.as_bytes()[0].is_ascii_alphanumeric() {
                    keys.split(|c: char| !c.is_alphanumeric()).any(|key| key == word)
                } else {
                    keys.contains(word) || what.contains(word)
                }
            })
        })
        .collect()
}

impl Render for Shortcuts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = matching(self.search.read(cx).text());
        dialog(620.)
            .id("shortcuts")
            .max_w(gpui::relative(0.95))
            .h(px(620.))
            .max_h(gpui::relative(0.9))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Keyboard and mouse"))
                    .child(tool(
                        "close-shortcuts",
                        Icon::Close,
                        "Close   Esc",
                        false,
                        cx.listener(|this, _, window, cx| this.close(window, cx)),
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "shortcut-search".into())
                    .flex_shrink_0()
                    .corner(10.)
                    .bg(paint(RAISED))
                    .border_1()
                    .border_color(fade(ACCENT, 0.85))
                    .child(self.search.clone()),
            )
            .child(
                div()
                    .id("shortcut-results")
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(rows.is_empty(), |list| {
                        list.child(
                            div()
                                .debug_selector(|| "no-shortcuts".into())
                                .text_color(paint(DIM))
                                .child("No matching shortcuts"),
                        )
                    })
                    .children(rows.into_iter().map(|(keys, what)| {
                        div()
                            .debug_selector(move || format!("shortcut-{keys}"))
                            .flex()
                            .flex_row()
                            .gap(px(12.))
                            .flex_shrink_0()
                            .text_size(px(13.))
                            .child(
                                div()
                                    .w(gpui::relative(0.36))
                                    .flex_shrink_0()
                                    .text_color(paint(ACCENT_TEXT))
                                    .child(keys),
                            )
                            .child(div().flex_1().min_w_0().text_color(paint(TEXT)).child(what))
                    })),
            )
    }
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("?", "Search keyboard and mouse shortcuts"),
    ("Ctrl++ or Ctrl+=, Ctrl+−, Ctrl+0", "Zoom in, out or reset in Grid, Waterfall and Justified"),
    ("Ctrl+scroll, pinch", "Zoom with the mouse wheel or trackpad in any view"),
    ("+ or =, −", "Zoom in or out in any view"),
    ("Space, double-click", "Preview the item; Space again closes it"),
    ("Drag, scroll, double-click", "Pan, zoom at the pointer or toggle zoom in preview"),
    ("+ / −, F, Ctrl+0", "In preview: zoom, fit and center, or show at 100%"),
    ("K or a click, M", "In the preview of a video: play and pause, mute"),
    ("Enter", "Open with the default app"),
    ("Arrow keys", "Move between items; in the preview, the next one"),
    ("Page Up, Page Down, Home, End", "Scroll the grid"),
    ("Click, Ctrl+click, Shift+click", "Select one, add one, select a range"),
    ("Drag on empty space", "Select everything the box touches"),
    ("Ctrl+A, Esc", "Select all; close, or clear the selection"),
    ("1, 2, 3, 4, 5, 0", "Rate with stars or clear the rating"),
    ("Ctrl+Z", "Undo typing, a library edit or a board change"),
    ("Ctrl+Shift+Z or Ctrl+Y", "Redo the last undone change"),
    ("Delete", "In the gallery: move to trash; in Trash: confirm permanent deletion"),
    ("Click a tag / ×", "Search its branch / remove only that tag from selected items"),
    ("Ctrl+C", "Copy the file paths"),
    ("Ctrl+E", "Export contact sheets with or without original paths"),
    ("Ctrl+R", "Reload library metadata from disk"),
    ("/ or Ctrl+F", "Search: #tag for a prefix, #tag/ for a branch, #=tag for exact"),
    ("Alt+R in search", "Toggle regular expressions, e.g. ^sketch.*[0-9]$"),
    ("Ctrl+B", "Show or hide the sidebar"),
    ("I", "Show or hide details for the selection, folder or trash"),
    ("Ctrl+O", "Import files"),
    ("Ctrl+V", "Paste media, files or links"),
    ("[ and ]", "Tile size, or background opacity on a floating board"),
    ("B", "A board of the selection, or of the folder"),
    ("Shift+B", "The board in a window that floats over other apps, as a reference"),
    ("Right-drag or middle-drag", "Pan the board from anywhere; scroll to zoom at the pointer"),
    ("V, M, H, Z", "Board tools: select and move, marquee, hand, zoom"),
    ("Shift / Ctrl + marquee", "Add to or subtract from the selection"),
    ("Drag a selected corner", "Resize the image; hold Shift to keep its proportions"),
    ("F, Home, Ctrl+0", "On a board: frame the selection, fit all or zoom to 100%"),
    ("G, Alt-drag", "Toggle grid snapping or bypass it for one drag"),
    ("Arrows, Shift+arrows", "Nudge selected images by 1 or 10 board units"),
    ("Esc", "Cancel a board drag or close the board"),
    ("Delete / Shift+Delete", "On a board: remove from board only / move to trash"),
    ("T, Ctrl+Shift+T", "Pin a floating board or toggle click-through"),
    ("Ctrl+W", "Close the floating board"),
    ("Right-click", "Everything that can be done to what is under the pointer"),
    ("Drag tiles", "Onto a folder, a tag or the trash; or out to another app"),
    ("Drag a folder", "Onto another to nest it, onto Folders for the top level"),
    ("Double-click a folder", "Rename it"),
    ("\u{25b8} beside a folder", "Show or hide its subfolders"),
    ("Drop files on the window", "Import them, into the open folder"),
];
