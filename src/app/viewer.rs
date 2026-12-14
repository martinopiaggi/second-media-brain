use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, RenderImage, ScrollDelta,
    ScrollEvent, Subscription, WeakEntity, Window, div, img, prelude::*, px, relative, rgba,
};
use second_media_brain::{
    catalog::Tile,
    decode::{self, Fit},
    video::Player,
    zoom::{
        FIT, Size, Transform, clamp_pan, clamp_scale, fitted_box, format_zoom, is_at_fit, pixel_ratio, place,
        zoom_at_point,
    },
};

use super::{
    Gallery, read,
    theme::*,
    thumbs::{Thumbs, to_animation, to_image},
};

const HEADER: f32 = 44.0;
const LARGEST: u32 = 4096;
/// The row of a video's buttons, and the seek track under it, along the bottom of the stage.
const CONTROLS: f32 = 44.0;
const TRACK: f32 = 10.0;
/// How long after a seek a paused video is watched for the frame at its new place.
const SETTLE: Duration = Duration::from_millis(800);

/// One item, fitted to the window, then zoomed and panned. The thumbnail shows at once; the original, decoded to
/// the window's size (every frame of a GIF), replaces it when it is ready. A video, or a clip standing in for a GIF,
/// plays instead, looping, as in the web app.
pub struct Viewer {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    id: String,
    transform: Transform,
    drag: Option<(f32, f32)>,
    /// Where the button went down on the stage: let go there, it was a click.
    pressed: Option<(f32, f32)>,
    image: Option<Arc<RenderImage>>,
    edge: u32,
    requested: u32,
    failed: Option<String>,
    generation: u64,
    player: Option<Player>,
    /// Why the clip can't play here.
    unplayable: Option<String>,
    /// A paused video's frame is watched for until then, after a seek.
    settling: Option<Instant>,
    /// Frames shown before the current one, freed on the GPU once no frame being drawn can still use them.
    retired: VecDeque<(u64, Arc<RenderImage>)>,
    frames: u64,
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
            pressed: None,
            image: None,
            edge: 0,
            requested: 0,
            failed: None,
            generation: 0,
            player: None,
            unplayable: None,
            settling: None,
            retired: VecDeque::new(),
            frames: 0,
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
        self.pressed = None;
        self.edge = 0;
        self.requested = 0;
        self.failed = None;
        self.unplayable = None;
        self.generation += 1;
        // Called by the gallery, which can't be read until it is done.
        cx.defer_in(window, |viewer, window, cx| viewer.start(window, cx));
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.play(cx);
        self.request(window, cx);
        cx.notify();
    }

    /// Stops the clip, and gives what was decoded back to be freed on the GPU: dropping it here would leave its
    /// texture behind.
    pub fn release(&mut self, cx: &mut Context<Self>) {
        self.player = None;
        let images: Vec<Arc<RenderImage>> =
            self.image.take().into_iter().chain(self.retired.drain(..).map(|(_, image)| image)).collect();
        self.thumbs.update(cx, |thumbs, _| images.into_iter().for_each(|image| thumbs.discard(image)));
    }

    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        let Some(player) = &self.player else { return };
        if let Err(err) = player.toggle() {
            self.unplayable = Some(format!("{err:#}"));
        }
        cx.notify();
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let Some(player) = &self.player else { return };
        if let Err(err) = player.set_muted(!player.muted()) {
            self.unplayable = Some(format!("{err:#}"));
        }
        cx.notify();
    }

    /// Goes to a share of the way through the clip.
    fn seek(&mut self, share: f32, cx: &mut Context<Self>) {
        let Some(player) = &self.player else { return };
        let Some(duration) = player.duration() else { return };
        if let Err(err) = player.seek(duration * share.clamp(0., 1.) as f64) {
            self.unplayable = Some(format!("{err:#}"));
        }
        self.settling = Some(Instant::now() + SETTLE);
        cx.notify();
    }

    fn tile<'a>(&self, cx: &'a gpui::App) -> Option<&'a Tile> {
        read(&self.gallery, cx)?.tile(&self.id)
    }

    /// A video, or a clip standing in for a GIF, plays in place of its still: the GIF's without sound, as in the web
    /// app. The thumbnail shows until the first frame.
    fn play(&mut self, cx: &mut Context<Self>) {
        self.player = None;
        let Some(tile) = self.tile(cx) else { return };
        let Some(file) = tile.file.clone().filter(|_| plays(tile)) else { return };
        match Player::open(&file, tile.kind == "gif") {
            Ok(player) => self.player = Some(player),
            Err(err) => self.unplayable = Some(format!("{err:#}")),
        }
    }

    /// Shows the frame due now, and keeps looking while the clip plays.
    fn advance(&mut self, window: &mut Window) {
        let Some(player) = &mut self.player else { return };
        let viewport = window.viewport_size();
        let scale = window.scale_factor() * self.transform.scale;
        let room = ((viewport.width.as_f32() * scale) as u32, ((viewport.height.as_f32() - HEADER) * scale) as u32);
        let frame = match (player.failure(), player.frame(room)) {
            (Some(reason), _) => Err(reason),
            (None, Err(err)) => Err(format!("{err:#}")),
            (None, Ok(frame)) => Ok(frame),
        };
        let watching = !player.paused() || self.settling.is_some_and(|until| Instant::now() < until);
        match frame {
            Ok(Some(frame)) => {
                if let Some(old) = to_image(frame).and_then(|image| self.image.replace(image)) {
                    self.retired.push_back((self.frames, old));
                }
            }
            Ok(None) => {}
            Err(reason) => {
                self.unplayable = Some(reason);
                self.player = None;
                return;
            }
        }
        if watching {
            window.request_animation_frame();
        }
    }

    /// Frees the frames replaced at least two frames ago: the one before may still be on its way to the screen.
    fn free_retired(&mut self, window: &mut Window) {
        while self.retired.front().is_some_and(|(at, _)| self.frames - at >= 2) {
            if let Some((_, image)) = self.retired.pop_front() {
                // Only fails for an image the window never uploaded, which needs no freeing.
                let _ = window.drop_image(image);
            }
        }
    }

    /// Decodes the original to fit the window, unless what is shown or on its way is already big enough. A clip that
    /// plays doesn't need it.
    fn request(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.failed.is_some() || self.player.is_some() {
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
                    Ok(image) if viewer.generation == generation && viewer.player.is_none() => {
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

    /// A click that didn't move plays or pauses the clip. Pictures keep the double-click for actual pixels.
    fn let_go(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        self.drag = None;
        let Some((x, y)) = self.pressed.take() else { return };
        let moved = (event.position.x.as_f32() - x).hypot(event.position.y.as_f32() - y);
        if moved < 4. && self.player.is_some() {
            self.toggle_play(cx);
        }
    }

    /// Play, the time, sound, and a track to click anywhere along, for a video; a GIF's clip has none, as in the web
    /// app.
    fn controls(&self, player: &Player, width: f32, cx: &Context<Self>) -> impl IntoElement + use<> {
        let position = player.position();
        let duration = player.duration();
        let share = duration.map_or(0., |duration| (position / duration).clamp(0., 1.)) as f32;
        let time = match duration {
            Some(duration) => format!("{} / {}", clock(position), clock(duration)),
            None => clock(position),
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .bg(rgba(0x00000099))
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(CONTROLS))
                    .px(px(14.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .text_sm()
                    .child(button(
                        "video-play",
                        if player.paused() { "Play  (K)" } else { "Pause  (K)" },
                        false,
                        cx.listener(|viewer, _, _, cx| viewer.toggle_play(cx)),
                    ))
                    .child(div().text_color(paint(DIM)).child(time))
                    .child(div().flex_1())
                    .child(button(
                        "video-mute",
                        if player.muted() { "Sound on  (M)" } else { "Mute  (M)" },
                        false,
                        cx.listener(|viewer, _, _, cx| viewer.toggle_mute(cx)),
                    )),
            )
            .child(
                div()
                    .id("video-track")
                    .h(px(TRACK))
                    .w_full()
                    .cursor_pointer()
                    .bg(rgba(0xffffff26))
                    .child(div().h_full().w(relative(share)).bg(paint(ACCENT)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |viewer, event: &MouseDownEvent, _, cx| {
                            viewer.seek(event.position.x.as_f32() / width.max(1.), cx)
                        }),
                    ),
            )
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frames += 1;
        self.free_retired(window);
        self.advance(window);
        self.request(window, cx);
        let Some(gallery) = read(&self.gallery, cx) else { return div().id("viewer") };
        let Some(tile) = gallery.tile(&self.id) else { return div().id("viewer") };
        let viewport = window.viewport_size();
        let bounds = Size { w: viewport.width.as_f32(), h: (viewport.height.as_f32() - HEADER).max(1.) };
        let thumbs = self.thumbs.read(cx);
        let image = self.image.clone().or_else(|| thumbs.picture(&tile.id).cloned());
        let natural = self
            .player
            .as_ref()
            .and_then(Player::size)
            .map(|(w, h)| Size { w: w as f32, h: h as f32 })
            .unwrap_or_else(|| natural_size(tile, image.as_deref()));
        let placed = place(bounds, natural, self.transform);
        let hint = if tile.file.is_none() {
            "No file".to_string()
        } else if let Some(reason) = &self.unplayable {
            format!("Can't play it here; Enter opens it ({reason})")
        } else if self.player.is_some() {
            "A click plays and pauses".to_string()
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
        let controls = self
            .player
            .as_ref()
            .filter(|_| tile.kind == "video")
            .map(|player| self.controls(player, viewport.width.as_f32(), cx));
        let is_clip = self.player.is_some();

        div()
            .id("viewer")
            .size_full()
            .bg(paint(STAGE))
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
                            .child(div().text_color(paint(DIM)).child(counter))
                            .child(div().text_color(paint(DIM)).child(hint))
                            .child(
                                button(
                                    "viewer-close",
                                    "Close  (Esc)",
                                    false,
                                    cx.listener(|viewer, _, _, cx| {
                                        // Closing updates this viewer, which can't happen inside its own listener.
                                        let gallery = viewer.gallery.clone();
                                        cx.defer(move |cx| {
                                            let _ = gallery.update(cx, |gallery, cx| gallery.close_viewer(cx));
                                        });
                                    }),
                                )
                                .debug_selector(|| "viewer-close".into()),
                            ),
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
                            if event.click_count >= 2 && !is_clip {
                                viewer.toggle_zoom(bounds, natural, cx);
                            } else {
                                let at = (event.position.x.as_f32(), event.position.y.as_f32());
                                viewer.drag = Some(at);
                                viewer.pressed = Some(at);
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
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|viewer, event: &MouseUpEvent, _, cx| viewer.let_go(event, cx)),
                    )
                    .children(placed.zip(image).map(|((x, y, w, h), image)| {
                        div().absolute().left(px(x)).top(px(y)).w(px(w.max(1.))).h(px(h.max(1.))).child(
                            img(image)
                                .object_fit(ObjectFit::Fill)
                                .size_full()
                                .id(("viewer-image", generation as usize)),
                        )
                    }))
                    .children(controls),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use second_media_brain::catalog;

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

    #[gpui::test]
    #[cfg_attr(not(debug_assertions), ignore = "GPUI records where elements are only in builds with debug assertions")]
    fn the_close_button_closes_the_viewer(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = pictures(&[("Tomato", [229, 57, 53])]);
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        gallery.update_in(cx, |gallery, window, cx| gallery.open_viewer("item0", window, cx));
        cx.run_until_parked();
        let close = cx.debug_bounds("viewer-close").expect("the viewer shows its close button");
        cx.simulate_click(close.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| assert!(gallery.viewer.is_none()));
    }
}

/// Videos play, and so do the clips X turns GIFs into, which keep a video's extension.
fn plays(tile: &Tile) -> bool {
    tile.kind == "video" || (tile.kind == "gif" && tile.ext != "gif")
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
