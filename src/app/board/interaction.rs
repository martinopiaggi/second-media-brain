//! Board gestures use screen pixels for the drag threshold and camera, and board units for edits.
//! A drag only previews an edit. On release it becomes one undo step and one write to the library.
use std::collections::HashSet;

use gpui::{DispatchPhase, KeyDownEvent, Modifiers, canvas};

use super::*;

const DRAG_THRESHOLD: f32 = 4.;
pub(super) const GRID: f64 = 16.;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Select,
    Marquee,
    Hand,
    Zoom,
}

#[derive(Clone, Copy)]
pub enum Action {
    Pick(Tool),
    Snap,
    Frame,
    Fit,
    Zoom(f64),
    ActualSize,
    Nudge(f64, f64, bool),
    Undo,
    Redo,
    Remove,
    ShowRemoved,
    Trash,
    SelectAll,
    Cancel,
}

/// The saved Free positions survive switching to an automatic layout. A manual edit of that layout
/// starts a new Free arrangement, so undo must restore the previous positions as well as the mode.
pub(in crate::app) struct Arrangement {
    pub(in crate::app) version: u64,
    hidden: BTreeSet<String>,
    mode: Mode,
    spots: HashMap<String, Spot>,
    order: Vec<String>,
    view: Option<(f64, f64, f64)>,
}

#[derive(Clone, Copy)]
enum Motion {
    Pan,
    Marquee,
    Move,
    Resize,
    Zoom,
}

pub(super) struct Gesture {
    button: MouseButton,
    modifiers: Modifiers,
    motion: Motion,
    item: Option<String>,
    start: Point<Pixels>,
    end: Point<Pixels>,
    view: (f64, f64, f64),
    dragged: bool,
    /// Board-only selection at press, and the proposed selection, not sent to the inspector until release.
    boxes: Vec<Spot>,
    before: HashSet<String>,
    selection: HashSet<String>,
    delta: (f64, f64),
}

impl Gesture {
    pub(super) fn pan(&self) -> Option<(f64, f64, f64)> {
        if !matches!(self.motion, Motion::Pan) || !self.dragged {
            return None;
        }
        let (x, y, scale) = self.view;
        let delta = self.end - self.start;
        Some((x + delta.x.as_f32() as f64, y + delta.y.as_f32() as f64, scale))
    }

    fn bounds(&self, origin: Point<Pixels>) -> Bounds<Pixels> {
        let a = self.start - origin;
        let b = self.end - origin;
        Bounds::new(gpui::point(a.x.min(b.x), a.y.min(b.y)), size((b.x - a.x).abs(), (b.y - a.y).abs()))
    }

    fn world_rect(&self, origin: Point<Pixels>) -> Spot {
        let rect = self.bounds(origin);
        let (x, y, scale) = self.view;
        Spot {
            x: (rect.origin.x.as_f32() as f64 - x) / scale,
            y: (rect.origin.y.as_f32() as f64 - y) / scale,
            w: rect.size.width.as_f32() as f64 / scale,
            h: rect.size.height.as_f32() as f64 / scale,
        }
    }

    fn adjust(&self, id: &str, spot: &mut Spot) {
        let (dx, dy) = self.delta;
        match self.motion {
            Motion::Move if self.selection.contains(id) => {
                spot.x += dx;
                spot.y += dy;
            }
            Motion::Resize if self.item.as_deref() == Some(id) => {
                spot.w = (spot.w + dx).max(MIN_SPOT);
                spot.h = (spot.h + dy).max(MIN_SPOT);
            }
            _ => {}
        }
    }

    fn select_rect(&mut self, area: Spot, ids: &[String]) {
        let subtract = command(&self.modifiers);
        self.selection.clear();
        if subtract || self.modifiers.shift {
            self.selection.clone_from(&self.before);
        }
        for (id, spot) in ids.iter().zip(&self.boxes) {
            if spot.x <= area.x + area.w
                && spot.x + spot.w >= area.x
                && spot.y <= area.y + area.h
                && spot.y + spot.h >= area.y
            {
                if subtract {
                    self.selection.remove(id);
                } else {
                    self.selection.insert(id.clone());
                }
            }
        }
    }
}

impl Board {
    fn arrangement(&self) -> Arrangement {
        Arrangement {
            version: self.version,
            hidden: self.hidden.clone(),
            mode: self.mode,
            spots: self.spots.clone(),
            order: self.z_order.clone(),
            view: self.view,
        }
    }

