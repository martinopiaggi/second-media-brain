use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, MouseButton, MouseDownEvent, Subscription,
    WeakEntity, Window, div, prelude::*, px,
};
use second_media_brain::appearance::{ACCENTS, Appearance, Change, Corners as Shape, Scheme, Theme, parse_hex, to_hex};

use super::{
    Gallery,
    input::{InputEvent, TextInput},
    read,
    theme::*,
};

/// Settings, Appearance, as the web app has it: light, dark or the system's, a theme, OLED black, the corners and an
/// accent. A change shows at once and is written to the library, so the web app and every device wear it too.
pub struct Settings {
    gallery: WeakEntity<Gallery>,
    accent: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    /// `current` is the accent now: the gallery making this can't be read until it is done.
    pub fn new(gallery: &Entity<Gallery>, current: [u8; 3], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let accent = cx.new(|cx| TextInput::new("#rrggbb", window, cx));
        accent.update(cx, |input, cx| input.set_text(to_hex(current), cx));
        let subscriptions = vec![
            cx.observe_in(gallery, window, |this, gallery, window, cx| {
                let code = to_hex(gallery.read(cx).appearance.accent);
                this.accent.update(cx, |input, cx| {
                    if !input.is_focused(window) {
                        input.set_text(code, cx);
                    }
                });
                cx.notify();
            }),
            cx.subscribe_in(&accent, window, |this, _, event: &InputEvent, window, cx| {
                this.on_accent(*event, window, cx)
            }),
        ];
        Settings { gallery: gallery.downgrade(), accent, _subscriptions: subscriptions }
    }

    fn change(&self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(gallery) = self.gallery.upgrade() {
            gallery.update(cx, |gallery, cx| gallery.change_appearance(change, window, cx));
        }
    }

    /// A code typed in the accent field: `#e8798a` or `e8798a`. Anything else puts the current one back.
    fn on_accent(&mut self, event: InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gallery) = self.gallery.upgrade() else { return };
        let current = to_hex(gallery.read(cx).appearance.accent);
        match event {
            InputEvent::Edited => return,
            InputEvent::Submitted | InputEvent::Blurred => {
                let text = self.accent.read(cx).text().trim().to_string();
                let code = if text.starts_with('#') { text.clone() } else { format!("#{text}") };
                match parse_hex(&code) {
                    Some(rgb) if code.to_lowercase() != current => self.change(Change::Accent(rgb), window, cx),
                    Some(_) => {}
                    None => {
                        self.accent.update(cx, |input, cx| input.set_text(current, cx));
                        gallery.update(cx, |gallery, cx| {
                            gallery.status = format!("{text} isn't a colour code: try #e8798a").into();
                            cx.notify();
                        });
                    }
                }
            }
            InputEvent::Cancelled => self.accent.update(cx, |input, cx| input.set_text(current, cx)),
        }
        if event != InputEvent::Blurred {
            let focus: FocusHandle = gallery.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    fn themes(&self, appearance: Appearance, dark: bool, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .gap(px(8.))
            .children(Theme::ALL.into_iter().enumerate().map(|(index, theme)| {
                let [bg, panel, text] = Appearance::preview(theme, dark).map(color);
                let on = appearance.theme == theme;
                div()
                    .id(("theme", index))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(6.))
                    .corner(8.)
                    .cursor_pointer()
                    .border_2()
                    .border_color(if on { paint(ACCENT) } else { gpui::transparent_black() })
                    .hover(|style| style.bg(paint(HOVER)))
                    .child(
                        div()
                            .h(px(44.))
                            .corner(6.)
                            .bg(bg)
                            .border_1()
                            .border_color(paint(BORDER))
                            .p(px(6.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().h(px(10.)).w_full().corner(3.).bg(panel))
                            .child(div().h(px(4.)).w(px(36.)).corner(2.).bg(text)),
                    )
                    .child(div().text_xs().text_color(paint(if on { TEXT } else { DIM })).child(theme.label()))
                    .on_click(cx.listener(move |this, _, window, cx| this.change(Change::Theme(theme), window, cx)))
            }))
            .into_any_element()
    }

    fn accents(&self, appearance: Appearance, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .children(ACCENTS.into_iter().enumerate().map(|(index, (_, rgb))| {
                let on = appearance.accent == rgb;
                div()
                    .id(("accent", index))
                    .size(px(22.))
                    .circular()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if on { paint(TEXT) } else { paint(PANEL) })
                    .bg(color(second_media_brain::appearance::Color::Rgb { rgb, a: 1. }))
                    .on_click(cx.listener(move |this, _, window, cx| this.change(Change::Accent(rgb), window, cx)))
            }))
            .child(div().w(px(110.)).child(self.accent.clone()))
            .into_any_element()
    }
}

