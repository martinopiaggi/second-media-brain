mod icons;
pub use icons::{Icon, icon};

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, LazyLock},
};

use gpui::{
    AnyView, App, Background, ClickEvent, Context, Div, ElementId, FontWeight, Hsla, Rgba, SharedString, Stateful,
    Window, div, linear_color_stop, linear_gradient, prelude::*, px, rgb,
};
use second_media_brain::{
    appearance::{self, Accent, Appearance, Color},
    store::FOLDER_COLORS,
};

/// A part a colour plays. What it is painted with comes from the library's appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Bg,
    Panel,
    Raised,
    Hover,
    Border,
    Edge,
    Float,
    Text,
    Row,
    Dim,
    Faint,
    Accent,
    AccentText,
    Ink,
    Active,
    Danger,
    DangerSoft,
    Star,
    Stage,
    Scrim,
}

const TONES: usize = Tone::Scrim as usize + 1;

pub const BG: Tone = Tone::Bg;
pub const PANEL: Tone = Tone::Panel;
/// Fields, buttons and empty tiles.
pub const RAISED: Tone = Tone::Raised;
pub const HOVER: Tone = Tone::Hover;
pub const BORDER: Tone = Tone::Border;
pub const EDGE: Tone = Tone::Edge;
pub const FLOAT: Tone = Tone::Float;
pub const TEXT: Tone = Tone::Text;
/// Rows that aren't selected: a little softer than TEXT.
pub const ROW: Tone = Tone::Row;
pub const DIM: Tone = Tone::Dim;
pub const FAINT: Tone = Tone::Faint;
pub const ACCENT: Tone = Tone::Accent;
/// The accent as words on the surfaces: darker on light ones, so they keep their contrast.
pub const ACCENT_TEXT: Tone = Tone::AccentText;
/// Words and marks on the accent.
pub const INK: Tone = Tone::Ink;
/// What is selected or on: a wash of the accent.
pub const ACTIVE: Tone = Tone::Active;
pub const DANGER: Tone = Tone::Danger;
pub const DANGER_SOFT: Tone = Tone::DangerSoft;
pub const STAR: Tone = Tone::Star;
/// Behind a picture on its own: the viewer, boards.
pub const STAGE: Tone = Tone::Stage;
/// Over the window, behind a dialog.
pub const SCRIM: Tone = Tone::Scrim;

/// What the window wears: a colour for each tone, and its corners.
struct Worn {
    colors: [Hsla; TONES],
    squared: bool,
    dark: bool,
}

thread_local! {
    static WORN: RefCell<Worn> = RefCell::new(Worn::new(Appearance::default(), true));
}

impl Worn {
    fn new(appearance: Appearance, system_dark: bool) -> Worn {
        let dark = appearance.is_dark(system_dark);
        let palette = appearance.palette(dark);
        let accent = Accent::new(appearance.accent);
        let opaque = |rgb: [u8; 3]| color(Color::Rgb { rgb, a: 1. });
        let text = color(palette.text);
        let danger = color(palette.danger);
        let mut colors = [text; TONES];
        for (tone, value) in [
            (Tone::Bg, color(palette.bg)),
            (Tone::Panel, color(palette.panel)),
            (Tone::Raised, color(palette.panel2)),
            (Tone::Hover, color(palette.panel3)),
            (Tone::Border, color(palette.border)),
            (Tone::Edge, color(palette.border_strong)),
            (Tone::Float, color(palette.float)),
            (Tone::Text, text),
            (Tone::Row, mix(text, color(palette.text_dim), 0.38)),
            (Tone::Dim, color(palette.text_dim)),
            (Tone::Faint, mix(color(palette.text_faint), text, 0.21)),
            (Tone::Accent, opaque(accent.color)),
            (Tone::AccentText, mix(opaque(if dark { accent.text_dark } else { accent.text_light }), text, 0.32)),
            (Tone::Ink, opaque(accent.ink)),
            (Tone::Active, color(accent.soft())),
            (Tone::Danger, danger),
            (Tone::DangerSoft, danger.opacity(0.16)),
            (Tone::Star, rgb(0xf5c542).into()),
            (Tone::Stage, color(palette.stage)),
            (Tone::Scrim, color(palette.scrim)),
        ] {
            colors[tone as usize] = value;
        }
        Worn { colors, squared: appearance.corners == appearance::Corners::Squared, dark }
    }
}

