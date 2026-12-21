mod controls;
mod interaction;
mod wobble;

pub use interaction::Action;
use interaction::{Gesture, History, Tool};

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
};

use gpui::{
    Bounds, Context, CursorStyle, Entity, EventEmitter, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Pixels, Point, RenderImage, ScrollEvent, Subscription, WeakEntity, Window, div, img, prelude::*, px,
    size,
};
use second_media_brain::{
    catalog::Tile,
    decode::{self, Fit},
    layout::{self, LAYOUT_GAP, Layout, TileSize},
    thumbs::Level,
};
use second_media_brain_core::{BoardSpot, BoardView};

use super::{
    Gallery, command,
    menu::MenuKind,
    read,
    theme::*,
    thumbs::{Thumbs, to_image},
};

const MIN_ZOOM: f64 = 0.08;
const MAX_ZOOM: f64 = 4.0;
/// The most fitting the board to the window enlarges it, as in the web app.
const MAX_FIT: f64 = 1.5;
const PARK_GAP: f64 = 64.0;
/// The smallest an image can be resized to, as in the web app.
const MIN_SPOT: f64 = 48.0;
/// Room around the stage where images are drawn although just out of sight, so panning doesn't reveal holes.
const CULL_MARGIN: f32 = 200.;
/// The sizes originals are decoded at once the board is zoomed past its thumbnails, so each step of the wheel
/// doesn't decode again.
const DETAIL_EDGES: [u32; 7] = [512, 768, 1024, 1536, 2048, 3072, 4096];
/// Decoding an original keeps a core busy and can hold a hundred megabytes for a moment: a few at a time.
const DETAIL_DECODES: usize = 3;
/// Decoded originals a board keeps, the least recently shown leaving first.
const DETAIL_BUDGET: usize = 768 << 20;

/// Where a board is drawn: beside the gallery's panels, or alone in a window that floats over other programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Gallery,
    Window,
}

pub enum BoardEvent {
    /// The board asked to float in a window of its own.
    Float,
    /// A gesture or undo changed the layout without going through the gallery toolbar.
    Layout,
    /// A right-click on a floating board, after selecting the image under it if any.
    Menu(Point<Pixels>),
}

