use std::sync::Arc;

use abacus_desktop::{
    decode_path, FIT, Size, Tile, Transform, clamp_pan, clamp_scale, fitted_box, format_zoom, is_at_fit, pixel_ratio, place,
    zoom_at_point,
};
use gpui::{
    Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, RenderImage, ScrollDelta,
    ScrollEvent, Window, div, img, prelude::*, px, rgb,
};

use super::{Gallery, PAD, to_image, widgets::*};

const HEADER: f32 = 44.0;

pub struct Viewer {
    pub id: String,
    transform: Transform,
    drag: Option<(f32, f32)>,
    image: Option<Arc<RenderImage>>,
    edge: u32,
    requested: u32,
    failed: Option<String>,
}

impl Gallery {
    pub(super) fn open_viewer(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.tile(&id).is_none() {
            return;
        }
        self.close_viewer(cx);
        self.select_only(&id);
        self.viewer = Some(Viewer { id, transform: FIT, drag: None, image: None, edge: 0, requested: 0, failed: None });
        self.viewer_gen += 1;
        self.request_viewer(window, cx);
        cx.notify();
    }

    pub(super) fn close_viewer(&mut self, cx: &mut Context<Self>) {
        self.drop_viewer();
        cx.notify();
    }

    /// The decoded original goes back to the window to be freed; dropping it here would leak its texture.
    pub(super) fn drop_viewer(&mut self) {
        if let Some(image) = self.viewer.take().and_then(|viewer| viewer.image) {
            self.stale.push(image);
        }
    }

    pub(super) fn step_viewer(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.viewer else { return };
        let Some(place) = self.shown.iter().position(|index| self.tiles[*index].id == viewer.id) else { return };
        let next = place as isize + delta;
        if next < 0 || next as usize >= self.shown.len() {
            return;
        }
        let id = self.tiles[self.shown[next as usize]].id.clone();
        self.open_viewer(id, window, cx);
    }

