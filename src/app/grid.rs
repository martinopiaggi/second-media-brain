use std::collections::HashSet;

use abacus_desktop::{Direction, Rect, Tile, View, arrange, aspect, neighbor};
use gpui::{
    AnyElement, Context, ExternalDragPayload, FileDragPaths, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, SharedString, div, img, point, prelude::*, px, rgb, rgba,
};

use super::{
    BAR, DragPreview, Dragged, Gallery, INSPECTOR, PAD, SIDEBAR, STATUS, menu::MenuKind, widgets::*,
};

/// Room for the name and a line of details under each tile, when captions are on.
const CAPTION: f32 = 40.0;
/// How far beyond the visible part of the grid tiles are built and their thumbnails loaded.
const OVERSCAN: f32 = 700.0;
const SCROLLBAR: f32 = 12.0;

/// A rubber band dragged over the grid, in content coordinates. Items it touches join what was selected before.
pub(super) struct Band {
    start: (f32, f32),
    end: (f32, f32),
    before: HashSet<String>,
}

impl Gallery {
    fn grid_size(&self) -> (f32, f32) {
        let inspector = if self.inspector_open() { INSPECTOR } else { 0. };
        let width = self.viewport.0 - SIDEBAR - inspector - PAD * 2. - SCROLLBAR;
        (width.max(self.tile_size), (self.viewport.1 - BAR - STATUS).max(1.))
    }

    /// Lays out every shown item. Cheap enough to run each frame: a few thousand additions.
    pub(super) fn arrange_grid(&mut self) {
        let aspects: Vec<f32> = self.shown.iter().map(|index| aspect(&self.tiles[*index])).collect();
        let caption = if self.captions { CAPTION } else { 0. };
        let (width, _) = self.grid_size();
        let (boxes, height) = arrange(&aspects, width, self.layout, self.tile_size, caption);
        self.boxes = boxes;
        self.content_height = height;
    }

    fn scroll_top(&self) -> f32 {
        (-self.scroll.offset().y.as_f32()).max(0.)
    }

    pub(super) fn scroll_to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    /// Scrolls just enough to show the item at `place`.
    fn reveal(&self, place: usize) {
        let Some(rect) = self.boxes.get(place) else { return };
        let top = self.scroll_top();
        let (_, height) = self.grid_size();
        let (upper, lower) = (rect.y, rect.y + rect.h + PAD * 2.);
        if upper < top {
            self.scroll.set_offset(point(px(0.), px(-upper)));
        } else if lower > top + height {
            self.scroll.set_offset(point(px(0.), px(-(lower - height))));
        }
    }

    pub(super) fn move_selection(&mut self, direction: Direction, cx: &mut Context<Self>) {
        if self.shown.is_empty() {
            return;
        }
        let current = self
            .anchor
            .as_deref()
            .and_then(|anchor| self.shown.iter().position(|index| self.tiles[*index].id == anchor));
        let next = match current {
            Some(place) => neighbor(&self.boxes, place, direction).unwrap_or(place),
            None => 0,
        };
        let id = self.tiles[self.shown[next]].id.clone();
        self.select_only(&id);
        self.reveal(next);
        cx.notify();
    }

    /// Where a window position falls inside the grid's content, scrolling included.
    fn content_point(&self, position: Point<Pixels>) -> (f32, f32) {
        let origin = self.scroll.bounds().origin;
        (
            position.x.as_f32() - origin.x.as_f32() - PAD,
            position.y.as_f32() - origin.y.as_f32() + self.scroll_top() - PAD,
        )
    }

    fn band_start(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.blur(cx);
        let additive = event.modifiers.control || event.modifiers.shift || event.modifiers.platform;
        if !additive {
            self.selection.clear();
            self.anchor = None;
        }
        let at = self.content_point(event.position);
        self.band = Some(Band { start: at, end: at, before: self.selection.clone() });
        cx.notify();
    }

