use std::collections::{BTreeMap, HashMap};

use abacus_core::{BoardSpot, BoardView};
use abacus_desktop::{
    catalog::Tile,
    layout::{self, LAYOUT_GAP, Layout},
    thumbs::Level,
};
use gpui::{
    Context, CursorStyle, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ScrollDelta,
    ScrollEvent, Subscription, WeakEntity, Window, div, img, prelude::*, px,
};

use super::{Gallery, INSPECTOR, SIDEBAR, STATUS, TOOLBAR, command, menu::MenuKind, read, theme::*, thumbs::Thumbs};

const MIN_ZOOM: f64 = 0.08;
const MAX_ZOOM: f64 = 4.0;
/// The most fitting the board to the window enlarges it, as in the web app.
const MAX_FIT: f64 = 1.5;
const PARK_GAP: f64 = 64.0;
/// The smallest an image can be resized to, as in the web app.
const MIN_SPOT: f64 = 48.0;

/// How a board arranges its images: laid out as a waterfall or a grid, or each where it was put by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Waterfall,
    Grid,
    Free,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::Waterfall, Mode::Grid, Mode::Free];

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

    fn label(self) -> &'static str {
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

/// A board in the web app's shape: a camera that draws board point `p` at `view + p * scale`, and the images laid
/// out by the mode, or, on a free board, each at its spot. A folder's board is saved on the folder; a board of picked
/// items is not, as in the web app.
pub struct Board {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    folder: Option<String>,
    ids: Vec<String>,
    /// Height over width of each image, in the order of `ids`.
    aspects: Vec<f32>,
    mode: Mode,
    /// Where images were put by hand or last saved. A free board shows them; the others keep them for when it is
    /// free again, as the web app does, and so do images that left the folder, for when they come back.
    spots: HashMap<String, Spot>,
    z_order: Vec<String>,
    /// None until a frame fits every image in view.
    view: Option<(f64, f64, f64)>,
    /// The board's size on screen at the last frame: the layout is as wide as the room it has.
    stage: (f64, f64),
    extra: serde_json::Map<String, serde_json::Value>,
    dragging: Option<String>,
    resizing: Option<String>,
    last: Option<(f32, f32)>,
    changed: bool,
    planned: bool,
    _subscriptions: Vec<Subscription>,
}