/// Puts an appearance on: whatever is painted from now on wears it. `system_dark` decides for an appearance that
/// follows the system. Returns whether the window is now dark.
pub fn wear(appearance: Appearance, system_dark: bool) -> bool {
    let worn = Worn::new(appearance, system_dark);
    let dark = worn.dark;
    WORN.set(worn);
    dark
}

/// What a tone is painted with now.
pub fn paint(tone: Tone) -> Hsla {
    WORN.with_borrow(|worn| worn.colors[tone as usize])
}

/// A tone, part see-through.
pub fn fade(tone: Tone, opacity: f32) -> Hsla {
    paint(tone).opacity(opacity)
}

/// A folder's colour, or the tone when it has none.
pub fn swatch(color: Option<&str>, otherwise: Tone) -> Hsla {
    color.and_then(hex).map_or_else(|| paint(otherwise), |value| rgb(value).into())
}

/// A colour as the library's appearance gives it.
pub fn color(color: Color) -> Hsla {
    match color {
        Color::Hsl { h, s, l, a } => gpui::hsla(h / 360., s / 100., l / 100., a),
        Color::Rgb { rgb: [r, g, b], a } => {
            Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a }.into()
        }
    }
}

fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let (from, to) = (from.to_rgb(), to.to_rgb());
    let step = |a: f32, b: f32| a + (b - a) * amount;
    Rgba { r: step(from.r, to.r), g: step(from.g, to.g), b: step(from.b, to.b), a: step(from.a, to.a) }.into()
}

fn squared() -> bool {
    WORN.with_borrow(|worn| worn.squared)
}

/// Whether what is worn now is dark.
pub fn is_dark() -> bool {
    WORN.with_borrow(|worn| worn.dark)
}

/// Corners as the appearance wants them.
pub trait Corners: Styled + Sized {
    /// Rounded by `radius`, or square when the appearance squares every corner.
    fn corner(self, radius: f32) -> Self {
        self.rounded(px(if squared() { 0. } else { radius }))
    }

    /// A circle, or a square when the appearance squares every corner, as the web app's does.
    fn circular(self) -> Self {
        if squared() { Styled::rounded(self, px(0.)) } else { Styled::rounded_full(self) }
    }
}

impl<E: Styled> Corners for E {}

pub fn gradient(top: Hsla, bottom: Hsla) -> Background {
    linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bottom, 1.))
}

/// Only the shell lets the compositor through. The media canvas and fields keep their own colours.
pub fn shell(frosted: bool, translucent: bool) -> Background {
    let base = paint(PANEL);
    if !frosted {
        return base.into();
    }
    let top = mix(base, paint(ACCENT), if is_dark() { 0.095 } else { 0.14 });
    let bottom = mix(base, paint(BG), 0.5);
    let alpha = if translucent { 0.83 } else { 1. };
    linear_gradient(165., linear_color_stop(top.opacity(alpha), 0.), linear_color_stop(bottom.opacity(alpha), 0.92))
}

/// Embed the small version so a standalone executable doesn't need the icon theme or the checkout.
pub fn mark(size: f32) -> impl IntoElement {
    static MARK: LazyLock<Arc<gpui::Image>> = LazyLock::new(|| {
        let bytes = include_bytes!("../../assets/icons/brain-128.png");
        Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.to_vec()))
    });
    gpui::img(MARK.clone()).size(px(size)).flex_shrink_0()
}

struct Hint(SharedString);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(9.))
            .py(px(5.))
            .max_w(px(420.))
            .truncate()
            .corner(7.)
            .bg(paint(FLOAT))
            .border_1()
            .border_color(paint(EDGE))
            .shadow_md()
            .text_xs()
            .text_color(paint(TEXT))
            .child(self.0.clone())
    }
}

pub fn hint(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Hint(text.clone())).into()
}

/// A quiet toolbar action with a full-size hit area, including when its label is folded away.
pub fn tool(
    id: impl Into<ElementId>,
    symbol: Icon,
    help: impl Into<SharedString>,
    on: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(32.))
        .min_w(px(32.))
        .gap(px(6.))
        .corner(8.)
        .cursor_pointer()
        .text_size(px(13.))
        .whitespace_nowrap()
        .text_color(paint(if on { ACCENT_TEXT } else { ROW }))
        .when(on, |el| el.bg(paint(ACTIVE)))
        .hover(move |style| style.bg(if on { fade(ACCENT, 0.24) } else { paint(HOVER) }))
        .child(icon(symbol, 17., if on { ACCENT_TEXT } else { ROW }))
        .tooltip(hint(help.into()))
        .on_click(click)
}

