//! Small, single-colour strokes. GPUI caches the raster by SVG data and scale; the executable needs no icon font.
use gpui::{Svg, prelude::*, px, svg};

use super::{Tone, paint};

macro_rules! icons {
    ($($name:ident: $path:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub enum Icon { $($name),+ }

        impl Icon {
            fn data(self) -> &'static [u8] {
                match self {
                    $(Self::$name => concat!(
                        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" d=""#,
                        $path, r#""/></svg>"#
                    ).as_bytes()),+
                }
            }
        }
    };
}

icons! {
    Images: "M4 16V5q0-2 2-2h14q2 0 2 2v10q0 2-2 2H6q-2 0-2-2 M4 14l4-4 4 4 5-6 5 5 M10 7h.5 M2 8v10q0 3 3 3h12",
    Inbox: "M2 13l4-9h12l4 9v5q0 2-2 2H4q-2 0-2-2z M2 13h6l2 3h4l2-3h6",
    Tag: "M3 11V4q0-1 1-1h7l10 10-8 8z M7 7h.5 M3 21L21 3",
    Trash: "M3 6h18 M9 5V3h6v2 M5 6l1 14q0 1 2 1h8q2 0 2-1l1-14 M10 10v7 M14 10v7",
    Folder: "M2.5 6q0-2 2-2H10l2.5 3h7q2 0 2 2v9q0 2-2 2h-15q-2 0-2-2z M3 10h18",
    Hash: "M10 3L6 21 M18 3l-4 18 M4 9h17 M3 15h17",
    Search: "M18 10.5a7.5 7.5 0 1 0-15 0 7.5 7.5 0 0 0 15 0 M16 16l5 5",
    Down: "M6 9l6 6 6-6",
    Right: "M9 6l6 6-6 6",
    Left: "M15 6l-6 6 6 6",
    Close: "M6 6l12 12 M18 6L6 18",
    Plus: "M5 12h14 M12 5v14",
    Minus: "M5 12h14",
    Check: "M4 12l5 5L20 6",
    Sidebar: "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2 M9 4v16",
    Details: "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2 M15 4v16",
    Sort: "M7 4v16 M3 8l4-4 4 4 M17 4v16 M13 16l4 4 4-4",
    Filter: "M3 6h18 M6 12h12 M9 18h6",
    Waterfall: "M4 4h6v9H4z M14 4h6v5h-6z M4 17h6v3H4z M14 13h6v7h-6z",
    Justified: "M4 4h9v6H4z M17 4h3v6h-3z M4 14h5v6H4z M13 14h7v6h-7z",
    Grid: "M4 4h6v6H4z M14 4h6v6h-6z M4 14h6v6H4z M14 14h6v6h-6z",
    Captions: "M4 4h16v10H4z M4 19h12",
    Regex: "M5 18h.1 M4 17h2v2H4z M14.5 4v13 M9 7l11 7 M9 14l11-7",
    Float: "M8 5H5q-2 0-2 2v12q0 2 2 2h12q2 0 2-2v-3 M12 3h9v9h-9z M7 17l5-5",
    Dock: "M3 5h18v14H3z M9 5v14 M12 12h6 M15 9l-3 3 3 3",
    Pin: "M14 3l7 7-3 1-4 4-1 5-9-9 5-1 4-4z M8 16l-5 5",
    Opacity: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0 M12 3v18 M15 5v14 M18 7v10",
    External: "M13 4h7v7 M20 4L10 14 M10 5H5q-1 0-1 2v12q0 1 2 1h12q1 0 1-1v-5",
    Copy: "M9 8h10q2 0 2 2v9q0 2-2 2h-9q-2 0-2-2v-9q0-2 1-2 M4 16q-1 0-1-2V5q0-2 2-2h9q2 0 2 2",
    Link: "M10 14l4-4 M8 10l-3 3a4.25 4.25 0 0 0 6 6l3-3 M16 14l3-3a4.25 4.25 0 0 0-6-6l-3 3",
    Play: "M6 4l14 8-14 8z",
    Pause: "M7 4h3v16H7z M14 4h3v16h-3z",
    Sound: "M3 9h4l5-5v16l-5-5H3z M15 8q4 4 0 8 M18 5q7 7 0 14",
    Muted: "M3 9h4l5-5v16l-5-5H3z M16 10l5 5 M16 15l5-5",
    Pointer: "M5 3l15 10-7 1-3 7z",
    Marquee: "M3 7V4h4 M10 4h4 M17 4h4v3 M21 10v4 M21 17v3h-4 M14 20h-4 M7 20H3v-3 M3 14v-4",
    Hand: "M6.5 13V6a1.7 1.7 0 0 1 3.4 0v5 M9.9 6V3.8a1.7 1.7 0 0 1 3.4 0V11 M13.3 6a1.7 1.7 0 0 1 3.4 0v5.5 M16.7 8.5a1.7 1.7 0 0 1 3.4 0V15a7 7 0 0 1-7 7h-1q-3.7 0-5.8-3.2L2.5 13Q1 9.5 4 10.3L6.5 13",
    Zoom: "M17 10a7 7 0 1 0-14 0 7 7 0 1 0 14 0 M15 15l6 6 M7 10h6 M10 7v6",
    Magnet: "M4 4h5v9a3 3 0 0 0 6 0V4h5v9a8 8 0 0 1-16 0z M4 8h5 M15 8h5",
    Fit: "M3 9V3h6 M15 3h6v6 M21 15v6h-6 M9 21H3v-6 M3 3l6 6 M21 3l-6 6 M3 21l6-6 M21 21l-6-6",
    Frame: "M3 9V4h5 M16 4h5v5 M21 15v5h-5 M8 20H3v-5 M8 9h8v6H8z",
    Undo: "M9 5l-6 6 6 6 M3 11h11q7 0 7 8",
    Redo: "M15 5l6 6-6 6 M21 11H10q-7 0-7 8",
    Board: "M3 4h8v9H3z M15 6h6v6h-6z M9 17h11v4H9z",
    Settings: "M3 6h3 M10 6h11 M3 12h11 M18 12h3 M3 18h4 M11 18h10 M10 6a2 2 0 1 0-4 0 2 2 0 0 0 4 0 M18 12a2 2 0 1 0-4 0 2 2 0 0 0 4 0 M11 18a2 2 0 1 0-4 0 2 2 0 0 0 4 0",
    Keyboard: "M4 5h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V7q0-2 2-2 M6 9h.1 M10 9h.1 M14 9h.1 M18 9h.1 M6 12h.1 M10 12h.1 M14 12h.1 M18 12h.1 M8 15h8",
}

pub fn icon(symbol: Icon, size: f32, tone: Tone) -> Svg {
    svg().data(symbol.data()).size(px(size)).flex_shrink_0().text_color(paint(tone))
}