/// A heading and what it sets.
fn row(label: &'static str, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(paint(FAINT)).child(label))
        .child(control)
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(gallery) = read(&self.gallery, cx) else { return div().into_any_element() };
        let appearance = gallery.appearance;
        let dark = is_dark();
        let schemes: Vec<(&'static str, bool, Click)> = Scheme::ALL
            .into_iter()
            .map(|scheme| {
                let pick: Click =
                    Box::new(cx.listener(move |this, _, window, cx| this.change(Change::Scheme(scheme), window, cx)));
                (scheme.label(), appearance.scheme == scheme, pick)
            })
            .collect();
        let corners: Vec<(&'static str, bool, Click)> = [(Shape::Rounded, "Rounded"), (Shape::Squared, "Squared")]
            .into_iter()
            .map(|(shape, label)| {
                let pick: Click =
                    Box::new(cx.listener(move |this, _, window, cx| this.change(Change::Corners(shape), window, cx)));
                (label, appearance.corners == shape, pick)
            })
            .collect();
        let oled = appearance.oled;

        dialog(560.)
            .id("settings")
            .gap(px(8.))
            .max_h(gpui::relative(0.95))
            .overflow_y_scroll()
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Appearance"))
            .child(row("Mode", div().flex().child(segmented("scheme", schemes))))
            .child(row("Theme", self.themes(appearance, dark, cx)))
            .child(checkbox(
                "oled",
                "OLED black in dark mode",
                oled,
                cx.listener(move |this, _, window, cx| this.change(Change::Oled(!oled), window, cx)),
            ))
            .child(row("Corners", div().flex().child(segmented("corners", corners))))
            .child(row("Accent", self.accents(appearance, cx)))
            .child(heading("On this device").px_0())
            .child(
                checkbox(
                    "frosted",
                    if dark && oled {
                        "Frosted sidebar (off while OLED black is in use)"
                    } else if gallery.can_blur {
                        "Frosted sidebar"
                    } else {
                        "Tinted sidebar"
                    },
                    gallery.prefs.frosted,
                    cx.listener(|this, _, window, cx| {
                        if let Some(gallery) = this.gallery.upgrade() {
                            gallery.update(cx, |gallery, cx| gallery.toggle_frosted(window, cx));
                        }
                    }),
                )
                .debug_selector(|| "frosted".into()),
            )
            .child(
                checkbox(
                    "wobbly-windows",
                    "Wobbly windows on boards",
                    gallery.prefs.wobbly_windows,
                    cx.listener(|this, _, _, cx| {
                        let _ = this.gallery.update(cx, |gallery, cx| {
                            gallery.prefs.wobbly_windows = !gallery.prefs.wobbly_windows;
                            gallery.save_prefs();
                            cx.notify();
                        });
                    }),
                )
                .debug_selector(|| "wobbly-windows".into())
                .tooltip(hint("Let images flex as you move them, then spring back into shape.")),
            )
            .child(div().flex().flex_row().justify_end().child(button(
                "settings-done",
                "Done",
                true,
                cx.listener(|this, _, _, cx| {
                    if let Some(gallery) = this.gallery.upgrade() {
                        gallery.update(cx, |gallery, cx| {
                            gallery.dismiss(cx);
                        });
                    }
                }),
            )))
            .into_any_element()
    }
}
