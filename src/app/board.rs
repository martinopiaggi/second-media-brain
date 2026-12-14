use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
};

use gpui::{
    Bounds, Context, CursorStyle, Entity, EventEmitter, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Pixels, Point, RenderImage, ScrollDelta, ScrollEvent, Subscription, WeakEntity, Window, div, img, point,
    prelude::*, px, size,
};
use second_media_brain::{
    catalog::Tile,
    decode::{self, Fit},
    layout::{self, LAYOUT_GAP, Layout},
    thumbs::Level,
};
use second_media_brain_core::{BoardSpot, BoardView};

use super::{
    Gallery, INSPECTOR, SIDEBAR, STATUS, TOOLBAR, command,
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
    /// Height over width of each image, in the order of `ids`.
    aspects: Vec<f32>,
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
    extra: serde_json::Map<String, serde_json::Value>,
    details: HashMap<String, Detail>,
    detail_bytes: usize,
    decoding: usize,
    frame: u64,
    dragging: Option<String>,
    resizing: Option<String>,
    last: Option<(f32, f32)>,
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
            let images: Vec<_> = board.details.drain().filter_map(|(_, detail)| detail.image).collect();
            board.thumbs.update(cx, |thumbs, _| images.into_iter().for_each(|image| thumbs.discard(image)));
        }));
        Board {
            gallery,
            thumbs,
            place,
            folder,
            ids: members.iter().map(|tile| tile.id.clone()).collect(),
            aspects: members.iter().map(layout::aspect).collect(),
            originals: members.iter().filter_map(original).collect(),
            revision: 0,
            mode: Mode::parse(&saved.mode),
            spots,
            z_order: saved.z_order,
            view: saved.view.map(|view| (view.x, view.y, view.s)).filter(|_| place == Place::Gallery),
            stage: Bounds::new(Point::default(), size(px(1200.), px(800.))),
            extra: saved.extra,
            details: HashMap::new(),
            detail_bytes: 0,
            decoding: 0,
            frame: 0,
            dragging: None,
            resizing: None,
            last: None,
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
        if members.len() == self.ids.len() && members.iter().zip(&self.ids).all(|(tile, id)| &tile.id == id) {
            return;
        }
        self.ids = members.iter().map(|tile| tile.id.clone()).collect();
        self.aspects = members.iter().map(|tile| layout::aspect(tile)).collect();
        self.originals = members.iter().copied().filter_map(original).collect();
    }

    pub fn folder(&self) -> Option<&str> {
        self.folder.as_deref()
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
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
        arrange(self.mode, &self.ids, &self.aspects, &self.spots, self.stage.size.width.as_f32() as f64)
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
        self.mode = mode;
        self.view = None;
        self.changed = true;
        self.save(cx);
        cx.notify();
    }

    pub fn refit(&mut self, cx: &mut Context<Self>) {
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

    /// Where the board is drawn: what the gallery's panels leave of its window, or all of a window of its own.
    fn measure(&self, window: &Window, gallery: &Gallery) -> Bounds<Pixels> {
        let viewport = window.viewport_size();
        match self.place {
            Place::Window => Bounds::new(Point::default(), viewport),
            Place::Gallery => {
                let inspector = if gallery.inspector_open() { INSPECTOR } else { 0. };
                let width = (viewport.width.as_f32() - SIDEBAR - inspector).max(200.);
                let height = (viewport.height.as_f32() - TOOLBAR - STATUS).max(200.);
                Bounds::new(point(px(SIDEBAR), px(TOOLBAR)), size(px(width), px(height)))
            }
        }
    }

    /// Pins every image where it is before one moves: an image without a spot is laid out around those with one, and
    /// would jump as they move.
    fn pin_all(&mut self) {
        for (id, spot) in self.ids.iter().zip(self.boxes()) {
            self.spots.entry(id.clone()).or_insert(spot);
        }
    }

    fn mouse_down(&mut self, item: Option<String>, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.last = Some((event.position.x.as_f32(), event.position.y.as_f32()));
        let additive = command(&event.modifiers) || event.modifiers.shift;
        match item {
            Some(id) => {
                if self.mode == Mode::Free {
                    self.pin_all();
                    self.dragging = Some(id.clone());
                    self.z_order.retain(|have| have != &id);
                    self.z_order.push(id.clone());
                }
                let _ = self.gallery.update(cx, |gallery, cx| {
                    if additive {
                        gallery.click_tile(&id, event.modifiers, cx);
                    } else if !gallery.selection.contains(&id) {
                        gallery.select_only(&id, cx);
                    }
                });
            }
            None if event.click_count >= 2 && self.place == Place::Window => self.refit(cx),
            None if !additive => {
                let _ = self.gallery.update(cx, |gallery, cx| gallery.clear_selection(cx));
            }
            None => {}
        }
        cx.notify();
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
            (Place::Gallery, None) => {}
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(last) = self.last else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.last = None;
            self.dragging = None;
            self.resizing = None;
            return;
        }
        let Some((x, y, scale)) = self.view else { return };
        let position = (event.position.x.as_f32(), event.position.y.as_f32());
        let (dx, dy) = ((position.0 - last.0) as f64, (position.1 - last.1) as f64);
        self.last = Some(position);
        if let Some(id) = &self.resizing {
            if let Some(spot) = self.spots.get_mut(id) {
                spot.w = (spot.w + dx / scale).max(MIN_SPOT);
                spot.h = (spot.h + dy / scale).max(MIN_SPOT);
            }
        } else if self.dragging.is_some() {
            let selection = read(&self.gallery, cx).map(|gallery| gallery.selection.clone()).unwrap_or_default();
            for id in &selection {
                if let Some(spot) = self.spots.get_mut(id) {
                    spot.x += dx / scale;
                    spot.y += dy / scale;
                }
            }
        } else {
            self.view = Some((x + dx, y + dy, scale));
        }
        self.changed = true;
        cx.notify();
    }

    fn mouse_up(&mut self, cx: &mut Context<Self>) {
        self.last = None;
        self.dragging = None;
        self.resizing = None;
        self.save(cx);
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
            ScrollDelta::Lines(delta) => delta.y * 40.,
        };
        let Some((x, y, scale)) = self.view else { return };
        if delta == 0. {
            return;
        }
        let cursor = (
            (event.position.x - self.stage.origin.x).as_f32() as f64,
            (event.position.y - self.stage.origin.y).as_f32() as f64,
        );
        let next = (scale * if delta > 0. { 1.1 } else { 1. / 1.1 }).clamp(MIN_ZOOM, MAX_ZOOM);
        let world = ((cursor.0 - x) / scale, (cursor.1 - y) / scale);
        self.view = Some((cursor.0 - world.0 * next, cursor.1 - world.1 * next, next));
        self.changed = true;
        cx.notify();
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

    /// The arrangement's buttons, over the board's top left corner.
    fn tools(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let modes: Vec<(&'static str, bool, Click)> = Mode::ALL
            .into_iter()
            .map(|mode| {
                let pick: Click = Box::new(cx.listener(move |board, _, _, cx| board.set_mode(mode, cx)));
                (mode.label(), mode == self.mode, pick)
            })
            .collect();
        div()
            .absolute()
            .top(px(10.))
            .left(px(12.))
            .flex()
            .flex_row()
            .gap(px(6.))
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
            .child(segmented("board-mode", modes))
            .child(button("board-fit", "Fit", false, cx.listener(|board, _, _, cx| board.refit(cx))))
            .child(button(
                "board-float",
                "Float over other apps",
                false,
                cx.listener(|_, _, _, cx: &mut Context<Board>| cx.emit(BoardEvent::Float)),
            ))
    }
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(entity) = self.gallery.upgrade() else { return div().id("board") };
        self.stage = self.measure(window, entity.read(cx));
        let boxes = self.boxes();
        let stage = self.stage_size();
        let (x, y, scale) = *self.view.get_or_insert_with(|| fit_view(&boxes, stage, MAX_FIT));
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
                thumbs.plan(ids.iter().filter_map(|id| gallery.tile(id)), Level::Small);
            }
        });

        let gallery = entity.read(cx);
        let thumbs = self.thumbs.read(cx);
        let free = self.mode == Mode::Free;
        let rank: HashMap<&String, usize> = self.z_order.iter().enumerate().map(|(rank, id)| (id, rank + 1)).collect();
        let mut order: Vec<(&String, Spot)> = self.ids.iter().zip(boxes).filter(|(_, spot)| on_screen(spot)).collect();
        if free {
            order.sort_by_key(|(id, _)| rank.get(id).copied().unwrap_or(0));
        }
        let items: Vec<_> = order
            .into_iter()
            .enumerate()
            .map(|(n, (id, spot))| {
                let selected = gallery.selection.contains(id);
                let picture = self
                    .details
                    .get(id)
                    .and_then(|detail| detail.image.clone())
                    .or_else(|| thumbs.picture(id).cloned());
                let (down, menu, resize) = (id.clone(), id.clone(), id.clone());
                div()
                    .id(("board-item", n))
                    .absolute()
                    .left(px((x + spot.x * scale) as f32))
                    .top(px((y + spot.y * scale) as f32))
                    .w(px((spot.w * scale) as f32))
                    .h(px((spot.h * scale) as f32))
                    .overflow_hidden()
                    .bg(paint(RAISED))
                    .cursor_pointer()
                    .when_some(picture, |item, image| {
                        item.child(
                            img(image).size_full().aspect_ratio((spot.w / spot.h) as f32).object_fit(ObjectFit::Cover),
                        )
                    })
                    .when(selected, |item| item.border_2().border_color(paint(ACCENT)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |board, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if event.click_count >= 2 {
                                board.double_click(&down, window, cx);
                                return;
                            }
                            board.mouse_down(Some(down.clone()), event, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |board, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            board.right_click(Some(menu.clone()), event.position, cx);
                        }),
                    )
                    .when(selected && free, |item| {
                        item.child(
                            div()
                                .id(("board-resize", n))
                                .absolute()
                                .right_0()
                                .bottom_0()
                                .size(px(14.))
                                .bg(paint(ACCENT))
                                .cursor(CursorStyle::ResizeUpLeftDownRight)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |board, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        board.pin_all();
                                        board.resizing = Some(resize.clone());
                                        board.last = Some((event.position.x.as_f32(), event.position.y.as_f32()));
                                    }),
                                ),
                        )
                    })
            })
            .collect();
        let in_gallery = self.place == Place::Gallery;
        let how = if free {
            "drag to arrange, the corner to resize, the background to pan, wheel to zoom"
        } else {
            "drag to pan, wheel to zoom; Free arranges them by hand"
        };
        let saved = if self.folder.is_some() { "saved with the folder" } else { "not saved: a board of picked items" };

        div()
            .id("board")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(paint(STAGE))
            .on_scroll(cx.listener(|board, event: &ScrollEvent, _, cx| board.wheel(event, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|board, event: &MouseDownEvent, _, cx| board.mouse_down(None, event, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|board, event: &MouseDownEvent, _, cx| board.right_click(None, event.position, cx)),
            )
            .on_mouse_move(cx.listener(|board, event: &MouseMoveEvent, _, cx| board.mouse_move(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|board, _: &MouseUpEvent, _, cx| board.mouse_up(cx)))
            .children(items)
            .when(in_gallery, |board| {
                board.child(self.tools(cx)).child(
                    div()
                        .absolute()
                        .bottom(px(10.))
                        .right(px(12.))
                        .text_xs()
                        .text_color(paint(FAINT))
                        .child(format!("{}%  \u{00b7}  {how}  \u{00b7}  {saved}", (scale * 100.).round())),
                )
            })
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
fn arrange(mode: Mode, ids: &[String], aspects: &[f32], spots: &HashMap<String, Spot>, width: f64) -> Vec<Spot> {
    let (width, tile) = sizing(ids.len(), width as f32);
    let lay_out = |aspects: &[f32], layout: Layout| -> Vec<Spot> {
        layout::arrange(aspects, width, layout, tile, 0.)
            .boxes
            .into_iter()
            .map(|rect| Spot { x: rect.x as f64, y: rect.y as f64, w: rect.w as f64, h: rect.h as f64 })
            .collect()
    };
    match mode {
        Mode::Waterfall => lay_out(aspects, Layout::Masonry),
        Mode::Grid => lay_out(aspects, Layout::Grid),
        Mode::Free => {
            let unplaced: Vec<f32> =
                ids.iter().zip(aspects).filter(|(id, _)| !spots.contains_key(*id)).map(|(_, &aspect)| aspect).collect();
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
    let margin = if width < 620. { 20. } else { 56. };
    let (w, h) = ((right - left).max(1.), (bottom - top).max(1.));
    let scale = ((width - margin * 2.) / w).min((height - margin * 2.) / h).clamp(MIN_ZOOM, largest);
    ((width - w * scale) / 2. - left * scale, (height - h * scale) / 2. - top * scale, scale)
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
        let aspects = [1., 0.5, 2., 1., 0.75, 1.5, 1.];
        for mode in [Mode::Waterfall, Mode::Grid] {
            let boxes = arrange(mode, &ids, &aspects, &HashMap::new(), 1200.);
            assert_eq!(boxes.len(), 7);
            for (at, a) in boxes.iter().enumerate() {
                assert!(boxes[at + 1..].iter().all(|b| !overlap(a, b)), "{mode:?}");
            }
        }
        let grid = arrange(Mode::Grid, &ids, &aspects, &HashMap::new(), 1200.);
        assert!(grid.iter().all(|spot| spot.w == spot.h), "a grid's cells are square");
    }

    #[test]
    fn a_free_board_keeps_its_spots_and_parks_the_rest_beside_them() {
        let ids = ids(3);
        let spots = HashMap::from([("i1".to_string(), Spot { x: 0., y: 10., w: 100., h: 100. })]);
        let boxes = arrange(Mode::Free, &ids, &[1., 1., 1.], &spots, 1200.);
        assert_eq!(boxes[1], spots["i1"]);
        assert!(boxes[0].x >= 164. && boxes[2].x >= 164., "parked to the right, past the gap");
        assert_eq!(boxes[0].y.min(boxes[2].y), 10., "tops aligned");
        let none = arrange(Mode::Free, &ids, &[1., 1., 1.], &HashMap::new(), 1200.);
        assert_eq!(none, arrange(Mode::Waterfall, &ids, &[1., 1., 1.], &HashMap::new(), 1200.));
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