    pub(super) fn checkpoint(&self, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        let _ = self.gallery.update(cx, |gallery, _| gallery.history.record_layout(id, self.arrangement()));
    }

    pub(in crate::app) fn restore(
        &mut self,
        restore: Arrangement,
        gallery: &mut Gallery,
        cx: &mut Context<Self>,
    ) -> Arrangement {
        let inverse = self.arrangement();
        if self.mode != restore.mode || self.hidden != restore.hidden {
            self.view = restore.view;
            self.mode = restore.mode;
            cx.emit(BoardEvent::Layout);
        }
        self.gesture = None;
        self.wobble = None;
        self.spots = restore.spots;
        self.z_order = restore.order;
        self.hidden = restore.hidden;
        self.sync_members(gallery);
        if self.place == Place::Gallery {
            gallery.restrict_to_board(&self.ids);
        }
        self.changed = true;
        self.flush(gallery);
        cx.notify();
        inverse
    }

    pub(in crate::app) fn has_removed(&self) -> bool {
        !self.hidden.is_empty()
    }

    pub(in crate::app) fn has_selection(&self, cx: &gpui::App) -> bool {
        read(&self.gallery, cx).is_some_and(|g| self.ids.iter().any(|id| g.selection.contains(id)))
    }

    fn change_members(&mut self, action: Action, cx: &mut Context<Self>) {
        let selected = self.selected(cx);
        if matches!(action, Action::ShowRemoved) {
            if self.hidden.is_empty() {
                return;
            }
        } else if selected.is_empty() {
            return;
        }
        let id = cx.entity_id();
        let _ = self.gallery.clone().update(cx, |gallery, cx| {
            if gallery.session.opening || gallery.confirm.is_some() {
                return;
            }
            if matches!(action, Action::Trash) {
                gallery.trash_from(selected.into_iter().collect(), Some(id), cx);
                return;
            }
            gallery.history.record_layout(id, self.arrangement());
            if self.mode == Mode::Free {
                self.spots.extend(self.ids.iter().cloned().zip(self.boxes()));
            }
            if matches!(action, Action::ShowRemoved) {
                self.hidden.clear();
                self.view = None;
                gallery.status = "Removed items shown on the board".into();
            } else {
                gallery.status = format!("Removed {} from the board only", plural(selected.len())).into();
                self.hidden.extend(selected);
            }
            self.sync_members(gallery);
            if self.place == Place::Gallery {
                gallery.restrict_to_board(&self.ids);
            }
            self.changed = true;
            self.flush(gallery);
            cx.notify();
        });
    }

    /// Freeze exactly what is visible, including the unselected images. Changing to Free must not reflow them.
    fn commit_positions(&mut self, boxes: Vec<Spot>, cx: &mut Context<Self>) {
        if self.mode != Mode::Free {
            self.mode = Mode::Free;
            cx.emit(BoardEvent::Layout);
        }
        self.spots.extend(self.ids.iter().cloned().zip(boxes));
        self.changed = true;
        self.save(cx);
    }

    fn selected(&self, cx: &gpui::App) -> HashSet<String> {
        let Some(gallery) = read(&self.gallery, cx) else { return HashSet::new() };
        self.ids.iter().filter(|id| gallery.selection.contains(*id)).cloned().collect()
    }

    fn select(&self, ids: HashSet<String>, anchor: Option<String>, cx: &mut Context<Self>) {
        let _ = self.gallery.update(cx, |gallery, cx| {
            gallery.anchor =
                anchor.filter(|id| ids.contains(id)).or_else(|| self.ids.iter().find(|id| ids.contains(*id)).cloned());
            gallery.set_selection(ids, cx);
        });
    }

    fn frame_selection(&mut self, cx: &mut Context<Self>) {
        let selection = self.selected(cx);
        let spots: Vec<_> =
            self.ids.iter().zip(self.boxes()).filter_map(|(id, spot)| selection.contains(id).then_some(spot)).collect();
        if spots.is_empty() {
            self.refit(cx);
        } else {
            self.view = Some(fit_view(&spots, self.stage_size(), MAX_ZOOM));
            self.changed = true;
        }
    }

