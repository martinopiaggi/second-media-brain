use gpui::{
    App, ClickEvent, Div, ElementId, FontWeight, Hsla, SharedString, Stateful, Window, div, prelude::*, px, rgb,
};

pub const BG: u32 = 0x0c0c0c;
pub const PANEL: u32 = 0x111111;
pub const FIELD: u32 = 0x161616;
pub const HOVER: u32 = 0x1e1e1e;
pub const BORDER: u32 = 0x242424;
pub const TEXT: u32 = 0xe8e8e8;
pub const DIM: u32 = 0x8a8a8a;
pub const FAINT: u32 = 0x5a5a5a;
pub const ACCENT: u32 = 0x3b82f6;
pub const ACTIVE: u32 = 0x1d2a44;
pub const DANGER: u32 = 0xef4444;
pub const STAR: u32 = 0xf5c542;

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(8.))
        .py(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_sm()
        .whitespace_nowrap()
        .bg(rgb(if on { ACTIVE } else { FIELD }))
        .border_1()
        .border_color(rgb(if on { ACCENT } else { BORDER }))
        .hover(|style| style.bg(rgb(HOVER)))
        .child(label.into())
        .on_click(click)
}

/// A button that opens a list of choices; the caret says so.
pub fn dropdown(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    button(id, format!("{label}  \u{25be}"), false, click)
}

/// Every option side by side, the current one lit: what clicking does is in plain sight.
pub fn segmented<F>(id: &'static str, options: Vec<(&'static str, bool, F)>) -> Div
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let last = options.len().saturating_sub(1);
    div()
        .flex()
        .flex_row()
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
                .bg(rgb(if on { ACTIVE } else { FIELD }))
                .text_color(rgb(if on { TEXT } else { DIM }))
                .when(!on, |segment| segment.hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT))))
                .child(label)
                .on_click(click)
        }))
}

/// An on/off setting shown as a box that is ticked or not.
pub fn checkbox_button(
    id: impl Into<ElementId>,
    label: &'static str,
    on: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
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
                .bg(rgb(if on { ACCENT } else { FIELD }))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(rgb(TEXT))
                .child(if on { "\u{2713}" } else { "" }),
        )
        .child(label)
        .on_click(click)
}

pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(id, label, false, click).text_color(rgb(DANGER))
}

/// A sidebar entry: a label, an optional count, indented by its depth in the folder tree.
pub fn side_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    depth: usize,
    on: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    dotted_row(id, label, count, depth, on, None, click)
}

/// A sidebar entry with a coloured dot before its label, as folders with a colour have.
pub fn dotted_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    depth: usize,
    on: bool,
    dot: Option<u32>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .pl(px(8. + depth as f32 * 14.))
        .pr(px(8.))
        .py(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_sm()
        .when(on, |row| row.bg(rgb(ACTIVE)))
        .when(!on, |row| row.hover(|style| style.bg(rgb(HOVER))))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .children(dot.map(|color| div().flex_shrink_0().size(px(8.)).rounded_full().bg(rgb(color))))
                .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label.into())),
        )
        .children(count.map(|count| div().flex_shrink_0().text_xs().text_color(rgb(DIM)).child(count.to_string())))
        .on_click(click)
}

/// A one-line text field. It shows a caret while it has the keyboard; typing is handled by the window's key handler.
pub fn text_box(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &str,
    editing: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let shown: SharedString = if editing {
        format!("{text}\u{258f}").into()
    } else if text.is_empty() {
        placeholder.to_string().into()
    } else {
        text.to_string().into()
    };
    let dim = !editing && text.is_empty();
    div()
        .id(id)
        .px(px(8.))
        .py(px(5.))
        .rounded(px(6.))
        .bg(rgb(FIELD))
        .border_1()
        .border_color(rgb(if editing { ACCENT } else { BORDER }))
        .cursor_text()
        .text_sm()
        .overflow_hidden()
        .when(dim, |field| field.text_color(rgb(FAINT)))
        .child(shown)
        .on_click(click)
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .pt(px(10.))
        .pb(px(2.))
        .px(px(8.))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(DIM))
        .child(text.into())
}

pub fn label_value(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_row()
        .justify_between()
        .gap(px(8.))
        .text_xs()
        .child(div().text_color(rgb(DIM)).child(label))
        .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(value))
}

pub fn stars(
    id: &'static str,
    rating: u8,
    click: impl Fn(&u8, &mut Window, &mut App) + 'static,
) -> Div {
    let click = std::rc::Rc::new(click);
    div().flex().flex_row().gap(px(2.)).children((1..=5u8).map(move |star| {
        let click = click.clone();
        let lit: Hsla = if star <= rating { rgb(STAR).into() } else { rgb(FAINT).into() };
        div()
            .id((id, star as usize))
            .px(px(2.))
            .cursor_pointer()
            .text_color(lit)
            .child("\u{2605}")
            .on_click(move |_, window, cx| click(&star, window, cx))
    }))
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

pub fn day(millis: i64) -> String {
    abacus_core::Millis(millis)
        .to_iso()
        .map(|iso| iso.chars().take(10).collect())
        .unwrap_or_default()
}