    fn band_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.band = None;
            return;
        }
        let at = self.content_point(event.position);
        let Some(band) = &mut self.band else { return };
        band.end = at;
        let area = band_rect(band);
        let mut selection = band.before.clone();
        for (place, rect) in self.boxes.iter().enumerate() {
            if rect.intersects(&area) {
                selection.insert(self.tiles[self.shown[place]].id.clone());
            }
        }
        self.selection = selection;
        cx.notify();
    }

    fn band_end(&mut self, cx: &mut Context<Self>) {
        if self.band.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn drag_payload(&self, ids: Vec<String>) -> Dragged {
        let files = ids.iter().filter_map(|id| self.tile(id)?.file.clone()).collect();
        Dragged { ids: std::sync::Arc::new(ids), files: std::sync::Arc::new(files) }
    }

    pub(super) fn grid(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.shown.is_empty() {
            let message = if self.query.text.is_empty() && self.query.kinds.is_empty() && self.query.min_rating == 0 {
                "Nothing here yet. Drop files on the window, or right-click to import."
            } else {
                "Nothing matches the search and filters."
            };
            return div()
                .id("grid-empty")
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(DIM))
                .child(message)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| this.open_menu(MenuKind::Grid, event.position, cx)),
                )
                .into_any_element();
        }
        let top = self.scroll_top();
        let (_, height) = self.grid_size();
        let (low, high) = (top - OVERSCAN, top + height + OVERSCAN);
        let on_screen: Vec<usize> = self
            .boxes
            .iter()
            .enumerate()
            .filter(|(_, rect)| rect.y + rect.h >= low && rect.y <= high)
            .map(|(place, _)| place)
            .collect();
        let ids: Vec<String> = on_screen.iter().map(|place| self.tiles[self.shown[*place]].id.clone()).collect();
        self.on_screen = ids.clone();
        self.want(ids, cx);

        let group = self.drag_payload(self.selected_ids());
        let tiles: Vec<AnyElement> = on_screen
            .into_iter()
            .map(|place| self.grid_tile(self.shown[place], self.boxes[place], &group, cx))
            .collect();
        let band = self.band.as_ref().map(band_rect).map(|rect| {
            div()
                .absolute()
                .left(px(PAD + rect.x))
                .top(px(PAD + rect.y))
                .w(px(rect.w))
                .h(px(rect.h))
                .border_1()
                .border_color(rgb(ACCENT))
                .bg(rgba(0x3b82f633))
        });

        div()
            .id("grid")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| this.band_start(event, cx)))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.band_move(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.band_end(cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| this.open_menu(MenuKind::Grid, event.position, cx)),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(self.content_height + PAD * 2.))
                    .children(tiles)
                    .children(band),
            )
            .into_any_element()
    }

    /// `group` is what dragging a selected tile carries: the whole selection.
    fn grid_tile(&self, index: usize, rect: Rect, group: &Dragged, cx: &mut Context<Self>) -> AnyElement {
        let tile = &self.tiles[index];
        let selected = self.selection.contains(&tile.id);
        let image = self.thumbs.ready.get(&tile.id).cloned();
        let failed = self.thumbs.failed.contains(&tile.id);
        let caption = if self.captions { CAPTION } else { 0. };
        let id = tile.id.clone();
        let menu_id = tile.id.clone();
        let dragged = if selected { group.clone() } else { self.drag_payload(vec![tile.id.clone()]) };
        let video = tile.kind == "video";

        div()
            .id(SharedString::from(tile.id.clone()))
            .absolute()
            .left(px(PAD + rect.x))
            .top(px(PAD + rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .flex_col()
            .cursor_pointer()
            .on_drag(dragged, |dragged, _, _, cx| {
                let count = dragged.ids.len();
                cx.new(|_| DragPreview { count })
            })
            .external_drag_payload(|dragged: &Dragged, _, _| {
                if dragged.files.is_empty() {
                    return None;
                }
                let files = dragged.files.iter().map(|path| (path.clone(), false));
                Some(ExternalDragPayload::Files(FileDragPaths::new(files)))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.blur(cx);
                    if event.click_count >= 2 {
                        this.open_viewer(id.clone(), window, cx);
                        return;
                    }
                    this.click_tile(&id, event.modifiers);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.blur(cx);
                    if !this.selection.contains(&menu_id) {
                        this.select_only(&menu_id);
                    }
                    this.open_menu(MenuKind::Items, event.position, cx);
                }),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(rect.h - caption))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .bg(rgb(0x1c1c1c))
                    .border_2()
                    .border_color(if selected { rgb(ACCENT) } else { rgb(0x1c1c1c) })
                    .child(match image {
                        Some(image) => img(image).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                        None => placeholder(tile, failed).into_any_element(),
                    })
                    .when(video, |frame| {
                        frame.child(
                            div()
                                .absolute()
                                .top(px(6.))
                                .left(px(6.))
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(rgba(0x000000aa))
                                .text_xs()
                                .child("\u{25b6} video"),
                        )
                    })
                    .when(tile.rating > 0 && !self.captions, |frame| {
                        frame.child(
                            div()
                                .absolute()
                                .bottom(px(4.))
                                .left(px(6.))
                                .text_xs()
                                .text_color(rgb(STAR))
                                .child("\u{2605}".repeat(tile.rating as usize)),
                        )
                    }),
            )
            .when(self.captions, |card| card.child(caption_lines(tile, selected)))
            .into_any_element()
    }

    pub(super) fn inspector_open(&self) -> bool {
        !self.selection.is_empty() || matches!(self.query.view, View::Folder(_) | View::Trash)
    }
}

fn band_rect(band: &Band) -> Rect {
    let (x0, y0) = band.start;
    let (x1, y1) = band.end;
    Rect { x: x0.min(x1), y: y0.min(y1), w: (x1 - x0).abs(), h: (y1 - y0).abs() }
}

fn placeholder(tile: &Tile, failed: bool) -> impl IntoElement + use<> {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .p(px(8.))
        .text_color(rgb(FAINT))
        .text_sm()
        .child(if failed { format!("No preview  \u{00b7}  {}", tile.ext.to_uppercase()) } else { tile.ext.to_uppercase() })
        .when(tile.kind == "bookmark", |face| face.child(div().text_xs().child(tile.name.clone())))
}

fn caption_lines(tile: &Tile, selected: bool) -> impl IntoElement + use<> {
    let dimensions = match (tile.width, tile.height) {
        (Some(w), Some(h)) => format!("  \u{00b7}  {w}\u{00d7}{h}"),
        _ => String::new(),
    };
    let stars = if tile.rating > 0 { format!("  {}", "\u{2605}".repeat(tile.rating as usize)) } else { String::new() };
    div()
        .h(px(CAPTION))
        .pt(px(4.))
        .px(px(2.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .text_xs()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .text_color(if selected { rgb(TEXT) } else { rgb(0xc8c8c8) })
                .child(tile.name.clone()),
        )
        .child(
            div()
                .text_xs()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .text_color(rgb(DIM))
                .child(format!("{}{}{}", tile.ext.to_uppercase(), dimensions, stars)),
        )
}
