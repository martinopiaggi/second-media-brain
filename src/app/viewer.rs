use std::sync::Arc;

use abacus_desktop::{
    catalog::Tile,
    decode::{self, Fit},
    zoom::{
        FIT, Size, Transform, clamp_pan, clamp_scale, fitted_box, format_zoom, is_at_fit, pixel_ratio, place,
        zoom_at_point,
    },
};
use gpui::{
    Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, RenderImage, ScrollDelta,
    ScrollEvent, Subscription, WeakEntity, Window, div, img, prelude::*, px, rgb,
};

use super::{
    Gallery, read,
    theme::*,
    thumbs::{Thumbs, to_animation},
};

const HEADER: f32 = 44.0;
const LARGEST: u32 = 4096;

/// One item, fitted to the window, then zoomed and panned. The thumbnail shows at once; the original, decoded to
/// the window's size (every frame of a GIF), replaces it when it is ready.
pub struct Viewer {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    id: String,
    transform: Transform,
    drag: Option<(f32, f32)>,
    image: Option<Arc<RenderImage>>,
    edge: u32,
    requested: u32,
    failed: Option<String>,
    generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl Viewer {
    pub fn new(
        gallery: WeakEntity<Gallery>,
        thumbs: Entity<Thumbs>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![cx.observe(&thumbs, |viewer, _, cx| {
            if viewer.image.is_none() {
                cx.notify();
            }
        })];
        let viewer = Viewer {
            gallery,
            thumbs,
            id,
            transform: FIT,
            drag: None,
            image: None,
            edge: 0,
            requested: 0,
            failed: None,
            generation: 0,
            _subscriptions: subscriptions,
        };
        // The gallery is making this viewer, so it can't be read until it is done.
        cx.defer_in(window, |viewer, window, cx| viewer.start(window, cx));
        viewer
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn show(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.release(cx);
        self.id = id;
        self.transform = FIT;
        self.drag = None;
        self.edge = 0;
        self.requested = 0;
        self.failed = None;
        self.generation += 1;
        // Called by the gallery, which can't be read until it is done.
        cx.defer_in(window, |viewer, window, cx| viewer.start(window, cx));
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request(window, cx);
        cx.notify();
    }

    /// The decoded original goes back to be freed on the GPU: dropping it here would leave its texture behind.
    pub fn release(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.image.take() {
            self.thumbs.update(cx, |thumbs, _| thumbs.discard(image));
        }
    }

    fn tile<'a>(&self, cx: &'a gpui::App) -> Option<&'a Tile> {
        read(&self.gallery, cx)?.tile(&self.id)
    }

