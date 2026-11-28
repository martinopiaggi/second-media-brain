use std::collections::{BTreeMap, HashMap};

use abacus_core::{BoardSpot, BoardView};
use abacus_desktop::{catalog::Tile, thumbs::Level};
use gpui::{
    Context, CursorStyle, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ScrollDelta,
    ScrollEvent, Subscription, WeakEntity, Window, div, img, prelude::*, px, rgb,
};

use super::{Gallery, INSPECTOR, SIDEBAR, STATUS, TOOLBAR, command, menu::MenuKind, read, theme::*, thumbs::Thumbs};

const MIN_ZOOM: f64 = 0.08;
const MAX_ZOOM: f64 = 4.0;
const COLUMN: f64 = 240.0;
const GUTTER: f64 = 16.0;
const PARK_GAP: f64 = 64.0;
/// The smallest an image can be resized to, as in the web app.
const MIN_SPOT: f64 = 48.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// A board in the web app's shape: a spot per image in board coordinates, and a camera that draws board point `p`
/// at `view + p * scale`. A folder's board is saved on the folder; a board of picked items is not, as in the web app.
pub struct Board {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    folder: Option<String>,
    ids: Vec<String>,
    /// None until the first frame, which fits every image in view.
    view: Option<(f64, f64, f64)>,
    spots: HashMap<String, Spot>,
    z_order: Vec<String>,
    mode: String,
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
        let ids: Vec<String> = members.iter().map(|tile| tile.id.clone()).collect();
        let saved = saved.unwrap_or_else(|| abacus_core::Board {
            mode: "free".into(),
            view: None,
            spots: BTreeMap::new(),
            z_order: Vec::new(),
            extra: Default::default(),
        });
        let mut spots: HashMap<String, Spot> = saved
            .spots
            .iter()
            .map(|(id, spot)| (id.clone(), Spot { x: spot.x, y: spot.y, w: spot.w, h: spot.h }))
            .collect();
        let incoming: Vec<&Tile> = members.iter().filter(|tile| !spots.contains_key(&tile.id)).collect();
        let placed: Vec<Spot> = ids.iter().filter_map(|id| spots.get(id).copied()).collect();
        for (tile, spot) in incoming.iter().zip(park_beside(&placed, waterfall(&incoming))) {
            spots.insert(tile.id.clone(), spot);
        }
        let mut subscriptions = vec![cx.observe(&thumbs, |_, _, cx| cx.notify())];
        if let Some(entity) = gallery.upgrade() {
            subscriptions.push(cx.observe(&entity, |_, _, cx| cx.notify()));
        }
        Board {
            gallery,
            thumbs,
            folder,
            ids,
            view: saved.view.map(|view| (view.x, view.y, view.s)),
            spots,
            z_order: saved.z_order,
            mode: saved.mode,
            extra: saved.extra,
            dragging: None,
            resizing: None,
            last: None,
            changed: false,
            planned: false,
            _subscriptions: subscriptions,
        }
    }

    /// The board to save, if it changed since it was last saved. Spots of images that left the folder stay, as the
    /// web app keeps them, so bringing an image back puts it where it was.
    pub fn take_changes(&mut self) -> Option<(String, abacus_core::Board)> {
        if !self.changed {
            return None;
        }
        self.changed = false;
        let folder = self.folder.clone()?;
        let spots = self
            .spots
            .iter()
            .map(|(id, spot)| {
                (
                    id.clone(),
                    BoardSpot {
                        x: round(spot.x, 10.),
                        y: round(spot.y, 10.),
                        w: round(spot.w, 10.),
                        h: round(spot.h, 10.),
                    },
                )
            })
            .collect();
        let view = self.view.map(|(x, y, s)| BoardView { x: round(x, 10.), y: round(y, 10.), s: round(s, 1000.) });
        let board = abacus_core::Board {
            mode: self.mode.clone(),
            view,
            spots,
            z_order: self.z_order.clone(),
            extra: self.extra.clone(),
        };
        Some((folder, board))
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some((folder, board)) = self.take_changes() {
            let _ = self.gallery.update(cx, |gallery, cx| {
                gallery.save_board(&folder, &board);
                cx.notify();
            });
        }
    }

    fn mouse_down(&mut self, item: Option<String>, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.last = Some((event.position.x.as_f32(), event.position.y.as_f32()));
        self.dragging = item.clone();
        let additive = command(&event.modifiers) || event.modifiers.shift;
        match item {
            Some(id) => {
                self.z_order.retain(|have| have != &id);
                self.z_order.push(id.clone());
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
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(entity) = self.gallery.upgrade() else { return div().id("board") };
        let viewport = window.viewport_size();
        let inspector = if entity.read(cx).inspector_open() { INSPECTOR } else { 0. };
        let size = (
            (viewport.width.as_f32() - SIDEBAR - inspector).max(200.) as f64,
            (viewport.height.as_f32() - TOOLBAR - STATUS).max(200.) as f64,
        );
        let (x, y, scale) =
            *self.view.get_or_insert_with(|| fit_view(self.ids.iter().filter_map(|id| self.spots.get(id)), size));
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
        let rank: HashMap<&String, usize> = self.z_order.iter().enumerate().map(|(rank, id)| (id, rank + 1)).collect();
        let mut order: Vec<&String> = self.ids.iter().collect();
        order.sort_by_key(|id| rank.get(id).copied().unwrap_or(0));
        let items: Vec<_> = order
            .into_iter()
            .enumerate()
            .filter_map(|(n, id)| self.spots.get(id).map(|spot| (n, id.clone(), *spot)))
            .map(|(n, id, spot)| {
                let selected = gallery.selection.contains(&id);
                let (down, menu, resize) = (id.clone(), id.clone(), id.clone());
                div()
                    .id(("board-item", n))
                    .absolute()
                    .left(px((x + spot.x * scale) as f32))
                    .top(px((y + spot.y * scale) as f32))
                    .w(px((spot.w * scale) as f32))
                    .h(px((spot.h * scale) as f32))
                    .bg(rgb(RAISED))
                    .cursor_pointer()
                    .when_some(thumbs.picture(&id).cloned(), |item, image| {
                        item.child(img(image).size_full().object_fit(ObjectFit::Cover))
                    })
                    .when(selected, |item| item.border_2().border_color(rgb(ACCENT)))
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
                    .when(selected, |item| {
                        item.child(
                            div()
                                .id(("board-resize", n))
                                .absolute()
                                .right_0()
                                .bottom_0()
                                .size(px(14.))
                                .bg(rgb(ACCENT))
                                .cursor(CursorStyle::ResizeUpLeftDownRight)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |board, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        board.resizing = Some(resize.clone());
                                        board.last = Some((event.position.x.as_f32(), event.position.y.as_f32()));
                                    }),
                                ),
                        )
                    })
            })
            .collect();
        let saved = if self.folder.is_some() { "saved with the folder" } else { "not saved: a board of picked items" };

        div()
            .id("board")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(0x0e0f11))
            .on_scroll(cx.listener(|board, event: &ScrollEvent, _, cx| board.wheel(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|board, event: &MouseDownEvent, _, cx| board.mouse_down(None, event, cx)))
            .on_mouse_move(cx.listener(|board, event: &MouseMoveEvent, _, cx| board.mouse_move(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|board, _: &MouseUpEvent, _, cx| board.mouse_up(cx)))
            .children(items)
            .child(div().absolute().bottom(px(10.)).right(px(12.)).text_xs().text_color(rgb(FAINT)).child(format!(
                "{}%  \u{00b7}  drag to arrange, the blue corner to resize, the background to pan, wheel to zoom  \u{00b7}  {saved}",
                (scale * 100.).round()
            )))
    }
}

