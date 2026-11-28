use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, ElementId, FontWeight, Hsla, SharedString, Stateful, Window, div, prelude::*, px, rgb,
};

pub const BG: u32 = 0x121316;
pub const PANEL: u32 = 0x18191d;
/// Fields, buttons and empty tiles.
pub const RAISED: u32 = 0x1f2025;
pub const HOVER: u32 = 0x26272d;
pub const BORDER: u32 = 0x2a2b31;
pub const TEXT: u32 = 0xececef;
pub const DIM: u32 = 0xa1a3ab;
pub const FAINT: u32 = 0x6c6e77;
pub const ACCENT: u32 = 0x5b8cff;
pub const ACTIVE: u32 = 0x1e2a47;
pub const DANGER: u32 = 0xf05252;
pub const DANGER_SOFT: u32 = 0x3a1d1f;
pub const STAR: u32 = 0xf5c542;

pub type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px(px(9.))
        .py(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_sm()
        .whitespace_nowrap()
        .bg(rgb(if on { ACTIVE } else { RAISED }))
        .border_1()
        .border_color(rgb(if on { ACCENT } else { BORDER }))
        .hover(|style| style.bg(rgb(HOVER)))
        .child(label.into())
        .on_click(click)
}

pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(id, label, false, click).text_color(rgb(DANGER)).hover(|style| style.bg(rgb(DANGER_SOFT)))
}

/// A button that opens a list of choices; the caret says so.
pub fn dropdown(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    lit: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    button(id, format!("{label}  \u{25be}"), false, click).when(lit, |button| button.border_color(rgb(ACCENT)))
}

/// Every option side by side, the current one lit.
pub fn segmented(id: &'static str, options: Vec<(&'static str, bool, Click)>) -> Div {
    let last = options.len().saturating_sub(1);
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(BORDER))
        .overflow_hidden()
        .children(options.into_iter().enumerate().map(move |(index, (label, on, click))| {
            div()
                .id((id, index))
                .px(px(10.))
                .py(px(4.))
                .text_sm()
                .cursor_pointer()
                .when(index < last, |segment| segment.border_r_1().border_color(rgb(BORDER)))
                .bg(rgb(if on { ACTIVE } else { RAISED }))
                .text_color(rgb(if on { TEXT } else { DIM }))
                .when(!on, |segment| segment.hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT))))
                .child(label)
                .on_click(click)
        }))
}

pub fn checkbox(
    id: impl Into<ElementId>,
    label: &'static str,
    on: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .px(px(6.))
        .py(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_sm()
        .hover(|style| style.bg(rgb(HOVER)))
        .child(
            div()
                .size(px(14.))
                .rounded(px(3.))
                .border_1()
                .border_color(rgb(if on { ACCENT } else { FAINT }))
                .bg(rgb(if on { ACCENT } else { RAISED }))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .child(if on { "\u{2713}" } else { "" }),
        )
        .child(label)
        .on_click(click)
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .pt(px(12.))
        .pb(px(4.))
        .px(px(8.))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(FAINT))
        .child(text.into())
}

pub fn label_value(label: &'static str, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .justify_between()
        .gap(px(12.))
        .text_xs()
        .child(div().flex_shrink_0().text_color(rgb(DIM)).child(label))
        .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(value.into()))
}

pub fn stars(id: &'static str, rating: u8, click: impl Fn(&u8, &mut Window, &mut App) + 'static) -> Div {
    let click = Rc::new(click);
    div().flex().flex_row().gap(px(2.)).children((1..=5u8).map(move |star| {
        let click = click.clone();
        let lit: Hsla = if star <= rating { rgb(STAR).into() } else { rgb(FAINT).into() };
        div()
            .id((id, star as usize))
            .px(px(2.))
            .cursor_pointer()
            .text_color(lit)
            .hover(|style| style.text_color(rgb(STAR)))
            .child("\u{2605}")
            .on_click(move |_, window, cx| click(&star, window, cx))
    }))
}

/// A modal panel over a dimmed window.
pub fn scrim(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .occlude()
        .bg(gpui::rgba(0x000000aa))
        .flex()
        .items_center()
        .justify_center()
}

pub fn dialog(width: f32) -> Div {
    div()
        .w(px(width))
        .p(px(20.))
        .rounded(px(12.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(12.))
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

pub fn day(millis: i64) -> String {
    abacus_core::Millis(millis).to_iso().map(|iso| iso.chars().take(10).collect()).unwrap_or_default()
}

/// `1:05`, or `1:02:05` past the hour.
pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.).round() as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

pub fn plural(count: usize) -> String {
    if count == 1 { "1 item".into() } else { format!("{count} items") }
}

/// `#rrggbb` as a number GPUI's `rgb` takes.
pub fn hex(color: &str) -> Option<u32> {
    let digits = color.strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_the_way_people_write_them() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(clock(65.4), "1:05");
        assert_eq!(clock(3725.), "1:02:05");
        assert_eq!(plural(1), "1 item");
        assert_eq!(hex("#5b8cff"), Some(0x5b8cff));
        assert_eq!(hex("red"), None);
    }
}