    /// Decodes the original to fit the window, unless what is shown or on its way is already big enough.
    fn request(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.failed.is_some() {
            return;
        }
        let Some(tile) = self.tile(cx) else { return };
        let Some(path) = tile.file.clone() else { return };
        let viewport = window.viewport_size();
        let longest = viewport.width.as_f32().max(viewport.height.as_f32()) * window.scale_factor();
        let natural = tile.width.unwrap_or(LARGEST).max(tile.height.unwrap_or(LARGEST));
        let edge = (longest.ceil() as u32).min(natural).clamp(64, LARGEST);
        if self.edge.max(self.requested) >= edge {
            return;
        }
        self.requested = edge;
        let generation = self.generation;
        let task = cx.background_executor().spawn(async move {
            let frames = decode::decode_frames(&path, Fit::Edge(edge))?;
            to_animation(frames).ok_or_else(|| anyhow::anyhow!("the decoded picture has the wrong size"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |viewer, cx| {
                match result {
                    Ok(image) if viewer.generation == generation => {
                        if let Some(old) = viewer.image.replace(image) {
                            viewer.thumbs.update(cx, |thumbs, _| thumbs.discard(old));
                        }
                        viewer.edge = edge;
                    }
                    Ok(image) => viewer.thumbs.update(cx, |thumbs, _| thumbs.discard(image)),
                    Err(err) if viewer.generation == generation => viewer.failed = Some(format!("{err:#}")),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn wheel(&mut self, event: &ScrollEvent, bounds: Size, natural: Size, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
            ScrollDelta::Lines(delta) => delta.y * 40.,
        };
        let Some(fitted) = fitted_box(bounds, natural) else { return };
        if delta == 0. {
            return;
        }
        let cursor = (event.position.x.as_f32() - bounds.w / 2., event.position.y.as_f32() - HEADER - bounds.h / 2.);
        let actual = natural.w / fitted.w;
        let factor = if delta > 0. { 1.12 } else { 1. / 1.12 };
        let scale = clamp_scale(self.transform.scale * factor, actual);
        self.transform = zoom_at_point(self.transform, cursor, scale);
        (self.transform.x, self.transform.y) = clamp_pan((self.transform.x, self.transform.y), scale, fitted, bounds);
        cx.notify();
    }

    fn toggle_zoom(&mut self, bounds: Size, natural: Size, cx: &mut Context<Self>) {
        let Some(fitted) = fitted_box(bounds, natural) else { return };
        self.transform = if is_at_fit(self.transform) {
            let actual = natural.w / fitted.w;
            Transform { scale: clamp_scale(actual, actual), x: 0., y: 0. }
        } else {
            FIT
        };
        cx.notify();
    }

    fn pan(&mut self, position: (f32, f32), bounds: Size, natural: Size, cx: &mut Context<Self>) {
        let Some(start) = self.drag else { return };
        self.drag = Some(position);
        self.transform.x += position.0 - start.0;
        self.transform.y += position.1 - start.1;
        if let Some(fitted) = fitted_box(bounds, natural) {
            (self.transform.x, self.transform.y) =
                clamp_pan((self.transform.x, self.transform.y), self.transform.scale, fitted, bounds);
        }
        cx.notify();
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.request(window, cx);
        let Some(gallery) = read(&self.gallery, cx) else { return div().id("viewer") };
        let Some(tile) = gallery.tile(&self.id) else { return div().id("viewer") };
        let viewport = window.viewport_size();
        let bounds = Size { w: viewport.width.as_f32(), h: (viewport.height.as_f32() - HEADER).max(1.) };
        let thumbs = self.thumbs.read(cx);
        let image = self.image.clone().or_else(|| thumbs.picture(&tile.id).cloned());
        let natural = natural_size(tile, image.as_deref());
        let placed = place(bounds, natural, self.transform);
        let hint = if tile.file.is_none() {
            "No file".to_string()
        } else if let Some(failed) = &self.failed {
            format!("Can't show it here; Enter opens it ({failed})")
        } else if self.image.is_none() {
            "Loading\u{2026}".to_string()
        } else if matches!(tile.kind.as_str(), "video" | "file") {
            "A still of it; Enter opens it".to_string()
        } else {
            fitted_box(bounds, natural)
                .map(|fitted| format_zoom(pixel_ratio(self.transform.scale, fitted, natural)))
                .unwrap_or_default()
        };
        let counter =
            gallery.place(&tile.id).map(|place| format!("{} / {}", place + 1, gallery.shown.len())).unwrap_or_default();
        let generation = self.generation;

        div()
            .id("viewer")
            .size_full()
            .bg(rgb(0x000000))
            .occlude()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(HEADER))
                    .px(px(14.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .flex_shrink_0()
                    .text_sm()
                    .child(
                        div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(tile.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(14.))
                            .flex_shrink_0()
                            .child(div().text_color(rgb(DIM)).child(counter))
                            .child(div().text_color(rgb(DIM)).child(hint))
                            .child(button(
                                "viewer-close",
                                "Close  (Esc)",
                                false,
                                cx.listener(|viewer, _, _, cx| {
                                    let _ = viewer.gallery.update(cx, |gallery, cx| gallery.close_viewer(cx));
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .id("viewer-stage")
                    .flex_1()
                    .relative()
                    .overflow_hidden()
                    .on_scroll(
                        cx.listener(move |viewer, event: &ScrollEvent, _, cx| viewer.wheel(event, bounds, natural, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |viewer, event: &MouseDownEvent, _, cx| {
                            if event.click_count >= 2 {
                                viewer.toggle_zoom(bounds, natural, cx);
                            } else {
                                viewer.drag = Some((event.position.x.as_f32(), event.position.y.as_f32()));
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |viewer, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            viewer.pan((event.position.x.as_f32(), event.position.y.as_f32()), bounds, natural, cx);
                        } else {
                            viewer.drag = None;
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|viewer, _: &MouseUpEvent, _, _| viewer.drag = None))
                    .children(placed.zip(image).map(|((x, y, w, h), image)| {
                        div().absolute().left(px(x)).top(px(y)).w(px(w.max(1.))).h(px(h.max(1.))).child(
                            img(image)
                                .object_fit(ObjectFit::Fill)
                                .size_full()
                                .id(("viewer-image", generation as usize)),
                        )
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use abacus_desktop::catalog;
    use gpui::TestAppContext;

    use super::super::{Gallery, colors::tests::pictures};

    #[gpui::test]
    fn the_viewer_opens_and_steps_to_the_next_item(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = pictures(&[("Tomato", [229, 57, 53]), ("Sky", [30, 136, 229])]);
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        gallery.update_in(cx, |gallery, window, cx| gallery.open_viewer("item1", window, cx));
        cx.run_until_parked();
        gallery.update_in(cx, |gallery, window, cx| gallery.step_viewer(1, window, cx));
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, cx| {
            let viewer = gallery.viewer.as_ref().expect("the viewer is open").read(cx);
            assert_eq!(viewer.id(), "item0", "newest first, so the next is the older one");
        });
    }
}

/// The library's dimensions when it has them; otherwise those of what was decoded, so it never shows as a dot.
fn natural_size(tile: &Tile, image: Option<&RenderImage>) -> Size {
    if let (Some(w), Some(h)) = (tile.width, tile.height)
        && w > 0
        && h > 0
    {
        return Size { w: w as f32, h: h as f32 };
    }
    match image {
        Some(image) => {
            let size = image.size(0);
            Size { w: size.width.0.max(1) as f32, h: size.height.0.max(1) as f32 }
        }
        None => Size { w: 1., h: 1. },
    }
}