    pub fn shortcut(&self, event: &KeyDownEvent) -> Option<Action> {
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        if self.gesture.is_some() {
            return (key == "escape").then_some(Action::Cancel);
        }
        if modifiers.alt {
            return None;
        }
        match key {
            "=" | "+" => return Some(Action::Zoom(1.2)),
            "-" => return Some(Action::Zoom(1. / 1.2)),
            _ => {}
        }
        if command(modifiers) {
            return match key {
                "a" => Some(Action::SelectAll),
                "z" | "y" if event.is_held => None,
                "z" if modifiers.shift => Some(Action::Redo),
                "z" => Some(Action::Undo),
                "y" => Some(Action::Redo),
                "0" => Some(Action::ActualSize),
                _ => None,
            };
        }
        let n = if modifiers.shift { 10. } else { 1. };
        match key {
            "delete" | "backspace" if !event.is_held => {
                Some(if modifiers.shift { Action::Trash } else { Action::Remove })
            }
            "v" => Some(Action::Pick(Tool::Select)),
            "m" => Some(Action::Pick(Tool::Marquee)),
            "h" => Some(Action::Pick(Tool::Hand)),
            "z" => Some(Action::Pick(Tool::Zoom)),
            "g" if !event.is_held => Some(Action::Snap),
            "f" => Some(Action::Frame),
            "home" => Some(Action::Fit),
            "left" => Some(Action::Nudge(-n, 0., event.is_held)),
            "right" => Some(Action::Nudge(n, 0., event.is_held)),
            "up" => Some(Action::Nudge(0., -n, event.is_held)),
            "down" => Some(Action::Nudge(0., n, event.is_held)),
            _ => None,
        }
    }