pub type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    bare_button(id, label, click)
        .bg(paint(if on { ACTIVE } else { RAISED }))
        .border_color(if on { fade(ACCENT, 0.38) } else { paint(BORDER) })
        .text_color(paint(if on { ACCENT_TEXT } else { TEXT }))
        .hover(move |style| style.bg(if on { fade(ACCENT, 0.24) } else { paint(HOVER) }))
}

pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    bare_button(id, label, click)
        .bg(paint(RAISED))
        .border_color(paint(BORDER))
        .text_color(paint(DANGER))
        .hover(|style| style.bg(paint(DANGER_SOFT)))
}

/// A button's shape, without its colours: an element takes one hover style, so each kind of button sets its own.
fn bare_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px(px(10.))
        .py(px(5.))
        .corner(8.)
        .cursor_pointer()
        .text_size(px(13.))
        .whitespace_nowrap()
        .border_1()
        .child(label.into())
        .on_click(click)
}

/// Every option side by side, the current one lit.
pub fn segmented(id: &'static str, options: Vec<(&'static str, bool, Click)>) -> Div {
    div().flex().flex_shrink_0().corner(9.).p(px(3.)).gap(px(2.)).bg(paint(RAISED)).children(
        options.into_iter().enumerate().map(move |(index, (label, on, click))| {
            div()
                .id((id, index))
                .px(px(10.))
                .py(px(4.))
                .corner(6.)
                .text_size(px(13.))
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(paint(if on { TEXT } else { DIM }))
                .when(on, |segment| segment.bg(paint(ACTIVE)).font_weight(FontWeight::MEDIUM))
                .when(!on, |segment| segment.hover(|style| style.bg(paint(HOVER)).text_color(paint(TEXT))))
                .child(label)
                .on_click(click)
        }),
    )
}

pub fn checkmark(on: bool) -> Div {
    div()
        .size(px(14.))
        .corner(3.)
        .border_1()
        .border_color(paint(if on { ACCENT } else { FAINT }))
        .bg(paint(if on { ACCENT } else { RAISED }))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(paint(INK))
        .when(on, |check| check.child(icon(Icon::Check, 12., INK)))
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
        .corner(6.)
        .cursor_pointer()
        .text_sm()
        .hover(|style| style.bg(paint(HOVER)))
        .child(checkmark(on))
        .child(label)
        .on_click(click)
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .pt(px(8.))
        .pb(px(2.))
        .px(px(8.))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(paint(FAINT))
        .child(text.into())
}

pub fn label_value(label: &'static str, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .justify_between()
        .gap(px(12.))
        .text_xs()
        .child(div().flex_shrink_0().text_color(paint(DIM)).child(label))
        .child(div().min_w_0().truncate().child(value.into()))
}

pub fn folder_colors(
    id: &'static str,
    current: Option<&str>,
    click: impl Fn(&Option<&'static str>, &mut Window, &mut App) + 'static,
) -> Div {
    let click = Rc::new(click);
    let colors = std::iter::once(None).chain(FOLDER_COLORS.map(Some));
    div().flex().flex_row().children(colors.enumerate().map(|(index, color)| {
        let click = click.clone();
        div()
            .id((id, index))
            .size(px(16.))
            .circular()
            .cursor_pointer()
            .border_2()
            .border_color(paint(if current == color { TEXT } else { PANEL }))
            .bg(swatch(color, RAISED))
            .on_click(move |_, window, cx| click(&color, window, cx))
    }))
}

pub fn stars(id: &'static str, rating: u8, padding: f32, click: impl Fn(&u8, &mut Window, &mut App) + 'static) -> Div {
    let click = Rc::new(click);
    div().flex().flex_row().gap(px(2.)).children((1..=5u8).map(move |star| {
        let click = click.clone();
        div()
            .id((id, star as usize))
            .px(px(padding))
            .cursor_pointer()
            .text_color(paint(if star <= rating { STAR } else { FAINT }))
            .hover(|style| style.text_color(paint(STAR)))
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
        .bg(paint(SCRIM))
        .flex()
        .items_center()
        .justify_center()
}

pub fn dialog(width: f32) -> Div {
    div()
        .w(px(width))
        .p(px(20.))
        .corner(16.)
        .bg(gradient(paint(FLOAT), fade(PANEL, 0.99)))
        .border_1()
        .border_color(paint(EDGE))
        .shadow_xl()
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
    second_media_brain_core::Millis(millis).to_iso().map(|iso| iso.chars().take(10).collect()).unwrap_or_default()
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
