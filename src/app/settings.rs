use gpui::{
    AnyElement, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Subscription, WeakEntity, Window, div, prelude::*, px, relative,
};
use second_media_brain::appearance::{ACCENTS, Appearance, Change, Corners as Shape, Scheme, Theme, parse_hex, to_hex};

use super::{
    Gallery,
    input::{InputEvent, TextInput},
    read,
    theme::*,
};

/// The library's shared appearance and this device's preferences.
pub struct Settings {
    gallery: WeakEntity<Gallery>,
    accent: Entity<TextInput>,
    rating_track: Bounds<Pixels>,
    dragging_rating: bool,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    /// `current` is the accent now: the gallery making this can't be read until it is done.
    pub fn new(gallery: &Entity<Gallery>, current: [u8; 3], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let accent = cx.new(|cx| TextInput::new("Hex code", window, cx));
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
        Settings {
            gallery: gallery.downgrade(),
            accent,
            rating_track: Bounds::default(),
            dragging_rating: false,
            _subscriptions: subscriptions,
        }
    }

    fn change(&self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(gallery) = self.gallery.upgrade() {
            gallery.update(cx, |gallery, cx| gallery.change_appearance(change, window, cx));
        }
    }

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
                            gallery.status = "Enter a six-digit hex colour code".into();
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

    fn toggle(&self, setting: fn(&mut super::Prefs) -> &mut bool, cx: &mut Context<Self>) {
        let _ = self.gallery.update(cx, |gallery, cx| {
            let enabled = setting(&mut gallery.prefs);
            *enabled = !*enabled;
            gallery.save_prefs();
            cx.notify();
        });
    }

    fn set_strength(&self, strength: u8, cx: &mut Context<Self>) {
        let _ = self.gallery.update(cx, |gallery, cx| {
            if gallery.prefs.waterfall_strength() == strength {
                return;
            }
            gallery.prefs.size_by_rating = strength > 0;
            if strength > 0 {
                gallery.prefs.rating_strength = strength;
            }
            gallery.save_prefs();
            cx.notify();
        });
    }

    fn slide(&self, x: Pixels, cx: &mut Context<Self>) {
        let fraction = (x - self.rating_track.left()) / self.rating_track.size.width.max(px(1.));
        self.set_strength((fraction.clamp(0., 1.) * 4.).round() as u8 * 25, cx);
    }

    fn finish_slide(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging_rating {
            self.dragging_rating = false;
            self.slide(event.position.x, cx);
        }
    }

    fn rating_control(&self, gallery: &Gallery, cx: &Context<Self>) -> impl IntoElement + use<> {
        let strength = gallery.prefs.waterfall_strength();
        let toggle = if strength > 0 { 0 } else { gallery.prefs.rating_strength };
        let progress = relative(f32::from(strength) / 100.);
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(12.))
            .child(
                checkbox(
                    "size-by-rating",
                    "Size Waterfall images by stars",
                    strength > 0,
                    cx.listener(move |this, _, _, cx| this.set_strength(toggle, cx)),
                )
                .debug_selector(|| "size-by-rating".into()),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(28.))
                    .px(px(7.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .debug_selector(|| "rating-slider".into())
                    .on_children_prepainted(cx.processor(|this, bounds: Vec<Bounds<Pixels>>, _, _| {
                        this.rating_track = bounds[0];
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.dragging_rating = true;
                            this.slide(event.position.x, cx);
                        }),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(4.))
                            .corner(2.)
                            .bg(paint(EDGE))
                            .child(div().h_full().w(progress).corner(2.).bg(paint(ACCENT)))
                            .child(
                                div()
                                    .absolute()
                                    .left(progress)
                                    .ml(px(-7.))
                                    .top(px(-5.))
                                    .size(px(14.))
                                    .circular()
                                    .bg(paint(if strength == 0 { DIM } else { ACCENT })),
                            ),
                    ),
            )
            .child(div().w(px(42.)).text_sm().text_color(paint(DIM)).child(format!("{strength}%")))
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
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.dragging_rating {
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.slide(event.position.x, cx);
                    } else {
                        this.dragging_rating = false;
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_slide))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_slide))
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Settings"))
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
            .child(self.rating_control(gallery, cx))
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
                    cx.listener(|this, _, _, cx| this.toggle(|prefs| &mut prefs.wobbly_windows, cx)),
                )
                .debug_selector(|| "wobbly-windows".into())
                .tooltip(hint("Let images flex as you move them, then spring back into shape.")),
            )
            .child(
                checkbox(
                    "export-use-names",
                    "Use item names instead of numbers on contact sheets",
                    gallery.prefs.use_export_names,
                    cx.listener(|this, _, _, cx| this.toggle(|prefs| &mut prefs.use_export_names, cx)),
                )
                .debug_selector(|| "export-use-names".into()),
            )
            .child(
                checkbox(
                    "export-include-paths",
                    "Include original file paths in contact sheet manifests",
                    gallery.prefs.include_export_paths,
                    cx.listener(|this, _, _, cx| this.toggle(|prefs| &mut prefs.include_export_paths, cx)),
                )
                .debug_selector(|| "export-include-paths".into())
                .tooltip(hint("Paths in manifest.json can reveal your username and folders when shared.")),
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