impl Board {
    pub fn new(
        gallery: WeakEntity<Gallery>,
        thumbs: Entity<Thumbs>,
        folder: Option<String>,
        members: Vec<Tile>,
        saved: Option<abacus_core::Board>,
        cx: &mut Context<Self>,
    ) -> Self {
        // A folder's board starts free, a board of picked items as a waterfall, as in the web app.
        let first = if folder.is_some() { "free" } else { "masonry" };
        let saved = saved.unwrap_or_else(|| abacus_core::Board {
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
        if let Some(entity) = gallery.upgrade() {
            subscriptions.push(cx.observe(&entity, |_, _, cx| cx.notify()));
        }
        Board {
            gallery,
            thumbs,
            folder,
            ids: members.iter().map(|tile| tile.id.clone()).collect(),
            aspects: members.iter().map(layout::aspect).collect(),
            mode: Mode::parse(&saved.mode),
            spots,
            z_order: saved.z_order,
            view: saved.view.map(|view| (view.x, view.y, view.s)),
            stage: (1200., 800.),
            extra: saved.extra,
            dragging: None,
            resizing: None,
            last: None,
            changed: false,
            planned: false,
            _subscriptions: subscriptions,
        }
    }

    /// The board to save, if it changed since it was last saved.
    pub fn take_changes(&mut self) -> Option<(String, abacus_core::Board)> {
        if !self.changed {
            return None;
        }
        self.changed = false;
        let folder = self.folder.clone()?;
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
        let board = abacus_core::Board {
            mode: self.mode.stored().into(),
            view,
            spots,
            z_order: self.z_order.clone(),
            extra: self.extra.clone(),
        };
        Some((folder, board))
    }

    fn boxes(&self) -> Vec<Spot> {
        arrange(self.mode, &self.ids, &self.aspects, &self.spots, self.stage.0)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some((folder, board)) = self.take_changes() {
            let _ = self.gallery.update(cx, |gallery, cx| {
                gallery.save_board(&folder, &board);
                cx.notify();
            });
        }
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        self.view = None;
        self.changed = true;
        self.save(cx);
        cx.notify();
    }

    fn refit(&mut self, cx: &mut Context<Self>) {
        self.view = None;
        self.changed = true;
        cx.notify();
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
            None if !additive => {
                let _ = self.gallery.update(cx, |gallery, cx| gallery.clear_selection(cx));
            }
            None => {}
        }
        cx.notify();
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
        let cursor =
            (event.position.x.as_f32() as f64 - SIDEBAR as f64, event.position.y.as_f32() as f64 - TOOLBAR as f64);
        let next = (scale * if delta > 0. { 1.1 } else { 1. / 1.1 }).clamp(MIN_ZOOM, MAX_ZOOM);
        let world = ((cursor.0 - x) / scale, (cursor.1 - y) / scale);
        self.view = Some((cursor.0 - world.0 * next, cursor.1 - world.1 * next, next));
        self.changed = true;
        cx.notify();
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
    }
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(entity) = self.gallery.upgrade() else { return div().id("board") };
        let viewport = window.viewport_size();
        let inspector = if entity.read(cx).inspector_open() { INSPECTOR } else { 0. };
        self.stage = (
            (viewport.width.as_f32() - SIDEBAR - inspector).max(200.) as f64,
            (viewport.height.as_f32() - TOOLBAR - STATUS).max(200.) as f64,
        );
        let boxes = self.boxes();
        let (x, y, scale) = *self.view.get_or_insert_with(|| fit_view(&boxes, self.stage));
        let planned = std::mem::replace(&mut self.planned, true);
        let ids = self.ids.clone();
        self.thumbs.update(cx, |thumbs, cx| {
            thumbs.begin_frame(window);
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
        let mut order: Vec<(&String, Spot)> = self.ids.iter().zip(boxes).collect();
        if free {
            order.sort_by_key(|(id, _)| rank.get(id).copied().unwrap_or(0));
        }
        let items: Vec<_> = order
            .into_iter()
            .enumerate()
            .map(|(n, (id, spot))| {
                let selected = gallery.selection.contains(id);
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
                    .when_some(thumbs.picture(id).cloned(), |item, image| {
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
                                let id = down.clone();
                                let _ = board.gallery.update(cx, |gallery, cx| gallery.open_viewer(&id, window, cx));
                                return;
                            }
                            board.mouse_down(Some(down.clone()), event, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |board, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let id = menu.clone();
                            let _ = board.gallery.update(cx, |gallery, cx| {
                                if !gallery.selection.contains(&id) {
                                    gallery.select_only(&id, cx);
                                }
                                gallery.open_menu(MenuKind::Items, event.position, cx);
                            });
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
            .on_mouse_move(cx.listener(|board, event: &MouseMoveEvent, _, cx| board.mouse_move(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|board, _: &MouseUpEvent, _, cx| board.mouse_up(cx)))
            .children(items)
            .child(self.tools(cx))
            .child(
                div()
                    .absolute()
                    .bottom(px(10.))
                    .right(px(12.))
                    .text_xs()
                    .text_color(paint(FAINT))
                    .child(format!("{}%  \u{00b7}  {how}  \u{00b7}  {saved}", (scale * 100.).round())),
            )
    }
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

/// The whole board in view and centred, with a margin, enlarged no more than half again.
fn fit_view(spots: &[Spot], (width, height): (f64, f64)) -> (f64, f64, f64) {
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
    let scale = ((width - margin * 2.) / w).min((height - margin * 2.) / h).clamp(MIN_ZOOM, MAX_FIT);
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
        let (x, y, scale) = fit_view(&spots, (1000., 700.));
        assert!(x >= 0. && x + 2000. * scale <= 1000.);
        assert!(y >= 0. && y + 1000. * scale <= 700.);
        assert!((x - (1000. - 2000. * scale) / 2.).abs() < 1e-9);
        let (_, _, small) = fit_view(&[Spot { x: 0., y: 0., w: 10., h: 10. }], (1000., 700.));
        assert_eq!(small, MAX_FIT);
    }
}