    /// Decodes the original to fit the window, unless what is shown or on its way is already big enough. What
    /// can't be decoded here, a video say, shows the largest still the system makes of it.
    fn request_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.viewer else { return };
        let Some(tile) = self.tile(&viewer.id) else { return };
        if viewer.failed.is_some() {
            return;
        }
        let Some(path) = tile.file.clone() else { return };
        let edge = viewer_edge(window, tile);
        if viewer.edge.max(viewer.requested) >= edge {
            return;
        }
        if let Some(viewer) = &mut self.viewer {
            viewer.requested = edge;
        }
        let generation = self.viewer_gen;
        let task = cx.background_executor().spawn(async move { decode_path(&path, edge).and_then(to_image) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(image) if this.viewer_gen == generation && this.viewer.is_some() => {
                    if let Some(viewer) = &mut this.viewer {
                        if let Some(old) = viewer.image.replace(image) {
                            this.stale.push(old);
                        }
                        viewer.edge = edge;
                    }
                    cx.notify();
                }
                Ok(image) => this.stale.push(image),
                Err(err) if this.viewer_gen == generation => {
                    if let Some(viewer) = &mut this.viewer {
                        viewer.failed = Some(format!("{err:#}"));
                    }
                    cx.notify();
                }
                Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    fn zoom_wheel(&mut self, delta_y: f32, cursor: (f32, f32), bounds: Size, natural: Size, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else { return };
        let Some(fitted) = fitted_box(bounds, natural) else { return };
        let actual = natural.w / fitted.w;
        let factor = if delta_y > 0. { 1.1 } else { 1. / 1.1 };
        let scale = clamp_scale(viewer.transform.scale * factor, actual);
        viewer.transform = zoom_at_point(viewer.transform, cursor, scale);
        let pan = clamp_pan((viewer.transform.x, viewer.transform.y), scale, fitted, bounds);
        viewer.transform.x = pan.0;
        viewer.transform.y = pan.1;
        cx.notify();
    }

    fn toggle_zoom(&mut self, bounds: Size, natural: Size, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else { return };
        let Some(fitted) = fitted_box(bounds, natural) else { return };
        viewer.transform = if is_at_fit(viewer.transform) {
            let actual = natural.w / fitted.w;
            Transform { scale: clamp_scale(actual, actual), x: 0., y: 0. }
        } else {
            FIT
        };
        cx.notify();
    }

    fn pan(&mut self, position: (f32, f32), bounds: Size, natural: Size, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else { return };
        let Some(start) = viewer.drag else { return };
        viewer.drag = Some(position);
        viewer.transform.x += position.0 - start.0;
        viewer.transform.y += position.1 - start.1;
        if let Some(fitted) = fitted_box(bounds, natural) {
            let pan = clamp_pan((viewer.transform.x, viewer.transform.y), viewer.transform.scale, fitted, bounds);
            viewer.transform.x = pan.0;
            viewer.transform.y = pan.1;
        }
        cx.notify();
    }

    pub(super) fn viewer_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.request_viewer(window, cx);
        let viewer = self.viewer.as_ref()?;
        let tile = self.tile(&viewer.id)?.clone();
        let viewport = window.viewport_size();
        let bounds = Size { w: viewport.width.as_f32(), h: (viewport.height.as_f32() - HEADER).max(1.) };
        let image = viewer.image.clone().or_else(|| self.thumbs.ready.get(&tile.id).cloned());
        let natural = natural_size(&tile, image.as_deref());
        let placed = place(bounds, natural, viewer.transform);
        let still = tile.kind == "video" || tile.kind == "file";
        let hint = if tile.file.is_none() {
            "No file".to_string()
        } else if let Some(failed) = &viewer.failed {
            format!("Can't show this here, Enter opens it  ({failed})")
        } else if viewer.image.is_none() {
            "Loading".to_string()
        } else if still {
            "A still of it: Enter opens it".to_string()
        } else {
            fitted_box(bounds, natural)
                .map(|fitted| format_zoom(pixel_ratio(viewer.transform.scale, fitted, natural)))
                .unwrap_or_default()
        };
        let place_in_view = self.shown.iter().position(|index| self.tiles[*index].id == tile.id);
        let counter = place_in_view.map(|place| format!("{} / {}", place + 1, self.shown.len())).unwrap_or_default();

        Some(
            div()
                .id("viewer")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(rgb(0x000000))
                .occlude()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(HEADER))
                        .px(px(PAD))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .flex_shrink_0()
                        .text_sm()
                        .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(tile.name.clone()))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(12.))
                                .flex_shrink_0()
                                .child(div().text_color(rgb(DIM)).child(format!("{counter}   {hint}")))
                                .child(button("viewer-close", "Close", false, cx.listener(|this, _, _, cx| this.close_viewer(cx)))),
                        ),
                )
                .child(
                    div()
                        .id("viewer-stage")
                        .flex_1()
                        .relative()
                        .overflow_hidden()
                        .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                            let delta_y = match event.delta {
                                ScrollDelta::Pixels(delta) => delta.y.as_f32(),
                                ScrollDelta::Lines(delta) => delta.y * 40.,
                            };
                            let cursor = (
                                event.position.x.as_f32() - bounds.w / 2.,
                                event.position.y.as_f32() - HEADER - bounds.h / 2.,
                            );
                            this.zoom_wheel(delta_y, cursor, bounds, natural, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                if event.click_count >= 2 {
                                    this.toggle_zoom(bounds, natural, cx);
                                    return;
                                }
                                if let Some(viewer) = &mut this.viewer {
                                    viewer.drag = Some((event.position.x.as_f32(), event.position.y.as_f32()));
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            this.pan((event.position.x.as_f32(), event.position.y.as_f32()), bounds, natural, cx);
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseUpEvent, _, _| {
                                if let Some(viewer) = &mut this.viewer {
                                    viewer.drag = None;
                                }
                            }),
                        )
                        .children(placed.map(|(x, y, w, h)| {
                            div()
                                .absolute()
                                .left(px(x))
                                .top(px(y))
                                .w(px(w.max(1.)))
                                .h(px(h.max(1.)))
                                .child(match image {
                                    Some(image) => img(image).size_full().object_fit(ObjectFit::Fill).into_any_element(),
                                    None => div().size_full().into_any_element(),
                                })
                        })),
                ),
        )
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

fn viewer_edge(window: &Window, tile: &Tile) -> u32 {
    let view = window.viewport_size();
    let long = view.width.as_f32().max(view.height.as_f32()) * window.scale_factor();
    let natural = tile.width.unwrap_or(2048).max(tile.height.unwrap_or(2048));
    long.ceil().min(natural as f32).clamp(64., 2048.) as u32
}
