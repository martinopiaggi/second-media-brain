mod controls;
mod interaction;
#[cfg(test)]
mod persistence_tests;
mod wobble;

pub use interaction::Action;
pub(super) use interaction::Arrangement;
use interaction::{Gesture, Tool};

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
};

use gpui::{
    Bounds, Context, CursorStyle, Entity, EventEmitter, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Pixels, Point, RenderImage, ScrollEvent, SharedString, Subscription, WeakEntity, Window, div, img,
    prelude::*, px, size,
};
use second_media_brain::{
    catalog::Tile,
    decode::{self, Fit},
    layout::{self, LAYOUT_GAP, Layout, TileSize},
    store::SavedConflict,
    thumbs::Level,
};
use second_media_brain_core::{Board as SavedBoard, BoardSpot as Spot, BoardView};

use super::{
    Gallery, command,
    menu::MenuKind,
    read,
    theme::*,
    thumbs::{Thumbs, to_image},
};

const MIN_ZOOM: f64 = 0.08;
const MAX_ZOOM: f64 = 4.0;
const MAX_FIT: f64 = 1.5;
const PARK_GAP: f64 = 64.0;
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

fn screen_bounds(spot: Spot, (x, y, scale): (f64, f64, f64)) -> Bounds<Pixels> {
    Bounds::new(
        gpui::point(px((x + spot.x * scale) as f32), px((y + spot.y * scale) as f32)),
        size(px((spot.w * scale) as f32), px((spot.h * scale) as f32)),
    )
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

/// Folder boards persist in the library. Selection boards live only in their window.
pub struct Board {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    place: Place,
    folder: Option<String>,
    /// Original membership of a temporary board, including removed or later trashed items.
    picked: Vec<String>,
    hidden: BTreeSet<String>,
    ids: Vec<String>,
    sizes: Vec<TileSize>,
    rating_strength: u8,
    /// Each image's original and its longest side, for the images that have one.
    originals: HashMap<String, (PathBuf, u32)>,
    /// The gallery's revision when the images were last compared with it.
    revision: u64,
    mode: Mode,
    /// Preserve manual positions across layout changes and temporary removals from the folder.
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
    detail_generation: u64,
    decoding: usize,
    frame: u64,
    tool: Tool,
    snap: bool,
    gesture: Option<Gesture>,
    pub(super) version: u64,
    wobble: Option<wobble::Wobble>,
    warped: [Vec<Arc<RenderImage>>; 2],
    /// Edits the library doesn't have yet. A failed save leaves them here for the next one.
    changed: bool,
    /// Why the last save failed, until one succeeds.
    save_error: Option<SharedString>,
    pub(super) persisted: Option<SavedBoard>,
    planned: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BoardEvent> for Board {}

impl Board {
    pub fn new(
        gallery: WeakEntity<Gallery>,
        thumbs: Entity<Thumbs>,
        folder: Option<String>,
        members: Vec<&Tile>,
        saved: Option<SavedBoard>,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = vec![cx.observe(&thumbs, |_, _, cx| cx.notify())];
        // Boards are made while the gallery is busy making them, so it isn't read here: the first change compares.
        if let Some(entity) = gallery.upgrade() {
            subscriptions.push(cx.observe(&entity, |board, gallery, cx| {
                if board.revision != gallery.read(cx).revision {
                    board.sync_members(gallery.read(cx));
                    if board.place == Place::Gallery && gallery.read(cx).board.as_ref() == Some(&cx.entity()) {
                        gallery.update(cx, |gallery, cx| {
                            let count = gallery.selection.len();
                            gallery.restrict_to_board(&board.ids);
                            if count != gallery.selection.len() {
                                cx.notify();
                            }
                        });
                    }
                }
                cx.notify();
            }));
        }
        subscriptions.push(cx.on_release(|board, cx| {
            let mut images: Vec<_> = board.details.drain().filter_map(|(_, detail)| detail.image).collect();
            images.extend(board.warped.iter_mut().flat_map(|frames| frames.drain(..)));
            board.thumbs.update(cx, |thumbs, _| images.into_iter().for_each(|image| thumbs.discard(image)));
        }));
        let picked = if folder.is_none() { members.iter().map(|tile| tile.id.clone()).collect() } else { Vec::new() };
        let mut members = members;
        if let Some(layout) = &saved {
            members.retain(|tile| !layout.hidden.contains(&tile.id));
        }
        let mut board = Board {
            picked,
            hidden: BTreeSet::new(),
            gallery,
            thumbs,
            place,
            folder,
            ids: members.iter().map(|tile| tile.id.clone()).collect(),
            sizes: members.iter().copied().map(TileSize::from).collect(),
            rating_strength: 100,
            originals: members.into_iter().filter_map(original).collect(),
            revision: 0,
            mode: Mode::Waterfall,
            spots: HashMap::new(),
            z_order: Vec::new(),
            view: None,
            stage: Bounds::new(Point::default(), size(px(1200.), px(800.))),
            show_selection: true,
            extra: Default::default(),
            details: HashMap::new(),
            detail_bytes: 0,
            detail_generation: 0,
            decoding: 0,
            frame: 0,
            tool: Tool::Select,
            snap: false,
            gesture: None,
            version: 0,
            wobble: None,
            warped: Default::default(),
            changed: false,
            save_error: None,
            persisted: None,
            planned: false,
            _subscriptions: subscriptions,
        };
        board.load_layout(saved);
        board
    }

    pub(super) fn load_layout(&mut self, saved: Option<SavedBoard>) {
        self.persisted = saved;
        self.gesture = None;
        self.wobble = None;
        self.version += 1;
        self.revision = u64::MAX;
        self.hidden = self.persisted.as_ref().map(|layout| layout.hidden.clone()).unwrap_or_default();
        self.changed = false;
        self.save_error = None;
        if let Some(layout) = &self.persisted {
            self.mode = Mode::parse(&layout.mode);
            self.spots = layout.spots.iter().map(|(id, spot)| (id.clone(), *spot)).collect();
            self.z_order.clone_from(&layout.z_order);
            self.extra.clone_from(&layout.extra);
            self.view = layout
                .view
                .filter(|v| {
                    self.place == Place::Gallery && v.s > 0. && v.s.is_finite() && v.x.is_finite() && v.y.is_finite()
                })
                .map(|v| (v.x, v.y, v.s.clamp(MIN_ZOOM, MAX_ZOOM)));
        } else {
            self.mode = if self.folder.is_some() { Mode::Free } else { Mode::Waterfall };
            self.spots.clear();
            self.z_order.clear();
            self.extra.clear();
            self.view = None;
        }
    }

    pub(super) fn move_to(&mut self, place: Place) {
        self.place = place;
        self.show_selection = true;
        self.gesture = None;
        self.wobble = None;
        if place == Place::Window {
            self.view = None;
        }
    }

    fn sync_members(&mut self, gallery: &Gallery) {
        self.revision = gallery.revision;
        let mut members = match &self.folder {
            Some(folder) => gallery.folder_members(folder),
            None => gallery.visual_tiles(&self.picked),
        };
        members.retain(|tile| tile.trashed.is_none() && !self.hidden.contains(&tile.id));
        let sizes: Vec<_> = members.iter().copied().map(TileSize::from).collect();
        if members.iter().map(|tile| &tile.id).eq(&self.ids) {
            if sizes != self.sizes {
                self.refit_waterfall();
                self.sizes = sizes;
            }
            return;
        }
        // Discard the gesture, not the layout. Undo always intersects it with current membership.
        self.gesture = None;
        self.wobble = None;
        self.planned = false;
        self.ids = members.iter().map(|tile| tile.id.clone()).collect();
        self.sizes = sizes;
        self.originals = members.into_iter().filter_map(original).collect();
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

    /// The layout as it stands, including parked images that have not yet been moved.
    pub fn snapshot(&self) -> SavedBoard {
        let mut spots: BTreeMap<_, _> = self.spots.iter().map(|(id, spot)| (id.clone(), *spot)).collect();
        if self.mode == Mode::Free && self.ids.iter().any(|id| !self.spots.contains_key(id)) {
            spots.extend(self.ids.iter().cloned().zip(self.boxes()));
        }
        for spot in spots.values_mut() {
            spot.x = round(spot.x, 10.);
            spot.y = round(spot.y, 10.);
            spot.w = round(spot.w, 10.);
            spot.h = round(spot.h, 10.);
        }
        let view = self.view.map(|(x, y, s)| BoardView { x: round(x, 10.), y: round(y, 10.), s: round(s, 1000.) });
        SavedBoard {
            mode: self.mode.stored().into(),
            view,
            spots,
            z_order: self.z_order.clone(),
            hidden: self.hidden.clone(),
            extra: self.extra.clone(),
        }
    }

    pub(super) fn is_changed(&self) -> bool {
        self.changed
    }

    pub(super) fn save_error(&self) -> Option<SharedString> {
        self.save_error.clone()
    }

    /// Writes the changes to the library. False when they are still only on this board, which must then stay open.
    /// If the layout changed on disk meanwhile, the board takes it over once these changes are in a conflict copy.
    pub(super) fn flush(&mut self, gallery: &mut Gallery) -> bool {
        let Some(id) = self.folder.as_deref() else { return true };
        if !self.changed {
            return true;
        }
        let next = self.snapshot();
        let Err(err) = gallery.store.write_board(id, self.persisted.as_ref(), &next) else {
            self.persisted = Some(next);
            self.changed = false;
            if self.save_error.take().is_some() {
                gallery.status = "Board saved".into();
            }
            return true;
        };
        let problem: SharedString = format!("Couldn't save board: {err:#}").into();
        gallery.status = problem.clone();
        if err.is::<SavedConflict>()
            && let Ok(disk) = gallery.store.read_board(id)
        {
            self.load_layout(disk);
            return true;
        }
        self.save_error = Some(problem);
        false
    }

    pub(super) fn boxes(&self) -> Vec<Spot> {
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
        if self.folder.is_some() && self.changed {
            let _ = self.gallery.clone().update(cx, |gallery, cx| {
                self.flush(gallery);
                cx.notify();
            });
        }
    }

    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if mode == self.mode {
            return;
        }
        self.wobble = None;
        self.checkpoint(cx);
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
                let _ = self.gallery.update(cx, |gallery, cx| gallery.open_viewer(id, window, cx));
            }
        }
    }

    fn right_click(&mut self, item: Option<String>, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(id) = &item {
            let _ = self.gallery.update(cx, |gallery, cx| {
                if gallery.selection.contains(id) {
                    gallery.restrict_to_board(&self.ids);
                    cx.notify();
                } else {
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

    pub(super) fn reload_details(&mut self, gallery: &Gallery, cx: &mut Context<Self>) {
        self.originals = self.ids.iter().filter_map(|id| original(gallery.tile(id)?)).collect();
        self.detail_generation += 1;
        self.detail_bytes = 0;
        self.decoding = 0;
        self.thumbs.update(cx, |thumbs, _| {
            for image in self.details.drain().filter_map(|(_, detail)| detail.image) {
                thumbs.discard(image);
            }
        });
        cx.notify();
    }

    /// Asks for the originals of images shown bigger than their thumbnails hold, at the next size up, and lets go of
    /// the least recently shown once they outgrow the budget.
    fn want_details(&mut self, shown: &[(usize, Spot)], scale: f64, device_scale: f32, cx: &mut Context<Self>) {
        self.frame += 1;
        let thumbs = self.thumbs.read(cx);
        let mut asks = Vec::new();
        for &(index, spot) in shown {
            let id = &self.ids[index];
            let Some((path, longest)) = self.originals.get(id) else { continue };
            let pixels = (spot.w.max(spot.h) * scale) as f32 * device_scale;
            let held = thumbs.sharp(id).map_or(224., |image| {
                let size = image.size(0);
                size.width.0.max(size.height.0) as f32
            });
            let asked = self.details.get_mut(id).map_or(0, |detail| {
                detail.seen = self.frame;
                detail.edge.max(detail.asked)
            });
            if pixels <= held * 1.2 || (*longest as f32) <= held * 1.05 {
                continue;
            }
            let edge = DETAIL_EDGES.into_iter().find(|&edge| edge as f32 >= pixels).unwrap_or(4096).min(*longest);
            if asked < edge && self.decoding + asks.len() < DETAIL_DECODES {
                asks.push((id.clone(), path.clone(), edge));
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
            let generation = self.detail_generation;
            let task = cx
                .background_executor()
                .spawn(async move { decode::decode_file(&path, Fit::Edge(edge)).ok().and_then(to_image) });
            cx.spawn(async move |board, cx| {
                let image = task.await;
                let _ = board.update(cx, |board, cx| {
                    if generation == board.detail_generation {
                        board.detail_arrived(&id, edge, image, cx);
                    }
                });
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
        let mut order: Vec<_> = boxes.into_iter().enumerate().filter(|(_, spot)| on_screen(spot)).collect();
        self.want_details(&order, scale, window.scale_factor(), cx);
        let planned = std::mem::replace(&mut self.planned, true);
        self.thumbs.update(cx, |thumbs, cx| {
            thumbs.begin_frame(window, cx);
            self.ids.iter().for_each(|id| thumbs.touch(id));
            if !planned {
                let gallery = entity.read(cx);
                thumbs.plan(self.ids.iter().filter_map(|id| gallery.tile(id)).map(|tile| (tile, Level::Small)));
            }
        });

        let gallery = entity.read(cx);
        let thumbs = self.thumbs.read(cx);
        let mut warped = std::mem::take(&mut self.warped[0]);
        let selected_ids = self.preview_selection().unwrap_or(&gallery.selection);
        let lifting = self.lifting();
        if self.mode == Mode::Free || lifting {
            let rank: HashMap<_, _> = self.z_order.iter().enumerate().map(|(rank, id)| (id, rank + 1)).collect();
            order.sort_by_key(|&(index, _)| {
                let id = &self.ids[index];
                (lifting && selected_ids.contains(id), rank.get(id).copied().unwrap_or(0))
            });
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
            .map(|(n, (index, spot))| {
                let id = &self.ids[index];
                let selected = self.show_selection && selected_ids.contains(id);
                let picture = self
                    .details
                    .get(id)
                    .and_then(|detail| detail.image.clone())
                    .or_else(|| thumbs.picture(id).cloned());
                let rect = screen_bounds(spot, (x, y, scale));
                let bend = surface
                    .as_ref()
                    .filter(|s| s.whole_window || selected_ids.contains(id))
                    .and_then(|s| s.picture(rect, picture.as_ref()?, selected, moving, window, &mut warped));
                let bending = bend.is_some();
                let down = id.clone();
                div()
                    .id(("board-item", n))
                    .debug_selector(move || format!("board-item-{n}"))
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
                        let resize = id.clone();
                        item.child(
                            div()
                                .id(("board-resize", n))
                                .debug_selector(move || format!("board-resize-{n}"))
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

/// Keep the board roughly square, with tiles between 160 and 460 pixels wide.
fn sizing(count: usize, room: f32) -> (f32, f32) {
    let base = room.clamp(320., 1560.);
    let wanted = if count <= 1 { 1 } else { (count as f32 * 1.1).sqrt().ceil() as usize };
    let fits = (((base + LAYOUT_GAP) / (170. + LAYOUT_GAP)).floor() as usize).max(1);
    let columns = wanted.min(fits).min(count.max(1));
    let tile = ((base - LAYOUT_GAP * (columns - 1) as f32) / columns as f32).floor().clamp(160., 460.);
    (columns as f32 * tile + LAYOUT_GAP * (columns - 1) as f32, tile)
}

/// Place new images beside saved positions without moving existing images.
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
    fn board_modes_round_trip_and_unknown_modes_open_free() {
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
