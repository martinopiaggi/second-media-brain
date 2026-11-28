use std::collections::{BTreeMap, HashMap};

use abacus_core::{BoardSpot, BoardView};
use abacus_desktop::{Tile, View, read_board, write_board};
use gpui::{
    Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ScrollDelta, ScrollEvent,
    SharedString, Window, div, img, prelude::*, px, rgb,
};

use super::{BAR, Gallery, SIDEBAR, menu::MenuKind, thumb_source, widgets::*};

const MIN_ZOOM: f64 = 0.08;
const MAX_ZOOM: f64 = 4.0;
const COLUMN: f64 = 240.0;
const GUTTER: f64 = 16.0;
const PARK_GAP: f64 = 64.0;
/// The smallest an image can be resized to on a board, as in the web app.
const MIN_SPOT: f64 = 48.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// A board, kept in the same shape as the web app's: a spot per image in board coordinates and a camera where a
/// board point `p` is drawn at `view + p * scale` inside the board. A folder's board is saved on the folder; a
/// board of picked items is not saved, as in the web app.
pub struct Board {
    pub folder: Option<String>,
    pub ids: Vec<String>,
    view: (f64, f64, f64),
    spots: HashMap<String, Spot>,
    z_order: Vec<String>,
    mode: String,
    extra: serde_json::Map<String, serde_json::Value>,
    dragging: Option<String>,
    /// The image whose corner is being dragged to resize it.
    resizing: Option<String>,
    last: Option<(f32, f32)>,
    changed: bool,
}

impl Gallery {
    /// Closes the board, or opens one: of the selection when several items are selected, else of the folder shown.
    pub(super) fn toggle_board(&mut self, cx: &mut Context<Self>) {
        if self.board.is_some() {
            self.close_board(cx);
            return;
        }
        if self.selection.len() > 1 {
            let members: Vec<Tile> = self
                .selected_ids()
                .iter()
                .filter_map(|id| self.tile(id))
                .filter(|tile| thumb_source(tile).is_some())
                .cloned()
                .collect();
            self.open_board(None, members, None, cx);
            return;
        }
        let View::Folder(folder) = self.query.view.clone() else {
            self.status = "Select several items, or open a folder, to see them on a board".into();
            cx.notify();
            return;
        };
        let saved = match read_board(&self.library, &folder) {
            Ok(saved) => saved,
            Err(err) => {
                self.status = format!("Couldn't read the board: {err:#}");
                cx.notify();
                return;
            }
        };
        let mut members: Vec<Tile> = self
            .tiles
            .iter()
            .filter(|tile| tile.trashed.is_none() && tile.folders.contains(&folder) && thumb_source(tile).is_some())
            .cloned()
            .collect();
        members.sort_by(|a, b| a.created.cmp(&b.created).then(a.id.cmp(&b.id)));
        self.open_board(Some(folder), members, saved, cx);
    }

    fn open_board(&mut self, folder: Option<String>, members: Vec<Tile>, saved: Option<abacus_core::Board>, cx: &mut Context<Self>) {
        let ids: Vec<String> = members.iter().map(|tile| tile.id.clone()).collect();

        let mut spots: HashMap<String, Spot> = HashMap::new();
        let mut z_order = Vec::new();
        let mut view = None;
        let mut mode = "free".to_string();
        let mut extra = serde_json::Map::new();
        if let Some(saved) = saved {
            spots = saved.spots.iter().map(|(id, spot)| (id.clone(), Spot { x: spot.x, y: spot.y, w: spot.w, h: spot.h })).collect();
            z_order = saved.z_order;
            view = saved.view.map(|view| (view.x, view.y, view.s));
            mode = saved.mode;
            extra = saved.extra;
        }
        let incoming: Vec<&Tile> = members.iter().filter(|tile| !spots.contains_key(&tile.id)).collect();
        let placed: Vec<Spot> = ids.iter().filter_map(|id| spots.get(id).copied()).collect();
        for (tile, spot) in incoming.iter().zip(park_beside(&placed, waterfall(&incoming))) {
            spots.insert(tile.id.clone(), spot);
        }
        let view = view.unwrap_or_else(|| fit_view(ids.iter().filter_map(|id| spots.get(id)), self.board_size()));
        self.board = Some(Board {
            folder,
            ids,
            view,
            spots,
            z_order,
            mode,
            extra,
            dragging: None,
            resizing: None,
            last: None,
            changed: false,
        });
        self.drop_viewer();
        cx.notify();
    }