    pub fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        self.gesture = None;
        self.wobble = None;
        match action {
            Action::Pick(tool) => self.tool = tool,
            Action::Snap => self.snap = !self.snap,
            Action::Frame => self.frame_selection(cx),
            Action::Fit => self.refit(cx),
            Action::Zoom(_) | Action::ActualSize => {
                let Some((_, _, scale)) = self.view else { return };
                let next = if let Action::Zoom(factor) = action { scale * factor } else { 1. };
                self.zoom_at(self.stage.center(), next);
            }
            Action::Undo | Action::Redo => {
                let board = cx.entity().downgrade();
                let gallery = self.gallery.clone();
                cx.defer(move |cx| {
                    if let Some(board) = board.upgrade() {
                        let _ = gallery.update(cx, |gallery, cx| {
                            gallery.history_step(matches!(action, Action::Redo), Some(board), cx)
                        });
                    }
                });
            }
            Action::Remove | Action::ShowRemoved | Action::Trash => self.change_members(action, cx),
            Action::SelectAll => self.select(self.ids.iter().cloned().collect(), None, cx),
            Action::Nudge(dx, dy, repeat) => {
                let selected = self.selected(cx);
                if selected.is_empty() {
                    return;
                }
                if !repeat {
                    self.checkpoint(cx);
                }
                let mut boxes = self.boxes();
                for (id, spot) in self.ids.iter().zip(&mut boxes) {
                    if selected.contains(id) {
                        spot.x += dx;
                        spot.y += dy;
                    }
                }
                self.commit_positions(boxes, cx);
            }
            Action::Cancel => {}
        }
        cx.notify();
    }

    pub(super) fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.place == Place::Gallery
            && let Some(gallery) = read(&self.gallery, cx)
        {
            let focus = gallery.focus.clone();
            window.focus(&focus, cx);
        }
    }

    pub(super) fn press(
        &mut self,
        item: Option<String>,
        resize: bool,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.gesture.is_some() {
            return;
        }
        let Some(view) = self.view else { return };
        self.wobble = None;
        let motion = match event.button {
            MouseButton::Middle | MouseButton::Right => Motion::Pan,
            MouseButton::Left => match self.tool {
                Tool::Hand => Motion::Pan,
                Tool::Zoom => Motion::Zoom,
                Tool::Marquee => Motion::Marquee,
                Tool::Select if resize => Motion::Resize,
                Tool::Select if event.click_count == 2 => {
                    if let Some(id) = item {
                        self.double_click(&id, window, cx);
                    } else {
                        self.refit(cx);
                    }
                    return;
                }
                Tool::Select if item.is_some() => Motion::Move,
                Tool::Select => Motion::Marquee,
            },
            _ => return,
        };
        self.take_focus(window, cx);
        let editing = !matches!(motion, Motion::Pan | Motion::Zoom);
        let before = if editing { self.selected(cx) } else { HashSet::new() };
        let boxes = if editing { self.boxes() } else { Vec::new() };
        let mut selection = before.clone();
        if matches!(motion, Motion::Move)
            && let Some(id) = &item
        {
            if !selection.contains(id) && !event.modifiers.shift && !command(&event.modifiers) {
                selection.clear();
            }
            selection.insert(id.clone());
        }
        self.gesture = Some(Gesture {
            button: event.button,
            modifiers: event.modifiers,
            motion,
            item,
            start: event.position,
            end: event.position,
            view,
            dragged: false,
            boxes,
            before,
            selection,
            delta: (0., 0.),
        });
        cx.notify();
    }

    fn track(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(gesture) = &mut self.gesture else { return };
        let d = position - gesture.start;
        let (dx, dy) = (d.x.as_f32(), d.y.as_f32());
        if gesture.end == position || (!gesture.dragged && dx.hypot(dy) < DRAG_THRESHOLD) {
            return;
        }
        gesture.end = position;
        gesture.dragged = true;
        let scale = gesture.view.2;
        let mut motion = None;
        match gesture.motion {
            Motion::Marquee => {
                let area = gesture.world_rect(self.stage.origin);
                gesture.select_rect(area, &self.ids);
            }
            Motion::Move | Motion::Resize => {
                let mut delta = (dx as f64 / scale, dy as f64 / scale);
                if let Some(at) = self.ids.iter().position(|id| Some(id) == gesture.item.as_ref()) {
                    let spot = gesture.boxes[at];
                    let resize = matches!(gesture.motion, Motion::Resize);
                    if self.snap && !gesture.modifiers.alt {
                        let snap = |p: f64, d: f64| ((p + d) / GRID).round() * GRID - p;
                        delta.0 = snap(if resize { spot.x + spot.w } else { spot.x }, delta.0);
                        delta.1 = snap(if resize { spot.y + spot.h } else { spot.y }, delta.1);
                    }
                    if !resize {
                        let screen = |(x, y): (f64, f64)| gpui::point(px((x * scale) as f32), px((y * scale) as f32));
                        let grab = gesture.start - self.stage.origin + screen(delta);
                        motion = Some((screen(delta) - screen(gesture.delta), grab));
                    }
                    if resize && gesture.modifiers.shift {
                        let (dw, dh) = (delta.0 / spot.w, delta.1 / spot.h);
                        let grow = if dw.abs() >= dh.abs() { dw } else { dh };
                        let factor = (1. + grow).max(MIN_SPOT / spot.w.min(spot.h));
                        delta = (spot.w * (factor - 1.), spot.h * (factor - 1.));
                    }
                }
                gesture.delta = delta;
            }
            Motion::Pan | Motion::Zoom => {}
        }
        if let Some((delta, grab)) = motion {
            self.pull(delta, Some(grab), cx);
        }
        cx.notify();
    }

    fn release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        self.track(event.position, cx);
        let Some(mut gesture) = self.gesture.take() else { return };
        match gesture.motion {
            Motion::Pan if gesture.dragged => {
                self.view = gesture.pan();
                self.changed = true;
                self.save(cx);
            }
            Motion::Pan if gesture.button == MouseButton::Right => self.right_click(gesture.item, event.position, cx),
            Motion::Pan => {}
            Motion::Zoom => {
                let rect = gesture.world_rect(self.stage.origin);
                if gesture.dragged && rect.w > 0. && rect.h > 0. {
                    self.view = Some(fit_view(&[rect], self.stage_size(), MAX_ZOOM));
                    self.changed = true;
                } else {
                    self.zoom_at(gesture.start, gesture.view.2 * if gesture.modifiers.alt { 0.67 } else { 1.5 });
                }
            }
            Motion::Marquee | Motion::Move | Motion::Resize if !gesture.dragged => {
                let toggle = command(&gesture.modifiers);
                let mut selection = gesture.before;
                if !toggle && !gesture.modifiers.shift {
                    selection.clear();
                }
                if let Some(id) = &gesture.item
                    && !(toggle && selection.remove(id))
                {
                    selection.insert(id.clone());
                }
                self.select(selection, gesture.item, cx);
            }
            Motion::Marquee => self.select(gesture.selection, None, cx),
            Motion::Move | Motion::Resize => {
                if gesture.delta != (0., 0.) {
                    let mut boxes = std::mem::take(&mut gesture.boxes);
                    for (id, spot) in self.ids.iter().zip(&mut boxes) {
                        gesture.adjust(id, spot);
                    }
                    self.checkpoint(cx);
                    let group = &gesture.selection;
                    // Lift the whole group, preserving the relative order of overlapping pictures.
                    let ranked: HashSet<_> = self.z_order.iter().collect();
                    let mut lifted: Vec<_> =
                        self.ids.iter().filter(|id| group.contains(*id) && !ranked.contains(id)).cloned().collect();
                    lifted.extend(self.z_order.iter().filter(|id| group.contains(*id)).cloned());
                    self.z_order.retain(|id| !group.contains(id));
                    self.z_order.extend(lifted);
                    self.commit_positions(boxes, cx);
                }
                self.select(gesture.selection, gesture.item, cx);
            }
        }
        cx.notify();
    }

    /// Listen in the window's capture phase so a release over the inspector, tool strip or frame ends the drag.
    pub(super) fn tracker(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let board = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = board.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let Some(button) = moved.read(cx).gesture.as_ref().map(|g| g.button) else { return };
                    if event.pressed_button == Some(button) {
                        moved.update(cx, |board, cx| board.track(event.position, cx));
                    } else if event.pressed_button.is_none() {
                        moved.update(cx, |board, cx| board.act(Action::Cancel, cx));
                    }
                });
                let released = board.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && released.read(cx).gesture.as_ref().is_some_and(|g| g.button == event.button)
                    {
                        released.update(cx, |board, cx| board.release(event, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    pub(super) fn lifting(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| g.dragged && matches!(g.motion, Motion::Move | Motion::Resize))
    }

    pub(super) fn display_boxes(&self) -> Vec<Spot> {
        let Some(gesture) = &self.gesture else { return self.boxes() };
        match gesture.motion {
            Motion::Move | Motion::Resize => {
                let mut boxes = gesture.boxes.clone();
                for (id, spot) in self.ids.iter().zip(&mut boxes) {
                    gesture.adjust(id, spot);
                }
                boxes
            }
            Motion::Marquee => gesture.boxes.clone(),
            Motion::Zoom | Motion::Pan => self.boxes(),
        }
    }

    pub(super) fn preview_selection(&self) -> Option<&HashSet<String>> {
        let gesture = self.gesture.as_ref()?;
        match gesture.motion {
            Motion::Move | Motion::Resize => Some(&gesture.selection),
            Motion::Marquee if gesture.dragged => Some(&gesture.selection),
            _ => None,
        }
    }

    pub(super) fn marquee(&self) -> Option<gpui::Div> {
        let gesture = self.gesture.as_ref()?;
        if !gesture.dragged || !matches!(gesture.motion, Motion::Marquee | Motion::Zoom) {
            return None;
        }
        let area = gesture.bounds(self.stage.origin);
        let tone =
            if matches!(gesture.motion, Motion::Marquee) && command(&gesture.modifiers) { DANGER } else { ACCENT };
        Some(
            div()
                .absolute()
                .left(area.origin.x)
                .top(area.origin.y)
                .w(area.size.width)
                .h(area.size.height)
                .border_1()
                .border_color(paint(tone))
                .bg(fade(tone, 0.15)),
        )
    }

    pub(super) fn cursor(&self, item: bool) -> CursorStyle {
        match self.gesture.as_ref().map(|g| g.motion) {
            Some(Motion::Pan | Motion::Move) => CursorStyle::ClosedHand,
            Some(Motion::Resize) => CursorStyle::ResizeUpLeftDownRight,
            _ => match self.tool {
                Tool::Hand => CursorStyle::OpenHand,
                Tool::Zoom | Tool::Marquee => CursorStyle::Crosshair,
                Tool::Select if item => CursorStyle::PointingHand,
                Tool::Select => CursorStyle::Arrow,
            },
        }
    }

    fn zoom_at(&mut self, position: Point<Pixels>, next: f64) {
        let Some((x, y, scale)) = self.view else { return };
        let point = position - self.stage.origin;
        let (u, v) = (point.x.as_f32() as f64, point.y.as_f32() as f64);
        let next = next.clamp(MIN_ZOOM, MAX_ZOOM);
        self.view = Some((u - (u - x) * next / scale, v - (v - y) * next / scale, next));
        self.changed = true;
    }

    pub(super) fn zoom_by(&mut self, position: Point<Pixels>, factor: f64, cx: &mut Context<Self>) {
        if self.gesture.is_some() || factor == 1. {
            return;
        }
        let Some((_, _, scale)) = self.view else { return };
        self.wobble = None;
        self.zoom_at(position, scale * factor);
        cx.notify();
    }
}
