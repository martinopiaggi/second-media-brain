use std::{collections::HashSet, time::Instant};

use gpui::{
    AnyElement, Context, DispatchPhase, Entity, FocusHandle, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Subscription, WeakEntity, Window,
    canvas, div, img, prelude::*, px, rgba,
};
use second_media_brain::{
    catalog::Tile,
    layout::{self, Arrangement, Direction, Layout, Rect, TileSize},
    query::View,
    thumbs::Level,
};

use super::{
    DragChip, DraggedFolder, DraggedItems, Gallery, GalleryEvent, command, files_payload, menu::MenuKind, read,
    theme::*, thumbs::Thumbs,
};

const PAD: f32 = 16.0;
const CAPTION: f32 = 26.0;
/// Room on the right for the scrollbar.
const GUTTER: f32 = 14.0;
/// Pixels a wheel line scrolls: three lines a notch makes about a row of tiles.
const LINE: f32 = 40.0;
/// Seconds for smooth scrolling to cover two thirds of the way left: quick, but enough to follow with the eye.
const EASE: f32 = 0.05;
/// Screens of thumbnails decoded ahead in the direction of scrolling, and behind it.
const AHEAD: f32 = 3.0;
const BEHIND: f32 = 1.0;
const CARD_MIN: f32 = 150.0;
const CARD_COVER: f32 = 94.0;
const CARD_INFO: f32 = 34.0;
const CARD_GAP: f32 = 12.0;
const STRIP_MARGIN: f32 = 22.0;

/// The items of the view as tiles. It owns the scroll position, so scrolling redraws this view and nothing else.
pub struct Grid {
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    /// The gallery's: a click in the grid takes the keyboard back from text fields.
    focus: FocusHandle,
    arrangement: Arrangement,
    shape: Option<Shape>,
    origin: Point<Pixels>,
    viewport: (f32, f32),
    scale: f32,
    strip: f32,
    scroll: f32,
    target: Option<f32>,
    zoom_origin: Option<Point<Pixels>>,
    tick: Instant,
    direction: f32,
    band: Option<Band>,
    /// Where the scrollbar's thumb was grabbed, while it is dragged.
    grab: Option<f32>,
    press: Option<Press>,
    pointer: Point<Pixels>,
    plan: Option<Plan>,
    warmed: Option<(u64, Level)>,
    bench: Option<Bench>,
    _subscriptions: [Subscription; 3],
}

/// What the arrangement was computed from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shape {
    revision: u64,
    width: u32,
    layout: Layout,
    tile: u32,
    rating_strength: u8,
    captions: bool,
}

/// What the thumbnail plan was made for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    first: usize,
    last: usize,
    down: bool,
    scale: f32,
    generation: u64,
    shape: Shape,
}

/// A rubber band, in content coordinates. What it touches joins what was selected before it started.
struct Band {
    start: (f32, f32),
    end: (f32, f32),
    before: HashSet<String>,
}

/// A button pressed on a tile: released without moving, it is a click.
struct Press {
    id: String,
    modifiers: gpui::Modifiers,
    at: Point<Pixels>,
    moved: bool,
}

