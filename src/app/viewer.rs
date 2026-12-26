use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    Context, CursorStyle, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point,
    RenderImage, ScrollEvent, Subscription, WeakEntity, Window, div, img, prelude::*, px, relative, rgba,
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

#[derive(Clone, Copy)]
pub(super) enum Zoom {
    In,
    Out,
    Fit,
    Actual,
    Factor(f32),
}

struct Pan {
    button: MouseButton,
    start: Point<Pixels>,
    original: Transform,
    moved: bool,
}

/// Keep the thumbnail visible until the full image or first video frame is ready.
pub struct Viewer {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    id: String,
    transform: Transform,
    geometry: Option<(Size, Size)>,
    drag: Option<Pan>,
    image: Option<Arc<RenderImage>>,
    edge: u32,
    requested: u32,
    /// Held while the original decodes, and watched by that job: letting go of it cancels the job.
    decoding: Option<Arc<()>>,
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
            geometry: None,
            image: None,
            edge: 0,
            requested: 0,
            decoding: None,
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
        self.geometry = None;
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

    /// Stops the clip and any decoding, and gives what was decoded back to be freed on the GPU: dropping it here would
    /// leave its texture behind.
    pub fn release(&mut self, cx: &mut Context<Self>) {
        self.player = None;
        self.decoding = None;
        let images: Vec<Arc<RenderImage>> =
            self.image.take().into_iter().chain(self.retired.drain(..).map(|(_, image)| image)).collect();
        self.thumbs.update(cx, |thumbs, _| images.into_iter().for_each(|image| thumbs.discard(image)));
    }