    fn close_board(&mut self, cx: &mut Context<Self>) {
        self.save_board();
        self.board = None;
        cx.notify();
    }

    /// Saves when something moved since the last save. Spots of images that left the folder stay, as the web app
    /// keeps them, so bringing an image back puts it where it was.
    pub(super) fn save_board(&mut self) {
        let Some(board) = &mut self.board else { return };
        if !board.changed {
            return;
        }
        board.changed = false;
        let spots: BTreeMap<String, BoardSpot> = board
            .spots
            .iter()
            .map(|(id, spot)| (id.clone(), BoardSpot { x: round1(spot.x), y: round1(spot.y), w: round1(spot.w), h: round1(spot.h) }))
            .collect();
        let saved = abacus_core::Board {
            mode: board.mode.clone(),
            view: Some(BoardView { x: round1(board.view.0), y: round1(board.view.1), s: round3(board.view.2) }),
            spots,
            z_order: board.z_order.clone(),
            extra: board.extra.clone(),
        };
        let Some(folder) = board.folder.clone() else { return };
        let result = write_board(&self.library, &folder, &saved);
        if let Err(err) = result {
            self.status = format!("Couldn't save the board: {err:#}");
        }
    }

    fn board_size(&self) -> (f64, f64) {
        let inspector = if self.inspector_open() { super::INSPECTOR } else { 0. };
        let (width, height) = self.viewport;
        ((width - SIDEBAR - inspector).max(200.) as f64, (height - BAR - super::STATUS).max(200.) as f64)
    }

    fn board_down(&mut self, item: Option<String>, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(board) = &mut self.board else { return };
        board.last = Some((event.position.x.as_f32(), event.position.y.as_f32()));
        board.dragging = item.clone();
        if let Some(id) = item {
            board.z_order.retain(|have| have != &id);
            board.z_order.push(id.clone());
            if event.modifiers.control || event.modifiers.shift {
                self.click_tile(&id, event.modifiers);
            } else if !self.selection.contains(&id) {
                self.select_only(&id);
            }
        } else if !event.modifiers.control && !event.modifiers.shift {
            self.selection.clear();
        }
        cx.notify();
    }