/// How a board arranges its images: laid out as a waterfall or a grid, or each where it was put by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Waterfall,
    Grid,
    Free,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Waterfall, Mode::Grid, Mode::Free];

    /// As the library stores it. Anything else is a free board, as the web app reads it.
    fn parse(stored: &str) -> Mode {
        match stored {
            "masonry" => Mode::Waterfall,
            "grid" => Mode::Grid,
            _ => Mode::Free,
        }
    }

    fn stored(self) -> &'static str {
        match self {
            Mode::Waterfall => "masonry",
            Mode::Grid => "grid",
            Mode::Free => "free",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Waterfall => "Waterfall",
            Mode::Grid => "Grid",
            Mode::Free => "Free",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Spot {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Spot {
    fn screen(&self, (x, y, scale): (f64, f64, f64)) -> Bounds<Pixels> {
        Bounds::new(
            gpui::point(px((x + self.x * scale) as f32), px((y + self.y * scale) as f32)),
            size(px((self.w * scale) as f32), px((self.h * scale) as f32)),
        )
    }
}

/// An original decoded at about the size a zoomed board shows it.
struct Detail {
    image: Option<Arc<RenderImage>>,
    /// What `image` was decoded for; nothing is shown from a smaller one once a bigger one arrives.
    edge: u32,
    /// The biggest size asked for, arrived or not.
    asked: u32,
    /// The frame it was last on screen.
    seen: u64,
    bytes: usize,
}

/// A board in the web app's shape: a camera that draws board point `p` at `view + p * scale`, and the images laid
/// out by the mode, or, on a free board, each at its spot. A folder's board is saved on the folder; a board of picked
/// items is not, as in the web app.
pub struct Board {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    place: Place,
    folder: Option<String>,
    ids: Vec<String>,
    sizes: Vec<TileSize>,
    rating_strength: u8,
    /// Each image's original and its longest side, for the images that have one.
    originals: HashMap<String, (PathBuf, u32)>,
    /// The gallery's revision when the images were last compared with it.
    revision: u64,
    mode: Mode,
    /// Where images were put by hand or last saved. A free board shows them; the others keep them for when it is
    /// free again, as the web app does, and so do images that left the folder, for when they come back.
    spots: HashMap<String, Spot>,
    z_order: Vec<String>,
    /// None until a frame fits every image in view.
    view: Option<(f64, f64, f64)>,
    /// Where the board is drawn in its window at the last frame: the layout is as wide as the room it has.
    stage: Bounds<Pixels>,
    show_selection: bool,
    extra: serde_json::Map<String, serde_json::Value>,
    details: HashMap<String, Detail>,
    detail_bytes: usize,
    decoding: usize,
    frame: u64,
    tool: Tool,
    snap: bool,
    gesture: Option<Gesture>,
    history: History,
    wobble: Option<wobble::Wobble>,
    warped: [Vec<Arc<RenderImage>>; 2],
    changed: bool,
    planned: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BoardEvent> for Board {}

impl Board {
    pub fn new(
        gallery: WeakEntity<Gallery>,
        thumbs: Entity<Thumbs>,
        folder: Option<String>,
        members: Vec<Tile>,
        saved: Option<second_media_brain_core::Board>,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Self {
        // A folder's board starts free, a board of picked items as a waterfall, as in the web app.
        let first = if folder.is_some() { "free" } else { "masonry" };
        let saved = saved.unwrap_or_else(|| second_media_brain_core::Board {
            mode: first.into(),
            view: None,
            spots: BTreeMap::new(),
            z_order: Vec::new(),
            extra: Default::default(),
        });
        let spots = saved
            .spots
            .iter()
            .map(|(id, spot)| (id.clone(), Spot { x: spot.x, y: spot.y, w: spot.w, h: spot.h }))
            .collect();
        let mut subscriptions = vec![cx.observe(&thumbs, |_, _, cx| cx.notify())];
        // Boards are made while the gallery is busy making them, so it isn't read here: the first change compares.
        if let Some(entity) = gallery.upgrade() {
            subscriptions.push(cx.observe(&entity, |board, gallery, cx| {
                board.follow(gallery.read(cx));
                cx.notify();
            }));
        }
        subscriptions.push(cx.on_release(|board, cx| {
            let mut images: Vec<_> = board.details.drain().filter_map(|(_, detail)| detail.image).collect();
            images.extend(board.warped.iter_mut().flat_map(|frames| frames.drain(..)));
            board.thumbs.update(cx, |thumbs, _| images.into_iter().for_each(|image| thumbs.discard(image)));
        }));
        Board {
            gallery,
            thumbs,
            place,
            folder,
            ids: members.iter().map(|tile| tile.id.clone()).collect(),
            sizes: members.iter().map(TileSize::from).collect(),
            rating_strength: 100,
            originals: members.iter().filter_map(original).collect(),
            revision: 0,
            mode: Mode::parse(&saved.mode),
            spots,
            z_order: saved.z_order,
            view: saved
                .view
                .filter(|v| {
                    place == Place::Gallery && v.s > 0. && v.s.is_finite() && v.x.is_finite() && v.y.is_finite()
                })
                .map(|v| (v.x, v.y, v.s.clamp(MIN_ZOOM, MAX_ZOOM))),
            stage: Bounds::new(Point::default(), size(px(1200.), px(800.))),
            show_selection: true,
            extra: saved.extra,
            details: HashMap::new(),
            detail_bytes: 0,
            decoding: 0,
            frame: 0,
            tool: Tool::Select,
            snap: false,
            gesture: None,
            history: History::default(),
            wobble: None,
            warped: Default::default(),
            changed: false,
            planned: false,
            _subscriptions: subscriptions,
        }
    }

    /// Keeps up with the library: a folder's board shows what is in the folder now, pictures added since parked
    /// beside the others; a board of picked items loses those that were trashed or deleted.
    fn follow(&mut self, gallery: &Gallery) {
        if gallery.revision == self.revision {
            return;
        }
        self.revision = gallery.revision;
        let members: Vec<&Tile> = match &self.folder {
            Some(folder) => {
                let mut members: Vec<&Tile> = gallery
                    .tiles
                    .iter()
                    .filter(|tile| tile.trashed.is_none() && tile.is_visual() && tile.folders.contains(folder))
                    .collect();
                members.sort_by(|a, b| a.created.cmp(&b.created).then(a.id.cmp(&b.id)));
                members
            }
            None => self.ids.iter().filter_map(|id| gallery.tile(id)).filter(|tile| tile.trashed.is_none()).collect(),
        };
        let sizes: Vec<_> = members.iter().copied().map(TileSize::from).collect();
        if members.len() == self.ids.len() && members.iter().zip(&self.ids).all(|(tile, id)| &tile.id == id) {
            if sizes != self.sizes {
                self.refit_waterfall();
            }
            self.sizes = sizes;
            return;
        }
        // Don't commit a gesture against a changed membership or resurrect old members via undo.
        self.gesture = None;
        self.wobble = None;
        self.history = History::default();
        self.ids = members.iter().map(|tile| tile.id.clone()).collect();
        self.sizes = sizes;
        self.originals = members.iter().copied().filter_map(original).collect();
    }

    pub fn folder(&self) -> Option<&str> {
        self.folder.as_deref()
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    #[cfg(test)]
    pub(super) fn is_wobbling(&self) -> bool {
        self.wobble.is_some()
    }

    pub fn is_dragging(&self) -> bool {
        self.gesture.is_some()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The board as it stands, to carry into another window: a board of picked items is saved nowhere else.
    pub fn snapshot(&self) -> second_media_brain_core::Board {
        let mut spots = self.spots.clone();
        if self.mode == Mode::Free {
            spots.extend(self.ids.iter().cloned().zip(self.boxes()));
        }
        let spots = spots
            .into_iter()
            .map(|(id, spot)| {
                let spot = BoardSpot {
                    x: round(spot.x, 10.),
                    y: round(spot.y, 10.),
                    w: round(spot.w, 10.),
                    h: round(spot.h, 10.),
                };
                (id, spot)
            })
            .collect();
        let view = self.view.map(|(x, y, s)| BoardView { x: round(x, 10.), y: round(y, 10.), s: round(s, 1000.) });
        second_media_brain_core::Board {
            mode: self.mode.stored().into(),
            view,
            spots,
            z_order: self.z_order.clone(),
            extra: self.extra.clone(),
        }
    }

    /// The board to save, if it changed since it was last saved.
    pub fn take_changes(&mut self) -> Option<(String, second_media_brain_core::Board)> {
        if !self.changed {
            return None;
        }
        self.changed = false;
        Some((self.folder.clone()?, self.snapshot()))
    }

    fn boxes(&self) -> Vec<Spot> {
        arrange(
            self.mode,
            &self.ids,
            &self.sizes,
            &self.spots,
            self.stage.size.width.as_f32() as f64,
            self.rating_strength,
        )
    }

    fn refit_waterfall(&mut self) {
        if self.mode == Mode::Waterfall && self.view == Some(fit_view(&self.boxes(), self.stage_size(), MAX_FIT)) {
            self.view = None;
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some((folder, board)) = self.take_changes() {
            let _ = self.gallery.update(cx, |gallery, cx| {
                gallery.save_board(&folder, &board);
                cx.notify();
            });
        }
    }

    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if mode == self.mode {
            return;
        }
        self.wobble = None;
        self.checkpoint();
        self.mode = mode;
        self.view = None;
        self.changed = true;
        self.save(cx);
        cx.notify();
    }

    pub fn refit(&mut self, cx: &mut Context<Self>) {
        self.wobble = None;
        self.view = None;
        self.changed = true;
        cx.notify();
    }

    /// Zooms onto one image, as big as the stage allows.
    fn focus(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(at) = self.ids.iter().position(|have| have == id) else { return };
        let Some(spot) = self.boxes().get(at).copied() else { return };
        self.view = Some(fit_view(&[spot], self.stage_size(), MAX_ZOOM));
        self.changed = true;
        cx.notify();
    }

    fn stage_size(&self) -> (f64, f64) {
        (self.stage.size.width.as_f32() as f64, self.stage.size.height.as_f32() as f64)
    }

    /// The floating window owns the canvas. On a Wayland layer its origin needn't be (0, 0).
    pub(super) fn set_window_stage(&mut self, bounds: Bounds<Pixels>, editing: bool) {
        self.stage = bounds;
        self.show_selection = editing;
    }

    fn double_click(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.place {
            Place::Window => self.focus(id, cx),
            Place::Gallery => {
                let id = id.to_string();
                let _ = self.gallery.update(cx, |gallery, cx| gallery.open_viewer(&id, window, cx));
            }
        }
    }

    fn right_click(&mut self, item: Option<String>, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(id) = &item {
            let _ = self.gallery.update(cx, |gallery, cx| {
                if !gallery.selection.contains(id) {
                    gallery.select_only(id, cx);
                }
            });
        }
        match (self.place, item) {
            (Place::Window, _) => cx.emit(BoardEvent::Menu(position)),
            (Place::Gallery, Some(_)) => {
                let _ = self.gallery.update(cx, |gallery, cx| gallery.open_menu(MenuKind::Items, position, cx));
            }
            (Place::Gallery, None) => {
                let _ = self.gallery.update(cx, |gallery, cx| gallery.open_menu(MenuKind::Board, position, cx));
            }
        }
    }

    /// Asks for the originals of images shown bigger than their thumbnails hold, at the next size up, and lets go of
    /// the least recently shown once they outgrow the budget. `shown` pairs an image with its longest side on screen,
    /// in device pixels.
    fn want_details(&mut self, shown: Vec<(String, f32)>, cx: &mut Context<Self>) {
        self.frame += 1;
        let thumbs = self.thumbs.read(cx);
        let mut asks = Vec::new();
        for (id, pixels) in shown {
            let Some((path, longest)) = self.originals.get(&id) else { continue };
            let held = thumbs.sharp(&id).map_or(224., |image| {
                let size = image.size(0);
                size.width.0.max(size.height.0) as f32
            });
            if let Some(detail) = self.details.get_mut(&id) {
                detail.seen = self.frame;
            }
            if pixels <= held * 1.2 || (*longest as f32) <= held * 1.05 {
                continue;
            }
            let edge = DETAIL_EDGES.into_iter().find(|&edge| edge as f32 >= pixels).unwrap_or(4096).min(*longest);
            let asked = self.details.get(&id).map_or(0, |detail| detail.edge.max(detail.asked));
            if asked < edge && self.decoding + asks.len() < DETAIL_DECODES {
                asks.push((id, path.clone(), edge));
            }
        }
        for (id, path, edge) in asks {
            let frame = self.frame;
            let detail = self.details.entry(id.clone()).or_insert(Detail {
                image: None,
                edge: 0,
                asked: 0,
                seen: frame,
                bytes: 0,
            });
            detail.asked = edge;
            self.decoding += 1;
            let task = cx
                .background_executor()
                .spawn(async move { decode::decode_file(&path, Fit::Edge(edge)).ok().and_then(to_image) });
            cx.spawn(async move |board, cx| {
                let image = task.await;
                let _ = board.update(cx, |board, cx| board.detail_arrived(&id, edge, image, cx));
            })
            .detach();
        }
    }

    fn detail_arrived(&mut self, id: &str, edge: u32, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        self.decoding = self.decoding.saturating_sub(1);
        let (Some(image), Some(detail)) = (image, self.details.get_mut(id)) else { return };
        if edge <= detail.edge {
            self.thumbs.update(cx, |thumbs, _| thumbs.discard(image));
            return;
        }
        let size = image.size(0);
        let bytes = size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4;
        self.detail_bytes = self.detail_bytes + bytes - detail.bytes;
        detail.bytes = bytes;
        detail.edge = edge;
        if let Some(old) = detail.image.replace(image) {
            self.thumbs.update(cx, |thumbs, _| thumbs.discard(old));
        }
        self.evict_details(cx);
        cx.notify();
    }

    fn evict_details(&mut self, cx: &mut Context<Self>) {
        if self.detail_bytes <= DETAIL_BUDGET {
            return;
        }
        let mut oldest: Vec<(u64, String)> = self
            .details
            .iter()
            .filter(|(_, detail)| detail.image.is_some() && detail.seen < self.frame)
            .map(|(id, detail)| (detail.seen, id.clone()))
            .collect();
        oldest.sort_unstable();
        let mut freed = Vec::new();
        for (_, id) in oldest {
            if self.detail_bytes <= DETAIL_BUDGET / 5 * 4 {
                break;
            }
            if let Some(detail) = self.details.remove(&id) {
                self.detail_bytes -= detail.bytes;
                freed.extend(detail.image);
            }
        }
        self.thumbs.update(cx, |thumbs, _| freed.into_iter().for_each(|image| thumbs.discard(image)));
    }
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(entity) = self.gallery.upgrade() else { return div().id("board") };
        let in_gallery = self.place == Place::Gallery;
        if in_gallery {
            self.stage = entity.read(cx).stage_bounds(window);
        }
        let prefs = &entity.read(cx).prefs;
        let strength = prefs.waterfall_strength();
        if self.rating_strength != strength {
            self.refit_waterfall();
            self.rating_strength = strength;
        }
        self.advance_wobble(prefs.wobbly_windows, window);
        let boxes = self.display_boxes();
        let stage = self.stage_size();
        let view = *self.view.get_or_insert_with(|| fit_view(&boxes, stage, MAX_FIT));
        let (x, y, scale) = self.gesture.as_ref().and_then(Gesture::pan).unwrap_or(view);
        let (width, height) = (self.stage.size.width.as_f32(), self.stage.size.height.as_f32());
        let on_screen = |spot: &Spot| {
            let (left, top) = ((x + spot.x * scale) as f32, (y + spot.y * scale) as f32);
            let (right, bottom) = (left + (spot.w * scale) as f32, top + (spot.h * scale) as f32);
            right > -CULL_MARGIN && left < width + CULL_MARGIN && bottom > -CULL_MARGIN && top < height + CULL_MARGIN
        };
        let shown: Vec<(String, f32)> = self
            .ids
            .iter()
            .zip(&boxes)
            .filter(|(_, spot)| on_screen(spot))
            .map(|(id, spot)| (id.clone(), (spot.w.max(spot.h) * scale) as f32 * window.scale_factor()))
            .collect();
        self.want_details(shown, cx);
        let planned = std::mem::replace(&mut self.planned, true);
        let ids = self.ids.clone();
        self.thumbs.update(cx, |thumbs, cx| {
            thumbs.begin_frame(window, cx);
            ids.iter().for_each(|id| thumbs.touch(id));
            if !planned {
                let gallery = entity.read(cx);
                thumbs.plan(ids.iter().filter_map(|id| gallery.tile(id)).map(|tile| (tile, Level::Small)));
            }
        });

        let gallery = entity.read(cx);
        let thumbs = self.thumbs.read(cx);
        let mut warped = std::mem::take(&mut self.warped[0]);
        let selected_ids = self.preview_selection().unwrap_or(&gallery.selection);
        let lifting = self.lifting();
        let rank: HashMap<&String, usize> = self.z_order.iter().enumerate().map(|(rank, id)| (id, rank + 1)).collect();
        let mut order: Vec<(&String, Spot)> = self.ids.iter().zip(boxes).filter(|(_, spot)| on_screen(spot)).collect();
        if self.mode == Mode::Free || lifting {
            order.sort_by_key(|(id, _)| (lifting && selected_ids.contains(*id), rank.get(id).copied().unwrap_or(0)));
        }
        let surface = self.wobble.as_ref().map(wobble::Wobble::surface);
        let moving = if surface.as_ref().is_some_and(|s| s.whole_window) {
            order.len()
        } else {
            order.len().min(selected_ids.len())
        };
        let items: Vec<_> = order
            .into_iter()
            .enumerate()
            .map(|(n, (id, spot))| {
                let selected = self.show_selection && selected_ids.contains(id);
                let picture = self
                    .details
                    .get(id)
                    .and_then(|detail| detail.image.clone())
                    .or_else(|| thumbs.picture(id).cloned());
                let rect = spot.screen((x, y, scale));
                let bend = surface
                    .as_ref()
                    .filter(|s| s.whole_window || selected_ids.contains(id))
                    .and_then(|s| s.picture(rect, picture.as_ref()?, selected, moving, window, &mut warped));
                let bending = bend.is_some();
                let (down, resize) = (id.clone(), id.clone());
                div()
                    .id(("board-item", n))
                    .debug_selector(move || format!("board-item-{n}").into())
                    .absolute()
                    .left(rect.origin.x)
                    .top(rect.origin.y)
                    .w(rect.size.width)
                    .h(rect.size.height)
                    .cursor(self.cursor(true))
                    .map(|item| {
                        if let Some(bend) = bend {
                            return item.child(bend);
                        }
                        item.overflow_hidden()
                            .bg(paint(RAISED))
                            .when_some(picture, |item, image| {
                                item.child(
                                    img(image)
                                        .size_full()
                                        .aspect_ratio((spot.w / spot.h) as f32)
                                        .object_fit(ObjectFit::Cover),
                                )
                            })
                            .when(selected, |item| {
                                item.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .size_full()
                                        .border_2()
                                        .border_color(paint(ACCENT)),
                                )
                            })
                    })
                    .on_any_mouse_down(cx.listener(move |board, event, window, cx| {
                        cx.stop_propagation();
                        board.press(Some(down.clone()), false, event, window, cx);
                    }))
                    .when(selected && self.tool == Tool::Select, |item| {
                        item.child(
                            div()
                                .id(("board-resize", n))
                                .debug_selector(move || format!("board-resize-{n}").into())
                                .absolute()
                                .right_0()
                                .bottom_0()
                                .size(px(13.))
                                .when(bending, |handle| handle.opacity(0.))
                                .corner(3.)
                                .bg(paint(ACCENT))
                                .border_1()
                                .border_color(paint(INK))
                                .cursor(CursorStyle::ResizeUpLeftDownRight)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |board, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        board.press(Some(resize.clone()), true, event, window, cx);
                                    }),
                                ),
                        )
                    })
            })
            .collect();
        self.warped[0] = warped;
        div()
            .id("board")
            .debug_selector(|| "board-stage".into())
            .size_full()
            .relative()
            .overflow_hidden()
            .when(in_gallery, |board| board.bg(paint(STAGE)))
            .cursor(self.cursor(false))
            .on_scroll(cx.listener(|board, event: &ScrollEvent, _, cx| {
                board.zoom_by(event.position, 1.1_f64.powf(super::zoom_steps(event.delta) as f64), cx)
            }))
            .child(super::pinch_zoom(cx.listener(|board, event: &gpui::PinchEvent, _, cx| {
                board.zoom_by(event.position, 1. + f64::from(event.delta), cx)
            })))
            .on_any_mouse_down(cx.listener(|board, event, window, cx| board.press(None, false, event, window, cx)))
            .when(in_gallery || (self.show_selection && self.snap), |board| board.child(self.grid(x, y, scale)))
            .children(items)
            .children(self.marquee())
            .child(self.tracker(cx))
            .when(self.show_selection, |board| board.child(self.palette(width, scale, cx)))
    }
}

/// An image's original and its longest side, when it has one.
fn original(tile: &Tile) -> Option<(String, (PathBuf, u32))> {
    let longest = match (tile.width, tile.height) {
        (Some(w), Some(h)) => w.max(h),
        _ => u32::MAX,
    };
    Some((tile.id.clone(), (tile.file.clone()?, longest)))
}

/// Where each image goes, in the order of `ids`. Waterfall and grid lay every image out; a free board keeps the
/// spots it has and lays out the images without one as a waterfall beside them, so nothing placed is pushed aside.
fn arrange(
    mode: Mode,
    ids: &[String],
    sizes: &[TileSize],
    spots: &HashMap<String, Spot>,
    width: f64,
    strength: u8,
) -> Vec<Spot> {
    let (width, tile) = sizing(ids.len(), width as f32);
    let lay_out = |sizes: &[TileSize], layout: Layout| -> Vec<Spot> {
        layout::arrange(sizes, width, layout, tile, 0., strength)
            .boxes
            .into_iter()
            .map(|rect| Spot { x: rect.x as f64, y: rect.y as f64, w: rect.w as f64, h: rect.h as f64 })
            .collect()
    };
    match mode {
        Mode::Waterfall => lay_out(sizes, Layout::Masonry),
        Mode::Grid => lay_out(sizes, Layout::Grid),
        Mode::Free => {
            let unplaced: Vec<_> = ids
                .iter()
                .zip(sizes)
                .filter(|(id, _)| !spots.contains_key(*id))
                .map(|(_, size)| TileSize::unrated(size.aspect))
                .collect();
            let placed: Vec<Spot> = ids.iter().filter_map(|id| spots.get(id).copied()).collect();
            let mut parked = park_beside(&placed, lay_out(&unplaced, Layout::Masonry)).into_iter();
            ids.iter().map(|id| spots.get(id).copied().or_else(|| parked.next()).unwrap_or_default()).collect()
        }
    }
}

/// One wide canvas, as the web app makes it: about as many columns as there is room for, and no more than a squarish
/// board needs, with tiles between 160 and 460 pixels wide. Returns the layout's width and the tile's.
fn sizing(count: usize, room: f32) -> (f32, f32) {
    let base = room.clamp(320., 1560.);
    let wanted = if count <= 1 { 1 } else { (count as f32 * 1.1).sqrt().ceil() as usize };
    let fits = (((base + LAYOUT_GAP) / (170. + LAYOUT_GAP)).floor() as usize).max(1);
    let columns = wanted.min(fits).min(count.max(1));
    let tile = ((base - LAYOUT_GAP * (columns - 1) as f32) / columns as f32).floor().clamp(160., 460.);
    (columns as f32 * tile + LAYOUT_GAP * (columns - 1) as f32, tile)
}

/// Moves newly laid out images clear of the saved ones, to their right with tops aligned, as the web app does.
fn park_beside(occupied: &[Spot], incoming: Vec<Spot>) -> Vec<Spot> {
    if occupied.is_empty() || incoming.is_empty() {
        return incoming;
    }
    let right = occupied.iter().map(|spot| spot.x + spot.w).fold(f64::MIN, f64::max);
    let top = occupied.iter().map(|spot| spot.y).fold(f64::MAX, f64::min);
    let left = incoming.iter().map(|spot| spot.x).fold(f64::MAX, f64::min);
    let high = incoming.iter().map(|spot| spot.y).fold(f64::MAX, f64::min);
    let (dx, dy) = (right + PARK_GAP - left, top - high);
    incoming.into_iter().map(|spot| Spot { x: spot.x + dx, y: spot.y + dy, ..spot }).collect()
}

/// The spots in view and centred, with a margin, enlarged no more than `largest`.
fn fit_view(spots: &[Spot], (width, height): (f64, f64), largest: f64) -> (f64, f64, f64) {
    let (mut left, mut top, mut right, mut bottom) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for spot in spots {
        left = left.min(spot.x);
        top = top.min(spot.y);
        right = right.max(spot.x + spot.w);
        bottom = bottom.max(spot.y + spot.h);
    }
    if left > right {
        return (0., 0., 1.);
    }
    let margin: f64 = if width < 620. { 20. } else { 56. };
    let (w, h) = ((right - left).max(1.), (bottom - top).max(1.));
    // Leave room for the tool strip and floating title bar without moving the view on hover.
    let above = margin.max(40.);
    let below = 64.;
    let usable = (height - above - below).max(1.);
    let scale = ((width - margin * 2.) / w).min(usable / h).clamp(MIN_ZOOM, largest);
    ((width - w * scale) / 2. - left * scale, above + (usable - h * scale) / 2. - top * scale, scale)
}

fn round(value: f64, precision: f64) -> f64 {
    (value * precision).round() / precision
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(count: usize) -> Vec<String> {
        (0..count).map(|n| format!("i{n}")).collect()
    }

    fn overlap(a: &Spot, b: &Spot) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    #[test]
    fn waterfall_and_grid_lay_every_image_out_apart() {
        let ids = ids(7);
        let mut sizes = [1., 0.5, 2., 1., 0.75, 1.5, 1.].map(TileSize::unrated);
        sizes[0].rating = 5;
        sizes[1].rating = 1;
        for mode in [Mode::Waterfall, Mode::Grid] {
            let boxes = arrange(mode, &ids, &sizes, &HashMap::new(), 1200., 100);
            assert_eq!(boxes.len(), 7);
            for (at, a) in boxes.iter().enumerate() {
                assert!(boxes[at + 1..].iter().all(|b| !overlap(a, b)), "{mode:?}");
            }
        }
        let waterfall = arrange(Mode::Waterfall, &ids, &sizes, &HashMap::new(), 1200., 100);
        assert!(waterfall[0].w > waterfall[2].w && waterfall[2].w > waterfall[1].w);
        let grid = arrange(Mode::Grid, &ids, &sizes, &HashMap::new(), 1200., 100);
        assert!(grid.iter().all(|spot| spot.w == spot.h && spot.w == grid[0].w), "a grid's cells are square");
    }

    #[test]
    fn a_free_board_keeps_its_spots_and_parks_the_rest_beside_them() {
        let ids = ids(3);
        let spots = HashMap::from([("i1".to_string(), Spot { x: 0., y: 10., w: 100., h: 100. })]);
        let sizes = [1, 0, 5].map(|rating| TileSize { aspect: 1., rating });
        let boxes = arrange(Mode::Free, &ids, &sizes, &spots, 1200., 100);
        assert_eq!(boxes[1], spots["i1"]);
        assert!(boxes[0].x >= 164. && boxes[2].x >= 164., "parked to the right, past the gap");
        assert_eq!(boxes[0].y.min(boxes[2].y), 10., "tops aligned");
        let none = arrange(Mode::Free, &ids, &sizes, &HashMap::new(), 1200., 100);
        assert_eq!(none, arrange(Mode::Waterfall, &ids, &[TileSize::unrated(1.); 3], &HashMap::new(), 1200., 100));
    }

    #[test]
    fn the_board_is_about_square_and_its_tiles_stay_useful() {
        assert_eq!(sizing(1, 1200.), (460., 460.));
        let (width, tile) = sizing(9, 1200.);
        assert_eq!(((width + LAYOUT_GAP) / (tile + LAYOUT_GAP)).round(), 4., "nine images in four columns");
        let (_, tile) = sizing(500, 1200.);
        assert!(tile >= 160., "never smaller than 160");
    }

    #[test]
    fn modes_read_and_write_as_the_web_app_stores_them() {
        for mode in Mode::ALL {
            assert_eq!(Mode::parse(mode.stored()), mode);
        }
        assert_eq!(Mode::parse("spiral"), Mode::Free);
    }

    #[test]
    fn new_images_park_to_the_right_of_saved_ones() {
        let saved = [Spot { x: 0., y: 10., w: 100., h: 100. }];
        let parked = park_beside(&saved, vec![Spot { x: 0., y: 0., w: 50., h: 50. }]);
        assert_eq!(parked, vec![Spot { x: 164., y: 10., w: 50., h: 50. }]);
    }

    #[test]
    fn fitting_shows_every_spot_centred() {
        let spots = [Spot { x: 0., y: 0., w: 2000., h: 1000. }];
        let (x, y, scale) = fit_view(&spots, (1000., 700.), MAX_FIT);
        assert!(x >= 0. && x + 2000. * scale <= 1000.);
        assert!(y >= 0. && y + 1000. * scale <= 700.);
        assert!((x - (1000. - 2000. * scale) / 2.).abs() < 1e-9);
        let small = [Spot { x: 0., y: 0., w: 10., h: 10. }];
        assert_eq!(fit_view(&small, (1000., 700.), MAX_FIT).2, MAX_FIT);
        assert_eq!(fit_view(&small, (1000., 700.), MAX_ZOOM).2, MAX_ZOOM, "zooming onto one image goes further");
    }
}