    pub(super) fn reload_original(&mut self, cx: &mut Context<Self>) {
        self.release(cx);
        self.generation += 1;
        self.requested = 0;
        self.edge = 0;
        self.failed = None;
        self.unplayable = None;
        let viewer = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = viewer.update(cx, |viewer, cx| {
                viewer.play(cx);
                cx.notify();
            });
        });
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

    /// Video clips representing GIFs loop silently.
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
        // Upgrade stills in steps, not on every wheel tick. Never start overlapping decodes for one item.
        if self.requested > self.edge {
            return;
        }
        let base = viewport.width.as_f32().max(viewport.height.as_f32()) * window.scale_factor();
        let wanted = if tile.kind == "image" { base * self.transform.scale.max(1.) } else { base };
        let natural = tile.width.unwrap_or(LARGEST).max(tile.height.unwrap_or(LARGEST)).clamp(64, LARGEST);
        let edge = (wanted.ceil() as u32).max(self.edge + self.edge / 2).min(natural);
        if self.edge >= natural || (self.edge > 0 && wanted <= self.edge as f32 * 1.15) {
            return;
        }
        self.requested = edge;
        let generation = self.generation;
        let decoding = Arc::new(());
        let wanted = Arc::downgrade(&decoding);
        self.decoding = Some(decoding);
        let task = cx.background_executor().spawn(async move {
            let frames = decode::decode_frames(&path, Fit::Edge(edge), || wanted.strong_count() == 0)?;
            to_animation(frames).ok_or_else(|| anyhow::anyhow!("the decoded picture has the wrong size"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |viewer, cx| {
                if viewer.generation == generation {
                    viewer.decoding = None;
                }
                match result {
                    Ok(image) if viewer.generation == generation && viewer.player.is_none() => {
                        let size = image.size(0);
                        // An animation smaller than asked for is as big as it gets: its frames share a memory limit.
                        let largest = image.frame_count() > 1 && size.width.0.max(size.height.0) < edge as i32;
                        if let Some(old) = viewer.image.replace(image) {
                            viewer.thumbs.update(cx, |thumbs, _| thumbs.discard(old));
                        }
                        viewer.edge = if largest { LARGEST } else { edge };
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

    fn constrain(&mut self) {
        if let Some((bounds, natural)) = self.geometry
            && let Some(fitted) = fitted_box(bounds, natural)
        {
            let t = &mut self.transform;
            (t.x, t.y) = clamp_pan((t.x, t.y), t.scale, fitted, bounds);
        }
    }

    pub(super) fn zoom(&mut self, action: Zoom, pointer: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some((bounds, natural)) = self.geometry else { return };
        let Some(fitted) = fitted_box(bounds, natural) else { return };
        let actual = natural.w / fitted.w;
        let factor = match action {
            Zoom::Fit => {
                self.transform = FIT;
                self.drag = None;
                cx.notify();
                return;
            }
            Zoom::Actual => actual / self.transform.scale,
            Zoom::In => 1.25,
            Zoom::Out => 0.8,
            Zoom::Factor(factor) => factor,
        };
        let anchor =
            pointer.map_or((0., 0.), |p| (p.x.as_f32() - bounds.w / 2., p.y.as_f32() - HEADER - bounds.h / 2.));
        let scale = clamp_scale(self.transform.scale * factor, actual);
        self.transform = zoom_at_point(self.transform, anchor, scale);
        self.constrain();
        self.drag = None;
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let steps = super::zoom_steps(event.delta);
        if steps != 0. {
            self.zoom(Zoom::Factor(1.15_f32.powf(steps)), Some(event.position), cx);
        }
    }

    fn press(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if !matches!(event.button, MouseButton::Left | MouseButton::Middle | MouseButton::Right) {
            return;
        }
        if event.button == MouseButton::Left && event.click_count == 2 && self.player.is_none() {
            if is_at_fit(self.transform) {
                // A small original is already at 100% when fitted. Double-click must still zoom.
                let Some((bounds, natural)) = self.geometry else { return };
                let Some(fitted) = fitted_box(bounds, natural) else { return };
                let factor = (natural.w / fitted.w).max(2.);
                self.zoom(Zoom::Factor(factor), Some(event.position), cx);
            } else {
                self.zoom(Zoom::Fit, None, cx);
            }
            return;
        }
        self.drag = Some(Pan { button: event.button, start: event.position, original: self.transform, moved: false });
        cx.notify();
    }

    fn pan(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        let delta = position - drag.start;
        let (dx, dy) = (delta.x.as_f32(), delta.y.as_f32());
        if !drag.moved && dx.hypot(dy) < 3. {
            return;
        }
        drag.moved = true;
        self.transform.x = drag.original.x + dx;
        self.transform.y = drag.original.y + dy;
        self.constrain();
        cx.notify();
    }

    fn let_go(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.drag.as_ref().is_none_or(|drag| drag.button != event.button) {
            return;
        }
        self.pan(event.position, cx);
        let Some(drag) = self.drag.take() else { return };
        if !drag.moved && event.button == MouseButton::Left && self.player.is_some() {
            self.toggle_play(cx);
        }
        cx.notify();
    }

    fn zoom_controls(&self, label: String, cx: &Context<Self>) -> gpui::Div {
        let control = |id: &'static str, icon, help: &'static str, action| {
            tool(id, icon, help, false, cx.listener(move |viewer, _, _, cx| viewer.zoom(action, None, cx)))
                .debug_selector(move || id.into())
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(2.))
            .child(control("viewer-out", Icon::Minus, "Zoom out   −", Zoom::Out))
            .child(
                div()
                    .id("viewer-scale")
                    .w(px(52.))
                    .h(px(30.))
                    .corner(7.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(paint(ROW))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|s| s.bg(paint(HOVER)))
                    .child(label)
                    .tooltip(hint("Actual size   Ctrl+0"))
                    .on_click(cx.listener(|viewer, _, _, cx| viewer.zoom(Zoom::Actual, None, cx))),
            )
            .child(control("viewer-in", Icon::Plus, "Zoom in   +", Zoom::In))
            .child(control("viewer-fit", Icon::Frame, "Fit and center   F", Zoom::Fit))
    }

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
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(CONTROLS))
                    .px(px(14.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .text_sm()
                    .child(tool(
                        "video-play",
                        if player.paused() { Icon::Play } else { Icon::Pause },
                        if player.paused() { "Play   K" } else { "Pause   K" },
                        false,
                        cx.listener(|viewer, _, _, cx| viewer.toggle_play(cx)),
                    ))
                    .child(div().text_color(paint(DIM)).child(time))
                    .child(div().flex_1())
                    .child(tool(
                        "video-mute",
                        if player.muted() { Icon::Muted } else { Icon::Sound },
                        if player.muted() { "Unmute   M" } else { "Mute   M" },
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
        self.geometry = Some((bounds, natural));
        self.constrain();
        let placed = place(bounds, natural, self.transform);
        let zoom_label = fitted_box(bounds, natural)
            .map(|fitted| format_zoom(pixel_ratio(self.transform.scale, fitted, natural)))
            .unwrap_or_default();
        let status = if let Some(reason) = self.unplayable.as_ref().or(self.failed.as_ref()) {
            Some(format!("Preview unavailable · {reason}"))
        } else if image.is_none() {
            Some(if tile.file.is_none() { "No file".to_string() } else { "Loading…".to_string() })
        } else {
            None
        };
        let position = gallery.place(&tile.id);
        let count = gallery.shown.len();
        let counter = position.map(|at| format!("{} / {count}", at + 1)).unwrap_or_default();
        let step = |id: &'static str, symbol, label: &'static str, delta| {
            let enabled = position.and_then(|at| at.checked_add_signed(delta)).is_some_and(|at| at < count);
            let gallery = self.gallery.clone();
            tool(id, symbol, label, false, move |_, window, cx| {
                if enabled {
                    let _ = gallery.update(cx, |gallery, cx| gallery.step_viewer(delta, window, cx));
                }
            })
            .when(!enabled, |b| b.opacity(0.35).cursor_default())
            .debug_selector(move || id.into())
        };
        let close = self.gallery.clone();
        let generation = self.generation;
        let controls = self
            .player
            .as_ref()
            .filter(|_| tile.kind == "video")
            .map(|player| self.controls(player, viewport.width.as_f32(), cx));

        div()
            .id("viewer")
            .on_mouse_move(cx.listener(|viewer, event: &MouseMoveEvent, _, cx| {
                if let Some(drag) = &viewer.drag {
                    if event.pressed_button == Some(drag.button) {
                        viewer.pan(event.position, cx);
                    } else if event.pressed_button.is_none() {
                        viewer.drag = None;
                        cx.notify();
                    }
                }
            }))
            .capture_any_mouse_up(cx.listener(|viewer, event, _, cx| viewer.let_go(event, cx)))
            .size_full()
            .bg(paint(STAGE))
            .occlude()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(HEADER))
                    .px(px(12.))
                    .bg(paint(BG))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .flex_shrink_0()
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().child(tile.name.clone()))
                    .when_some(status, |bar, message| {
                        bar.child(div().min_w_0().truncate().text_xs().text_color(paint(DIM)).child(message))
                    })
                    .when(tile.is_visual(), |bar| bar.child(self.zoom_controls(zoom_label, cx)))
                    .when(position.is_some() && count > 1, |bar| {
                        bar.child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(4.))
                                .corner(10.)
                                .bg(paint(RAISED))
                                .child(step("viewer-prev", Icon::Left, "Previous   ←", -1))
                                .child(div().text_size(px(13.)).text_color(paint(ROW)).child(counter))
                                .child(step("viewer-next", Icon::Right, "Next   →", 1)),
                        )
                    })
                    .child(
                        tool("viewer-close", Icon::Close, "Close preview   Esc", false, move |_, _, cx| {
                            let _ = close.update(cx, |gallery, cx| gallery.close_viewer(cx));
                        })
                        .debug_selector(|| "viewer-close".into()),
                    ),
            )
            .child(
                div()
                    .id("viewer-stage")
                    .debug_selector(|| "viewer-stage".into())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .overflow_hidden()
                    .cursor(if self.drag.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
                    .on_scroll(cx.listener(|viewer, event, _, cx| viewer.wheel(event, cx)))
                    .child(super::pinch_zoom(cx.listener(|viewer, event: &gpui::PinchEvent, _, cx| {
                        viewer.zoom(Zoom::Factor(1. + event.delta), Some(event.position), cx);
                    })))
                    .on_any_mouse_down(cx.listener(|viewer, event, _, cx| viewer.press(event, cx)))
                    .children(placed.zip(image).map(|((x, y, w, h), image)| {
                        div()
                            .absolute()
                            .debug_selector(|| "viewer-picture".into())
                            .left(px(x))
                            .top(px(y))
                            .w(px(w.max(1.)))
                            .h(px(h.max(1.)))
                            .child(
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

/// Videos play, and so do the clips X turns GIFs into, which keep a video's extension.
fn plays(tile: &Tile) -> bool {
    tile.kind == "video" || (tile.kind == "gif" && tile.ext != "gif")
}

/// The library's dimensions when it has them; otherwise those of what was decoded, so it never shows as a dot.
/// Items imported before EXIF orientation was read have the two swapped, which the decoded picture gives away.
fn natural_size(tile: &Tile, image: Option<&RenderImage>) -> Size {
    let decoded = image.map(|image| {
        let size = image.size(0);
        Size { w: size.width.0.max(1) as f32, h: size.height.0.max(1) as f32 }
    });
    if let (Some(w), Some(h)) = (tile.width, tile.height)
        && w > 0
        && h > 0
    {
        let sideways = decoded.is_some_and(|shown| (w > h && shown.w < shown.h) || (w < h && shown.w > shown.h));
        let (w, h) = if sideways { (h, w) } else { (w, h) };
        return Size { w: w as f32, h: h as f32 };
    }
    decoded.unwrap_or(Size { w: 1., h: 1. })
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use second_media_brain::catalog;

    use super::super::{Gallery, tests::color_pictures};

    #[gpui::test]
    #[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
    fn fitted_pictures_can_move_and_zoom_around_the_pointer(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, point, px};
        use second_media_brain::zoom::FIT;
        cx.executor().allow_parking();
        let dir = color_pictures(&[("Small", [20, 40, 60]), ("Another", [22, 33, 44])]);
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        gallery.update_in(cx, |gallery, window, cx| gallery.open_viewer("item1", window, cx));
        cx.run_until_parked();
        let transform = |cx: &mut gpui::VisualTestContext| {
            gallery.read_with(cx, |g, cx| g.viewer.as_ref().unwrap().read(cx).transform)
        };
        let at = cx.debug_bounds("viewer-stage").unwrap().center();
        let to = at + point(px(86.), px(-47.));
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            cx.simulate_mouse_down(at, button, Modifiers::none());
            cx.simulate_mouse_move(to, button, Modifiers::none());
            cx.simulate_mouse_up(to, button, Modifiers::none());
            let moved = transform(cx);
            assert_eq!((moved.x, moved.y), (86., -47.));
            cx.simulate_event(ScrollEvent {
                position: to,
                delta: ScrollDelta::Lines(point(0., 1.)),
                ..Default::default()
            });
            let zoomed = transform(cx);
            assert!(zoomed.scale > 1.);
            assert!((zoomed.x - moved.x).abs() < 0.1 && (zoomed.y - moved.y).abs() < 0.1);
            cx.simulate_keystrokes("f");
            assert_eq!(transform(cx), FIT);
        }
        cx.simulate_event(gpui::PinchEvent { position: at, delta: 0.2, ..Default::default() });
        assert!(transform(cx).scale > 1.);
        cx.simulate_keystrokes("f");
        let plus = cx.debug_bounds("viewer-in").unwrap().center();
        cx.simulate_click(plus, Modifiers::none());
        assert!(transform(cx).scale > 1.);
        cx.simulate_keystrokes("ctrl-0");
        assert_eq!(transform(cx), FIT);
        cx.simulate_event(gpui::MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        assert!(transform(cx).scale > 1.);
        cx.simulate_keystrokes("right");
        assert_eq!(transform(cx), FIT, "stepping to another image resets the camera");
    }

    #[gpui::test]
    fn the_viewer_opens_and_steps_to_the_next_item(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = color_pictures(&[("Tomato", [229, 57, 53]), ("Sky", [30, 136, 229])]);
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
        let dir = color_pictures(&[("Tomato", [229, 57, 53])]);
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        gallery.update_in(cx, |gallery, window, cx| gallery.open_viewer("item0", window, cx));
        cx.run_until_parked();
        let close = cx.debug_bounds("viewer-close").expect("the viewer shows its close button");
        cx.simulate_click(close.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| assert!(gallery.viewer.is_none()));
    }

    #[gpui::test]
    fn a_photo_recorded_sideways_shows_upright_without_a_rewrite(cx: &mut TestAppContext) {
        use second_media_brain::zoom::Size;
        cx.executor().allow_parking();
        // The library says 40×30, as it did for photos stored sideways; this one is shown taller than wide.
        let dir = color_pictures(&[("Photo", [0; 3])]);
        let photo = include_bytes!("../../tests/fixtures/orientation-6.jpg");
        std::fs::write(dir.path().join("files/Photo.png"), photo).unwrap();
        let record = dir.path().join("metadata/items/Photo.png.json");
        let before = std::fs::read(&record).unwrap();
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        gallery.update_in(cx, |gallery, window, cx| gallery.open_viewer("item0", window, cx));
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, cx| {
            let viewer = gallery.viewer.as_ref().unwrap().read(cx);
            assert_eq!(viewer.failed, None);
            let size = viewer.image.as_ref().expect("the photo was decoded").size(0);
            assert!(size.width < size.height);
            assert_eq!(viewer.geometry.unwrap().1, Size { w: 30., h: 40. });
        });
        assert_eq!(std::fs::read(record).unwrap(), before);
    }

    #[gpui::test]
    fn reload_retries_a_missing_original_in_an_open_viewer(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = color_pictures(&[("Late", [12, 34, 56])]);
        let file = dir.path().join("files/Late.png");
        let bytes = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        gallery.update_in(cx, |g, window, cx| g.open_viewer("item0", window, cx));
        cx.run_until_parked();
        let viewer = gallery.read_with(cx, |g, _| g.viewer.clone().unwrap());
        viewer.read_with(cx, |viewer, _| assert!(viewer.failed.is_some()));
        std::fs::write(file, bytes).unwrap();
        cx.simulate_keystrokes("ctrl-r");
        cx.run_until_parked();
        viewer.read_with(cx, |viewer, _| {
            assert!(viewer.failed.is_none());
            assert!(viewer.image.is_some());
        });
    }

    #[gpui::test]
    fn leaving_an_item_cancels_its_decoding(cx: &mut TestAppContext) {
        use std::sync::Arc;
        cx.executor().allow_parking();
        let dir = color_pictures(&[("Tomato", [229, 57, 53]), ("Sky", [30, 136, 229])]);
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        // The job is started but gets no turn to run until the test parks.
        let decoding = |cx: &mut gpui::VisualTestContext| {
            gallery.read_with(cx, |gallery, cx| {
                let viewer = gallery.viewer.as_ref().unwrap().read(cx);
                Arc::downgrade(viewer.decoding.as_ref().expect("the original is being decoded"))
            })
        };
        gallery.update_in(cx, |gallery, window, cx| gallery.open_viewer("item1", window, cx));
        let first = decoding(cx);
        gallery.update_in(cx, |gallery, window, cx| gallery.step_viewer(1, window, cx));
        assert_eq!(first.strong_count(), 0, "stepping on cancels the item left behind");
        let second = decoding(cx);
        assert_eq!(second.strong_count(), 1);
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, cx| {
            let viewer = gallery.viewer.as_ref().unwrap().read(cx);
            assert_eq!((viewer.id(), viewer.image.is_some(), &viewer.failed), ("item0", true, &None));
            assert!(viewer.decoding.is_none());
        });
        gallery.update_in(cx, |gallery, window, cx| gallery.open_viewer("item1", window, cx));
        let third = decoding(cx);
        gallery.update(cx, |gallery, cx| gallery.close_viewer(cx));
        assert_eq!(third.strong_count(), 0, "closing the viewer cancels too");
    }
}