impl Grid {
    pub fn new(gallery: &Entity<Gallery>, thumbs: Entity<Thumbs>, focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.observe(gallery, |_, _, cx| cx.notify()),
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.subscribe(gallery, |this, _, event: &GalleryEvent, cx| this.on_gallery(event, cx)),
        ];
        Grid {
            gallery: gallery.downgrade(),
            thumbs,
            focus,
            arrangement: Arrangement::default(),
            shape: None,
            origin: Point::default(),
            viewport: (800., 600.),
            scale: 1.,
            strip: 0.,
            scroll: 0.,
            target: None,
            zoom_origin: None,
            tick: Instant::now(),
            direction: 1.,
            band: None,
            grab: None,
            press: None,
            pointer: Point::default(),
            plan: None,
            warmed: None,
            bench: Bench::start(cx),
            _subscriptions: subscriptions,
        }
    }

    pub fn neighbor(&self, place: usize, direction: Direction) -> Option<usize> {
        layout::neighbor(&self.arrangement.boxes, place, direction)
    }

    pub fn scroll_by_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let page = self.viewport.1 * 0.9;
        let goal = match key {
            "pagedown" => self.goal() + page,
            "pageup" => self.goal() - page,
            "home" => 0.,
            "end" => self.max_scroll(),
            _ => return,
        };
        self.glide_to(goal);
        cx.notify();
    }

    fn on_gallery(&mut self, event: &GalleryEvent, cx: &mut Context<Self>) {
        match event {
            GalleryEvent::ViewChanged => {
                self.scroll = 0.;
                self.target = None;
                self.band = None;
            }
            GalleryEvent::Reveal(id) => {
                let Some(place) = read(&self.gallery, cx).and_then(|gallery| gallery.place(id)) else { return };
                let Some(rect) = self.arrangement.boxes.get(place) else { return };
                let top = PAD + self.strip + rect.y;
                let bottom = top + rect.h + PAD;
                let goal = self.goal();
                if top - PAD < goal {
                    self.glide_to(top - PAD);
                } else if bottom > goal + self.viewport.1 {
                    self.glide_to(bottom - self.viewport.1);
                }
            }
        }
        cx.notify();
    }

    fn content_height(&self) -> f32 {
        PAD * 2. + self.strip + self.arrangement.height
    }

    fn max_scroll(&self) -> f32 {
        (self.content_height() - self.viewport.1).max(0.)
    }

    fn goal(&self) -> f32 {
        self.target.unwrap_or(self.scroll)
    }

    fn glide_to(&mut self, goal: f32) {
        if self.target.is_none() {
            self.tick = Instant::now();
        }
        self.target = Some(goal.clamp(0., self.max_scroll()));
    }

    fn jump_to(&mut self, scroll: f32) {
        self.direction = if scroll >= self.scroll { 1. } else { -1. };
        self.scroll = scroll.clamp(0., self.max_scroll());
        self.target = None;
    }

    /// A step of smooth scrolling: the distance left shrinks by the same share every millisecond.
    fn animate(&mut self, window: &mut Window) {
        let Some(target) = self.target else { return };
        let now = Instant::now();
        let elapsed = now.duration_since(self.tick).as_secs_f32().min(0.05);
        self.tick = now;
        let step = (target - self.scroll) * (1. - (-elapsed / EASE).exp());
        if step != 0. {
            self.direction = step.signum();
        }
        self.scroll += step;
        if (target - self.scroll).abs() < 0.5 {
            self.scroll = target;
            self.target = None;
        } else {
            window.request_animation_frame();
        }
    }

    fn zoom_at(&mut self, position: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        if self.band.is_some() || self.grab.is_some() || self.press.is_some() {
            return;
        }
        let _ = self.gallery.update(cx, |gallery, cx| {
            let previous = gallery.prefs.tile;
            gallery.set_tile_size(previous * factor, cx);
            if gallery.prefs.tile != previous {
                self.zoom_origin = Some(position);
                self.target = None;
            }
        });
    }

    fn on_pinch(&mut self, event: &gpui::PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at(event.position, 1. + event.delta, cx);
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if command(&event.modifiers) {
            self.zoom_at(event.position, super::TILE_ZOOM.powf(super::zoom_steps(event.delta)), cx);
            return;
        }
        match event.delta {
            ScrollDelta::Lines(lines) => self.glide_to(self.goal() - lines.y * LINE),
            ScrollDelta::Pixels(pixels) => self.jump_to(self.scroll - pixels.y.as_f32()),
        }
        cx.notify();
    }

    fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let local = position - self.origin;
        (local.x.as_f32(), local.y.as_f32())
    }

    /// Whether a content point falls among the subfolder cards, which handle their own clicks.
    fn in_strip(&self, point: (f32, f32)) -> bool {
        self.strip > 0. && point.1 < 0.
    }

    fn content_point(&self, position: Point<Pixels>) -> (f32, f32) {
        let (x, y) = self.local(position);
        (x - PAD, y + self.scroll - PAD - self.strip)
    }

    /// The scrollbar's thumb: where it starts, how tall it is, and the room it moves in.
    fn thumb(&self) -> Option<(f32, f32, f32)> {
        let content = self.content_height();
        if content <= self.viewport.1 + 1. {
            return None;
        }
        let track = self.viewport.1 - 8.;
        let height = (self.viewport.1 / content * track).max(36.).min(track);
        let room = track - height;
        Some((4. + self.scroll / self.max_scroll() * room, height, room))
    }

    fn on_left_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(gallery) = self.gallery.upgrade() else { return };
        let (x, y) = self.local(event.position);
        if x >= self.viewport.0 - GUTTER
            && let Some((top, height, room)) = self.thumb()
        {
            let grab = if (top..top + height).contains(&y) { y - top } else { height / 2. };
            self.grab = Some(grab);
            self.jump_to((y - grab - 4.) / room.max(1.) * self.max_scroll());
            cx.notify();
            return;
        }
        let point = self.content_point(event.position);
        if self.in_strip(point) {
            return;
        }
        match self.arrangement.at(point) {
            Some(place) => {
                let id = gallery.read(cx).shown_tile(place).id.clone();
                gallery.update(cx, |gallery, cx| {
                    gallery.last_tile_click = Some(id.clone());
                    gallery.click_tile(&id, event.modifiers, cx);
                });
                self.press = Some(Press { id, modifiers: event.modifiers, at: event.position, moved: false });
            }
            None => {
                if !command(&event.modifiers) && !event.modifiers.shift {
                    gallery.update(cx, |gallery, cx| gallery.clear_selection(cx));
                }
                let before = gallery.read(cx).selection.clone();
                self.pointer = event.position;
                self.band = Some(Band { start: point, end: point, before });
            }
        }
        cx.notify();
    }

    fn on_right_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(gallery) = self.gallery.upgrade() else { return };
        let point = self.content_point(event.position);
        if self.in_strip(point) {
            return;
        }
        let hit = self.arrangement.at(point).map(|place| gallery.read(cx).shown_tile(place).id.clone());
        gallery.update(cx, |gallery, cx| match hit {
            Some(id) => {
                if !gallery.selection.contains(&id) {
                    gallery.select_only(&id, cx);
                }
                gallery.open_menu(MenuKind::Items, event.position, cx);
            }
            None => gallery.open_menu(MenuKind::Grid, event.position, cx),
        });
    }

    fn on_track(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.pointer = event.position;
        if !event.dragging() {
            self.finish_tracking(cx);
            return;
        }
        if let Some(grab) = self.grab {
            if let Some((_, _, room)) = self.thumb() {
                let (_, y) = self.local(event.position);
                self.jump_to((y - grab - 4.) / room.max(1.) * self.max_scroll());
            }
        } else if let Some(press) = &mut self.press {
            let (dx, dy) = ((event.position.x - press.at.x).as_f32(), (event.position.y - press.at.y).as_f32());
            press.moved |= dx.hypot(dy) > 4.;
        } else if self.band.is_some() {
            self.update_band(cx);
        }
        cx.notify();
    }

    fn finish_tracking(&mut self, cx: &mut Context<Self>) {
        if let Some(press) = self.press.take()
            && !press.moved
            && let Some(gallery) = self.gallery.upgrade()
        {
            gallery.update(cx, |gallery, cx| gallery.release_tile(&press.id, press.modifiers, cx));
        }
        self.grab = None;
        self.band = None;
        cx.notify();
    }

    fn update_band(&mut self, cx: &mut Context<Self>) {
        let end = self.content_point(self.pointer);
        let Some(band) = &mut self.band else { return };
        band.end = end;
        let area = band_rect(band);
        let mut selection = band.before.clone();
        let Some(gallery) = self.gallery.upgrade() else { return };
        {
            let gallery = gallery.read(cx);
            for place in self.arrangement.within(area.y, area.bottom()) {
                if self.arrangement.boxes[place].intersects(&area) {
                    selection.insert(gallery.shown_tile(place).id.clone());
                }
            }
        }
        gallery.update(cx, |gallery, cx| gallery.set_selection(selection, cx));
    }

    /// Dragging the band against the top or bottom edge scrolls, faster the further past the edge.
    fn edge_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.band.is_none() {
            return;
        }
        let (_, y) = self.local(self.pointer);
        let edge = if y < 24. {
            y - 24.
        } else if y > self.viewport.1 - 24. {
            y - (self.viewport.1 - 24.)
        } else {
            0.
        };
        if edge == 0. {
            return;
        }
        cx.on_next_frame(window, move |this, window, cx| {
            if this.band.is_none() {
                return;
            }
            let now = Instant::now();
            let elapsed = now.duration_since(this.tick).as_secs_f32().min(0.05);
            this.tick = now;
            this.jump_to(this.scroll + edge.clamp(-200., 200.) * 14. * elapsed);
            this.update_band(cx);
            window.refresh();
            cx.notify();
        });
    }

    /// Lays out the items, scrolls, and decides which thumbnails matter: everything but drawing.
    fn prepare(&mut self, gallery: &Gallery, generation: u64, window: &mut Window) -> Frame {
        let bounds = gallery.stage_bounds(window);
        self.origin = bounds.origin;
        self.viewport = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        self.scale = window.scale_factor();
        let width = (self.viewport.0 - PAD * 2. - GUTTER).max(60.);
        let prefs = &gallery.prefs;
        let shape = Shape {
            revision: gallery.revision,
            width: width as u32,
            layout: prefs.layout,
            tile: prefs.tile.round() as u32,
            rating_strength: if prefs.layout == Layout::Masonry { prefs.waterfall_strength() } else { 0 },
            captions: prefs.captions,
        };
        let cards = subfolders(gallery);
        let strip = strip_height(cards.len(), width);
        let zoom_origin = self.zoom_origin.take();
        if self.shape != Some(shape) {
            // Resizing tiles or opening a pane can move a scrolled grid by many screens. Keep a visible
            // selection (otherwise the first visible tile) in place, but never carry it across a query change.
            let anchor = self.shape.filter(|old| old.revision == shape.revision).and_then(|_| {
                let top = self.scroll - PAD - self.strip;
                if let Some(position) = zoom_origin {
                    let point = self.content_point(position);
                    if let Some(at) = self.arrangement.at(point) {
                        let rect = self.arrangement.boxes[at];
                        return Some((at, point.1 - top, (point.1 - rect.y) / rect.h));
                    }
                }
                let mut visible = self.arrangement.within(top, top + self.viewport.1);
                let first = visible.next()?;
                let at = gallery
                    .anchor
                    .as_deref()
                    .and_then(|id| gallery.place(id))
                    .and_then(|selected| visible.find(|&at| at == selected))
                    .unwrap_or(first);
                Some((at, self.arrangement.boxes[at].y - top, 0.))
            });
            let sizes: Vec<_> = gallery.shown.iter().map(|&at| TileSize::from(&gallery.tiles[at])).collect();
            let caption = if prefs.captions { CAPTION } else { 0. };
            self.arrangement =
                layout::arrange(&sizes, width, prefs.layout, shape.tile as f32, caption, shape.rating_strength);
            self.strip = strip;
            if let Some((at, offset, fraction)) = anchor {
                let rect = self.arrangement.boxes[at];
                let y = rect.y + rect.h * fraction + PAD + strip;
                if zoom_origin.is_some() || self.scroll > 0. || y >= self.viewport.1 {
                    self.jump_to(y - offset);
                }
            }
            self.shape = Some(shape);
        }
        self.animate(window);
        self.scroll = self.scroll.clamp(0., self.max_scroll());

        let top = self.scroll - PAD - self.strip;
        let height = self.viewport.1;
        let visible: Vec<usize> = self.arrangement.within(top, top + height).collect();
        let level = Level::for_width(prefs.tile * window.scale_factor());
        let down = self.direction >= 0.;
        let plan = Plan {
            first: visible.first().copied().unwrap_or(0),
            last: visible.last().copied().unwrap_or(0),
            down,
            scale: self.scale,
            generation,
            shape,
        };
        let urgent = (self.plan != Some(plan)).then(|| {
            self.plan = Some(plan);
            self.urgent(gallery, &visible, &cards)
        });
        let warm = (self.warmed != Some((gallery.revision, level))).then(|| {
            self.warmed = Some((gallery.revision, level));
            let shown: HashSet<usize> = gallery.shown.iter().copied().collect();
            gallery
                .shown
                .iter()
                .copied()
                .chain((0..gallery.tiles.len()).filter(|at| !shown.contains(at)))
                .collect::<Vec<_>>()
        });
        Frame { visible, cards, urgent, warm }
    }

    fn thumbnail<'a>(&self, gallery: &'a Gallery, at: usize) -> (&'a Tile, Level) {
        let tile = &gallery.tiles[at];
        let width = gallery.place(&tile.id).map_or(gallery.prefs.tile, |place| self.arrangement.boxes[place].w);
        (tile, Level::for_width(width * self.scale))
    }

    /// The tiles whose thumbnails matter most, as indexes into the gallery's tiles: the folder covers, what is on
    /// screen, the screens the grid is scrolling towards, then a screen the other way.
    fn urgent(&self, gallery: &Gallery, visible: &[usize], cards: &[usize]) -> Vec<usize> {
        let top = self.scroll - PAD - self.strip;
        let height = self.viewport.1;
        let down = self.direction >= 0.;
        let (ahead, behind) = if down { (AHEAD, BEHIND) } else { (BEHIND, AHEAD) };
        let below: Vec<usize> = self.arrangement.within(top + height, top + height * (1. + ahead)).collect();
        let mut above: Vec<usize> = self.arrangement.within(top - height * behind, top).collect();
        above.reverse();
        let (first, second) = if down { (below, above) } else { (above, below) };
        let covers = cards.iter().filter_map(|&folder| gallery.covers.get(&gallery.folders[folder].id).copied());
        covers.chain(visible.iter().chain(&first).chain(&second).map(|&place| gallery.shown[place])).collect()
    }

    fn tile(&self, gallery: &Gallery, thumbs: &Thumbs, place: usize) -> AnyElement {
        let at = gallery.shown[place];
        let tile = &gallery.tiles[at];
        let rect = self.arrangement.boxes[place];
        let selected = gallery.selection.contains(&tile.id);
        let captions = gallery.prefs.captions;
        let face_height = rect.h - if captions { CAPTION } else { 0. };
        let fit = if gallery.prefs.layout == Layout::Grid { ObjectFit::Contain } else { ObjectFit::Cover };
        let compact = gallery.prefs.layout == Layout::Masonry
            && gallery.prefs.size_by_rating
            && matches!(tile.rating, 1 | 2)
            && rect.w < 112.;
        let count = if selected { gallery.selection.len() } else { 1 };
        let weak = self.gallery.clone();
        let picture = match thumbs.picture(&tile.id) {
            Some(image) => img(image.clone())
                .size_full()
                .aspect_ratio(rect.w / face_height)
                .object_fit(fit)
                .corner(10.)
                .into_any_element(),
            None => placeholder(tile, thumbs.has_failed(&tile.id)).into_any_element(),
        };

        div()
            .id(("tile", at))
            .debug_selector(move || format!("tile-{place}").into())
            .absolute()
            .left(px(PAD + rect.x))
            .top(px(PAD + self.strip + rect.y - self.scroll))
            .w(px(rect.w))
            .h(px(rect.h))
            .on_drag(DraggedItems { id: tile.id.clone(), count }, |dragged, _, _, cx| {
                cx.new(|_| DragChip(plural(dragged.count).into()))
            })
            .external_drag_payload(move |dragged: &DraggedItems, _, cx| {
                let gallery = read(&weak, cx)?;
                files_payload(gallery.files_of(&gallery.drag_set(&dragged.id)))
            })
            .group("tile")
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(face_height))
                    .corner(10.)
                    .when(compact, |face| face.overflow_hidden())
                    .bg(paint(RAISED))
                    .child(picture)
                    .children(badges(tile, compact))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .corner(10.)
                            .when(selected, |ring| ring.border_2().border_color(paint(ACCENT)))
                            .when(!selected, |ring| {
                                ring.border_1()
                                    .border_color(fade(TEXT, 0.055))
                                    .group_hover("tile", |style| style.border_color(fade(TEXT, 0.33)))
                            }),
                    )
                    .when(selected, |face| face.child(check())),
            )
            .when(captions, |card| card.child(caption(tile, selected)))
            .into_any_element()
    }

    fn strip_cards(&self, gallery: &Gallery, thumbs: &Thumbs, cards: &[usize], cx: &Context<Self>) -> Vec<AnyElement> {
        let width = (self.viewport.0 - PAD * 2. - GUTTER).max(60.);
        let columns = card_columns(width);
        let card_width = (width - CARD_GAP * (columns - 1) as f32) / columns as f32;
        cards
            .iter()
            .enumerate()
            .map(|(index, &folder)| {
                let folder = &gallery.folders[folder];
                let (column, row) = (index % columns, index / columns);
                let cover =
                    gallery.covers.get(&folder.id).and_then(|&at| thumbs.picture(&gallery.tiles[at].id)).cloned();
                let count = gallery.folder_counts.get(&folder.id).copied().unwrap_or(0);
                let tint = swatch(folder.color.as_deref(), DIM);
                let back = paint(PANEL).blend(tint.opacity(0.18));
                let (open, menu, drop, nest) =
                    (folder.id.clone(), folder.id.clone(), folder.id.clone(), folder.id.clone());
                div()
                    .id(("subfolder", index))
                    .absolute()
                    .left(px(PAD + column as f32 * (card_width + CARD_GAP)))
                    .top(px(PAD + row as f32 * (CARD_COVER + CARD_INFO + CARD_GAP) - self.scroll))
                    .w(px(card_width))
                    .h(px(CARD_COVER + CARD_INFO))
                    .corner(11.)
                    .cursor_pointer()
                    .group("folder-card")
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .drag_over::<DraggedItems>(|style, _, _, _| style.border_color(paint(ACCENT)).bg(paint(ACTIVE)))
                    .drag_over::<DraggedFolder>(|style, _, _, _| style.border_color(paint(ACCENT)).bg(paint(ACTIVE)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(gallery) = this.gallery.upgrade() {
                            gallery.update(cx, |gallery, cx| gallery.set_view(View::Folder(open.clone()), cx));
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(gallery) = this.gallery.upgrade() {
                                gallery.update(cx, |gallery, cx| {
                                    gallery.open_menu(MenuKind::Folder(menu.clone()), event.position, cx)
                                });
                            }
                        }),
                    )
                    .on_drop(cx.listener(move |this, dragged: &DraggedItems, _, cx| {
                        if let Some(gallery) = this.gallery.upgrade() {
                            gallery.update(cx, |gallery, cx| {
                                let ids = gallery.drag_set(&dragged.id);
                                gallery.add_to_folder(ids, &drop, cx);
                            });
                        }
                    }))
                    .on_drop(cx.listener(move |this, dragged: &DraggedFolder, _, cx| {
                        if let Some(gallery) = this.gallery.upgrade() {
                            gallery.update(cx, |gallery, cx| gallery.move_folder(&dragged.id, Some(nest.clone()), cx));
                        }
                    }))
                    .on_drag(
                        DraggedFolder { id: folder.id.clone(), name: folder.name.clone().into() },
                        |dragged, _, _, cx| cx.new(|_| DragChip(dragged.name.clone())),
                    )
                    // A tinted tab and a recessed print behind the folder's translucent front.
                    .child(div().absolute().top_0().left_0().w(px(card_width * 0.41)).h(px(24.)).corner(9.).bg(back))
                    .child(div().absolute().top(px(9.)).left_0().right_0().bottom_0().corner(10.).bg(back))
                    .child(
                        div()
                            .absolute()
                            .top(px(18.))
                            .left(px(10.))
                            .right(px(10.))
                            .h(px(CARD_COVER))
                            .corner(8.)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match cover {
                                Some(image) => img(image)
                                    .size_full()
                                    .aspect_ratio((card_width - 22.) / CARD_COVER)
                                    .object_fit(ObjectFit::Cover)
                                    .corner(8.)
                                    .into_any_element(),
                                None => icon(Icon::Folder, 28., DIM).text_color(tint).into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .h(px(CARD_INFO + 12.))
                            .px(px(10.))
                            .pt(px(6.))
                            .corner(10.)
                            .border_1()
                            .border_color(paint(EDGE))
                            .bg(gradient(fade(RAISED, 0.86), paint(RAISED)))
                            .group_hover("folder-card", |style| style.border_color(fade(ACCENT, 0.6)))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .text_size(px(13.))
                            .child(icon(Icon::Folder, 15., DIM).text_color(tint))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(folder.name.clone()),
                            )
                            .child(div().flex_shrink_0().text_color(paint(FAINT)).child(count.to_string())),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn scrollbar(&self) -> Option<AnyElement> {
        let (top, height, _) = self.thumb()?;
        let lit = self.grab.is_some();
        Some(
            div()
                .absolute()
                .right(px(3.))
                .top(px(top))
                .w(px(8.))
                .h(px(height))
                .corner(4.)
                .bg(fade(TEXT, if lit { 0.4 } else { 0.18 }))
                .into_any_element(),
        )
    }

    /// While a button is held down for the band, the scrollbar or a tile, follows the pointer anywhere in the window.
    fn tracker(&self, cx: &Context<Self>) -> AnyElement {
        let grid = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = grid.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |grid, cx| grid.on_track(event, cx));
                    }
                });
                let released = grid.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        released.update(cx, |grid, cx| grid.finish_tracking(cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

/// What `prepare` found out for this frame: places in the grid, and indexes of tiles for the thumbnails.
struct Frame {
    visible: Vec<usize>,
    cards: Vec<usize>,
    urgent: Option<Vec<usize>>,
    warm: Option<Vec<usize>>,
}

impl Render for Grid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(gallery_entity) = self.gallery.upgrade() else { return div().into_any_element() };
        let rendering = Instant::now();
        let generation = self.thumbs.read(cx).generation;
        let frame = self.prepare(gallery_entity.read(cx), generation, window);
        self.thumbs.update(cx, |thumbs, cx| {
            thumbs.begin_frame(window, cx);
            let gallery = gallery_entity.read(cx);
            for &place in &frame.visible {
                thumbs.touch(&gallery.shown_tile(place).id);
            }
            if let Some(urgent) = &frame.urgent {
                thumbs.plan(urgent.iter().map(|&at| self.thumbnail(gallery, at)));
            }
            if let Some(warm) = &frame.warm {
                thumbs.warm(warm.iter().map(|&at| self.thumbnail(gallery, at)));
            }
        });
        self.edge_scroll(window, cx);

        let gallery = gallery_entity.read(cx);
        let thumbs = self.thumbs.read(cx);
        let tiles: Vec<AnyElement> = frame.visible.iter().map(|&place| self.tile(gallery, thumbs, place)).collect();
        let cards = self.strip_cards(gallery, thumbs, &frame.cards, cx);
        let band = self.band.as_ref().map(band_rect).map(|rect| {
            div()
                .absolute()
                .left(px(PAD + rect.x))
                .top(px(PAD + self.strip + rect.y - self.scroll))
                .w(px(rect.w))
                .h(px(rect.h))
                .corner(2.)
                .border_1()
                .border_color(paint(ACCENT))
                .bg(paint(ACTIVE))
        });
        let empty = (gallery.shown.is_empty() && frame.cards.is_empty()).then(|| empty_message(gallery, cx));
        let tracking = self.band.is_some() || self.grab.is_some() || self.press.is_some();
        if let Some(bench) = &mut self.bench {
            bench.renders.push(rendering.elapsed().as_secs_f32() * 1000.);
        }

        div()
            .id("grid")
            .debug_selector(|| "gallery-grid".into())
            .size_full()
            .relative()
            .overflow_hidden()
            .on_scroll(cx.listener(Self::on_wheel))
            .child(super::pinch_zoom(cx.listener(Self::on_pinch)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_down))
            .children(cards)
            .children(tiles)
            .children(band)
            .children(self.scrollbar())
            .children(empty)
            .when(tracking, |grid| grid.child(self.tracker(cx)))
            .into_any_element()
    }
}

/// The folders inside the folder on screen, shown as cards above its items.
fn subfolders(gallery: &Gallery) -> Vec<usize> {
    // Folder covers aren't search results. They shouldn't displace matches or hide the empty-state action.
    if gallery.query.is_filtered() {
        return Vec::new();
    }
    match &gallery.query.view {
        View::Folder(id) => gallery.tree.find(id).map(|at| gallery.tree.children(at).to_vec()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn card_columns(width: f32) -> usize {
    (((width + CARD_GAP) / (CARD_MIN + CARD_GAP)).floor() as usize).max(1)
}

fn strip_height(cards: usize, width: f32) -> f32 {
    if cards == 0 {
        return 0.;
    }
    let rows = cards.div_ceil(card_columns(width)) as f32;
    rows * (CARD_COVER + CARD_INFO) + (rows - 1.) * CARD_GAP + STRIP_MARGIN
}

fn band_rect(band: &Band) -> Rect {
    let ((x0, y0), (x1, y1)) = (band.start, band.end);
    Rect { x: x0.min(x1), y: y0.min(y1), w: (x1 - x0).abs(), h: (y1 - y0).abs() }
}

fn badges(tile: &Tile, compact: bool) -> Vec<AnyElement> {
    let badge = |text: String| {
        div()
            .px(px(6.))
            .py(px(2.))
            .corner(6.)
            .bg(rgba(0x09090dcc))
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(gpui::white())
            .child(text)
    };
    let mut corners = Vec::new();
    let kind = match tile.kind.as_str() {
        "video" => Some(format!("\u{25b6} {}", tile.duration.map(clock).unwrap_or_else(|| "Video".into()))),
        "gif" => Some("GIF".to_string()),
        _ => None,
    };
    if let Some(kind) = kind
        && !compact
    {
        corners.push(div().absolute().top(px(6.)).left(px(6.)).child(badge(kind)).into_any_element());
    }
    if tile.rating > 0 {
        let label = if compact { "\u{2605}".repeat(tile.rating as usize) } else { format!("\u{2605} {}", tile.rating) };
        let stars = badge(label).text_color(paint(STAR));
        corners.push(div().absolute().top(px(6.)).right(px(6.)).child(stars).into_any_element());
    }
    corners
}

/// The mark on a selected tile, where the web app puts it.
fn check() -> impl IntoElement {
    div()
        .absolute()
        .bottom(px(6.))
        .left(px(6.))
        .size(px(18.))
        .circular()
        .bg(paint(ACCENT))
        .border_1()
        .border_color(paint(INK))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(Icon::Check, 13., INK))
}

fn caption(tile: &Tile, selected: bool) -> impl IntoElement + use<> {
    div()
        .h(px(CAPTION))
        .pt(px(5.))
        .px(px(3.))
        .text_xs()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .font_weight(FontWeight::MEDIUM)
        .text_color(paint(if selected { ACCENT_TEXT } else { ROW }))
        .child(tile.name.clone())
}

/// A tile without a picture yet, or without one at all: a link shows its words, anything else its kind.
fn placeholder(tile: &Tile, failed: bool) -> impl IntoElement + use<> {
    let label: SharedString = match tile.ext.as_str() {
        "" => tile.kind.to_uppercase().into(),
        ext => ext.to_uppercase().into(),
    };
    let face = div().size_full().flex().flex_col().p(px(10.)).gap(px(6.)).overflow_hidden().text_color(paint(FAINT));
    if tile.kind == "bookmark" {
        let site = tile.author.clone();
        return face
            .text_xs()
            .child(div().text_color(paint(DIM)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(site))
            .child(div().text_sm().text_color(paint(TEXT)).font_weight(FontWeight::MEDIUM).child(tile.name.clone()))
            .child(div().text_color(paint(DIM)).child(tile.text.chars().take(280).collect::<String>()));
    }
    face.items_center().justify_center().text_xs().child(label).when(failed, |face| face.child("No preview"))
}

fn empty_message(gallery: &Gallery, cx: &Context<Grid>) -> impl IntoElement + use<> {
    let query = &gallery.query;
    let invalid = gallery.search_error.is_some();
    let indexing = !invalid && gallery.indexing_colors && query.color.is_some();
    let filtered = query.is_filtered();
    let (symbol, title, hint) = if let Some(reason) = gallery.search_error.as_deref() {
        (Icon::Regex, "Invalid regular expression", reason)
    } else if indexing {
        (Icon::Search, "Reading colours…", "Matching your colour against the library.")
    } else if filtered {
        (Icon::Search, "No matches", "Try another search or clear the current filters.")
    } else {
        match &query.view {
            View::Trash => (Icon::Trash, "Trash is empty", "Items you delete will appear here."),
            View::Folder(_) => (Icon::Folder, "This folder is empty", "Drag items onto the folder or drop files here."),
            View::Untagged => (Icon::Tag, "No untagged items", "Items without tags appear here."),
            View::Uncategorized => (Icon::Inbox, "No uncategorized items", "Items without a folder appear here."),
            View::Tag(_) => (Icon::Hash, "No items with this tag", "Drag items onto the tag to add them."),
            View::All => {
                (Icon::Images, "Your library is empty", "Drop files here or paste an image or link with Ctrl+V.")
            }
        }
    };
    let import = matches!(query.view, View::All | View::Folder(_));
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(
            div()
                .size(px(56.))
                .mb(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .corner(17.)
                .bg(gradient(paint(ACTIVE), fade(ACCENT, 0.05)))
                .child(icon(symbol, 26., ACCENT_TEXT)),
        )
        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().max_w(px(360.)).text_size(px(13.)).text_color(paint(DIM)).child(hint.to_owned()))
        .when(!indexing && (filtered || import), |empty| {
            empty.child(
                button(
                    "empty-action",
                    if invalid {
                        "Use plain search"
                    } else if filtered {
                        "Clear search and filters"
                    } else {
                        "Import files…"
                    },
                    true,
                    cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        if let Some(gallery) = this.gallery.upgrade() {
                            gallery.update(cx, |gallery, cx| {
                                if invalid {
                                    gallery.set_query(|q| q.regex = false, cx);
                                } else if filtered {
                                    gallery.clear_filters(true, cx);
                                } else {
                                    gallery.import_dialog(cx);
                                }
                            });
                        }
                    }),
                )
                .mt(px(10.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .debug_selector(|| "empty-action".into()),
            )
        })
}

/// `SECOND_MEDIA_BRAIN_BENCH=scroll` makes the grid scroll itself, a long glide then jumps like a dragged scrollbar, and print
/// how it kept up: how many of the tiles on screen were sharp, only a preview, or blank, sixty times a second. It
/// runs on a timer rather than on frames, so it measures the thumbnails even where the screen can't show them.
struct Bench {
    phase: Phase,
    tick: Instant,
    seed: u64,
    glide: Tally,
    jumps: Tally,
    renders: Vec<f32>,
}

#[derive(Clone, Copy)]
enum Phase {
    /// The first screen of thumbnails loads, as when the window opens.
    Settle(u32),
    Glide,
    Jump(u32),
}

#[derive(Default)]
struct Tally {
    ticks: usize,
    sharp: usize,
    preview: usize,
    blank: usize,
}

const BENCH_TICK: std::time::Duration = std::time::Duration::from_micros(16_667);
const BENCH_SPEED: f32 = 5000.;
const BENCH_JUMPS: u32 = 240;

impl Bench {
    fn start(cx: &mut Context<Grid>) -> Option<Bench> {
        if !std::env::var("SECOND_MEDIA_BRAIN_BENCH").is_ok_and(|value| value == "scroll") {
            return None;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BENCH_TICK).await;
                match this.update(cx, |grid, cx| grid.bench_tick(cx)) {
                    Ok(true) => {}
                    Ok(false) | Err(_) => break,
                }
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
        Some(Bench {
            phase: Phase::Settle(30),
            tick: Instant::now(),
            seed: 0x9e37_79b9,
            glide: Tally::default(),
            jumps: Tally::default(),
            renders: Vec::new(),
        })
    }

    fn report(&self, grid: &Grid, (sharp, bytes, budget): (usize, usize, usize)) {
        println!(
            "bench: {} px of grid seen through a {:.0}x{:.0} view at {}x",
            grid.content_height() as u64,
            grid.viewport.0,
            grid.viewport.1,
            grid.scale
        );
        println!("bench: {sharp} sharp thumbnails in memory, {} of a {} MB budget", bytes >> 20, budget >> 20);
        for (name, tally) in [("glide at 5000 px/s", &self.glide), ("a jump every 4 ticks", &self.jumps)] {
            let drawn = (tally.sharp + tally.preview + tally.blank).max(1);
            println!(
                "bench: {name}: {} ticks; tiles on screen {} sharp, {} preview, {} blank ({:.2}% sharp)",
                tally.ticks,
                tally.sharp,
                tally.preview,
                tally.blank,
                tally.sharp as f32 * 100. / drawn as f32
            );
        }
        println!("bench: building a frame took {} ms (median/95th/worst)", spread(&self.renders));
    }
}

impl Grid {
    /// One sixtieth of a second of the benchmark. False once it is over.
    fn bench_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(mut bench), Some(gallery)) = (self.bench.take(), self.gallery.upgrade()) else { return false };
        let now = Instant::now();
        let elapsed = now.duration_since(bench.tick).as_secs_f32().min(0.1);
        bench.tick = now;
        bench.phase = match bench.phase {
            Phase::Settle(0) => Phase::Glide,
            Phase::Settle(ticks) => Phase::Settle(ticks - 1),
            Phase::Glide if self.scroll >= self.max_scroll() => Phase::Jump(BENCH_JUMPS),
            Phase::Glide => {
                self.jump_to(self.scroll + BENCH_SPEED * elapsed);
                Phase::Glide
            }
            Phase::Jump(0) => {
                bench.report(self, self.thumbs.read(cx).usage());
                return false;
            }
            Phase::Jump(left) => {
                if left % 4 == 0 {
                    bench.seed = bench.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    self.jump_to((bench.seed >> 33) as f32 / (1u64 << 31) as f32 * self.max_scroll());
                }
                Phase::Jump(left - 1)
            }
        };
        let top = self.scroll - PAD - self.strip;
        let visible: Vec<usize> = self.arrangement.within(top, top + self.viewport.1).collect();
        let urgent = self.urgent(gallery.read(cx), &visible, &[]);
        self.thumbs.update(cx, |thumbs, cx| {
            let gallery = gallery.read(cx);
            visible.iter().for_each(|&place| thumbs.touch(&gallery.shown_tile(place).id));
            thumbs.plan(urgent.iter().map(|&at| self.thumbnail(gallery, at)));
        });
        let tally = match bench.phase {
            Phase::Glide => Some(&mut bench.glide),
            Phase::Jump(_) => Some(&mut bench.jumps),
            Phase::Settle(_) => None,
        };
        if let Some(tally) = tally {
            let (gallery, thumbs) = (gallery.read(cx), self.thumbs.read(cx));
            tally.ticks += 1;
            for &place in &visible {
                let tile = gallery.shown_tile(place);
                let shown = (thumbs.sharp(&tile.id).is_some(), thumbs.picture(&tile.id).is_some());
                match (super::thumbs::source(tile).is_some(), shown) {
                    (false, _) => {}
                    (true, (true, _)) => tally.sharp += 1,
                    (true, (false, true)) => tally.preview += 1,
                    (true, (false, false)) => tally.blank += 1,
                }
            }
        }
        self.bench = Some(bench);
        cx.notify();
        true
    }
}

/// Median, 95th percentile and worst.
fn spread(values: &[f32]) -> String {
    if values.is_empty() {
        return "-".into();
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |share: f32| sorted[((sorted.len() - 1) as f32 * share) as usize];
    format!("{:.2}/{:.2}/{:.2}", at(0.5), at(0.95), sorted[sorted.len() - 1])
}