    fn board_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(board) = &mut self.board else { return };
        let Some(last) = board.last else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            board.last = None;
            board.dragging = None;
            board.resizing = None;
            return;
        }
        let position = (event.position.x.as_f32(), event.position.y.as_f32());
        let (dx, dy) = ((position.0 - last.0) as f64, (position.1 - last.1) as f64);
        board.last = Some(position);
        if let Some(id) = &board.resizing {
            let scale = board.view.2;
            if let Some(spot) = board.spots.get_mut(id) {
                spot.w = (spot.w + dx / scale).max(MIN_SPOT);
                spot.h = (spot.h + dy / scale).max(MIN_SPOT);
            }
            board.changed = true;
            cx.notify();
            return;
        }
        match &board.dragging {
            Some(_) => {
                let scale = board.view.2;
                for id in self.selection.iter() {
                    if let Some(spot) = board.spots.get_mut(id) {
                        spot.x += dx / scale;
                        spot.y += dy / scale;
                    }
                }
            }
            None => {
                board.view.0 += dx;
                board.view.1 += dy;
            }
        }
        board.changed = true;
        cx.notify();
    }

    fn board_up(&mut self, cx: &mut Context<Self>) {
        let Some(board) = &mut self.board else { return };
        board.last = None;
        board.dragging = None;
        board.resizing = None;
        self.save_board();
        cx.notify();
    }

    fn board_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(board) = &mut self.board else { return };
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
            ScrollDelta::Lines(delta) => delta.y * 40.,
        };
        if delta == 0. {
            return;
        }
        let cursor = (event.position.x.as_f32() as f64 - SIDEBAR as f64, event.position.y.as_f32() as f64 - BAR as f64);
        let (x, y, scale) = board.view;
        let next = (scale * if delta > 0. { 1.1 } else { 1. / 1.1 }).clamp(MIN_ZOOM, MAX_ZOOM);
        let world = ((cursor.0 - x) / scale, (cursor.1 - y) / scale);
        board.view = (cursor.0 - world.0 * next, cursor.1 - world.1 * next, next);
        board.changed = true;
        cx.notify();
    }

    pub(super) fn board_layer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(board) = &self.board else { return div().into_any_element() };
        let ids = board.ids.clone();
        let (x, y, scale) = board.view;
        let mut order: Vec<&String> = ids.iter().collect();
        let rank: HashMap<&String, usize> = board.z_order.iter().enumerate().map(|(rank, id)| (id, rank)).collect();
        order.sort_by_key(|id| rank.get(id).map(|rank| rank + 1).unwrap_or(0));
        let items: Vec<_> = order
            .into_iter()
            .filter_map(|id| board.spots.get(id).map(|spot| (id.clone(), *spot)))
            .map(|(id, spot)| {
                let image = self.thumbs.ready.get(&id).cloned();
                let selected = self.selection.contains(&id);
                let down_id = id.clone();
                let menu_id = id.clone();
                let resize_id = id.clone();
                div()
                    .id(SharedString::from(format!("board-{id}")))
                    .absolute()
                    .left(px((x + spot.x * scale) as f32))
                    .top(px((y + spot.y * scale) as f32))
                    .w(px((spot.w * scale) as f32))
                    .h(px((spot.h * scale) as f32))
                    .overflow_hidden()
                    .bg(rgb(0x1c1c1c))
                    .border_2()
                    .border_color(if selected { rgb(ACCENT) } else { rgb(0x1c1c1c) })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if event.click_count >= 2 {
                                this.open_viewer(down_id.clone(), window, cx);
                                return;
                            }
                            this.board_down(Some(down_id.clone()), event, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if !this.selection.contains(&menu_id) {
                                this.select_only(&menu_id);
                            }
                            this.open_menu(MenuKind::Items, event.position, cx);
                        }),
                    )
                    .child(match image {
                        Some(image) => img(image).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                        None => div().size_full().into_any_element(),
                    })
                    .when(selected, |item| {
                        item.child(
                            div()
                                .id(SharedString::from(format!("resize-{resize_id}")))
                                .absolute()
                                .right_0()
                                .bottom_0()
                                .size(px(14.))
                                .bg(rgb(ACCENT))
                                .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(board) = &mut this.board {
                                            board.resizing = Some(resize_id.clone());
                                            board.last = Some((event.position.x.as_f32(), event.position.y.as_f32()));
                                        }
                                    }),
                                ),
                        )
                    })
            })
            .collect();
        self.want(ids, cx);
        let zoom = format!("{}%", (scale * 100.).round());

        div()
            .id("board")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(0x101010))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.board_wheel(event, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| this.board_down(None, event, cx)),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.board_move(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.board_up(cx)))
            .children(items)
            .child(
                div()
                    .absolute()
                    .bottom(px(10.))
                    .right(px(12.))
                    .text_xs()
                    .text_color(rgb(DIM))
                    .child(format!("{zoom}   drag to arrange, drag the blue corner to resize, drag the background to pan, wheel to zoom, Esc to close")),
            )
            .into_any_element()
    }
}

/// Columns of equal width, each image under the shortest column so far, keeping its aspect ratio.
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
            let column = heights
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1))
                .map(|(column, _)| column)
                .unwrap_or(0);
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
    let scale = ((size.0 - margin * 2.) / (right - left))
        .min((size.1 - margin * 2.) / (bottom - top))
        .clamp(MIN_ZOOM, 1.);
    (margin - left * scale, margin - top * scale, scale)
}

fn round1(value: f64) -> f64 {
    (value * 10.).round() / 10.
}

fn round3(value: f64) -> f64 {
    (value * 1000.).round() / 1000.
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