/// Columns of equal width, each image under the shortest column so far, keeping its shape.
fn waterfall(tiles: &[&Tile]) -> Vec<Spot> {
    if tiles.is_empty() {
        return Vec::new();
    }
    let columns = ((tiles.len() as f64).sqrt().ceil() as usize).clamp(1, 8);
    let mut heights = vec![0.0f64; columns];
    tiles
        .iter()
        .map(|tile| {
            let aspect = match (tile.width, tile.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => h as f64 / w as f64,
                _ => 1.0,
            };
            let h = (COLUMN * aspect).clamp(40., COLUMN * 4.);
            let column = heights.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(column, _)| column);
            let spot = Spot { x: column as f64 * (COLUMN + GUTTER), y: heights[column], w: COLUMN, h };
            heights[column] += h + GUTTER;
            spot
        })
        .collect()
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

fn fit_view<'a>(spots: impl Iterator<Item = &'a Spot>, size: (f64, f64)) -> (f64, f64, f64) {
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
    let margin = 40.;
    let scale =
        ((size.0 - margin * 2.) / (right - left)).min((size.1 - margin * 2.) / (bottom - top)).clamp(MIN_ZOOM, 1.);
    (margin - left * scale, margin - top * scale, scale)
}

fn round(value: f64, precision: f64) -> f64 {
    (value * precision).round() / precision
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_images_park_to_the_right_of_saved_ones() {
        let saved = [Spot { x: 0., y: 10., w: 100., h: 100. }];
        let parked = park_beside(&saved, vec![Spot { x: 0., y: 0., w: 50., h: 50. }]);
        assert_eq!(parked, vec![Spot { x: 164., y: 10., w: 50., h: 50. }]);
    }

    #[test]
    fn fitting_shows_every_spot() {
        let spots = [Spot { x: 0., y: 0., w: 2000., h: 1000. }];
        let (x, y, scale) = fit_view(spots.iter(), (1000., 700.));
        assert!(x + 2000. * scale <= 1000.);
        assert!(y + 1000. * scale <= 700.);
    }
}
