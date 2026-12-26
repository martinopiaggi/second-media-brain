use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, GlobalElementId, InspectorElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ShapedLine, SharedString, Style,
    Subscription, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*,
    px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use super::theme::*;
use history::{Edit, History, Snapshot};

mod history;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        Left,
        Right,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
        Submit,
        Cancel
    ]
);

/// The modifier for editing shortcuts: Command on a Mac, Control elsewhere.
#[cfg(target_os = "macos")]
macro_rules! primary {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! primary {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

pub fn bindings() -> Vec<KeyBinding> {
    let context = Some("TextInput");
    vec![
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new(primary!("backspace"), DeleteWordLeft, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new(primary!("left"), WordLeft, context),
        KeyBinding::new(primary!("right"), WordRight, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new(primary!("a"), SelectAll, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new(primary!("v"), Paste, context),
        KeyBinding::new(primary!("x"), Cut, context),
        KeyBinding::new(primary!("c"), Copy, context),
        KeyBinding::new(primary!("z"), Undo, context),
        KeyBinding::new(primary!("shift-z"), Redo, context),
        KeyBinding::new(primary!("y"), Redo, context),
        KeyBinding::new("enter", Submit, context),
        KeyBinding::new("escape", Cancel, context),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    Edited,
    Submitted,
    Cancelled,
    Blurred,
}

/// A one-line text field: cursor, selection, clipboard and input methods.
pub struct TextInput {
    focus: FocusHandle,
    text: SharedString,
    placeholder: SharedString,
    search: bool,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    history: History,
    line: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    /// How far the text is scrolled left to keep the cursor in sight.
    scroll: Pixels,
    selecting: bool,
    _blur: Subscription,
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, window, |this, _, cx| {
            this.selecting = false;
            cx.emit(InputEvent::Blurred);
            cx.notify();
        });
        TextInput {
            focus,
            text: SharedString::default(),
            placeholder: placeholder.into(),
            search: false,
            selected: 0..0,
            reversed: false,
            marked: None,
            history: History::default(),
            line: None,
            bounds: None,
            scroll: px(0.),
            selecting: false,
            _blur: blur,
        }
    }

    pub fn search(placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { search: true, ..Self::new(placeholder, window, cx) }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the text without reporting an edit: for showing what changed elsewhere. What was typed before can't be
    /// undone from here on, even when the text is the same: it may now be another item's.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.history = History::default();
        if self.marked.take().is_some() {
            cx.notify();
        }
        if text == self.text {
            return;
        }
        self.text = text;
        self.selected = self.text.len()..self.text.len();
        self.reversed = false;
        self.scroll = px(0.);
        cx.notify();
    }

    /// Takes the keyboard with everything selected, ready to be typed over.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.selected = 0..self.text.len();
        self.reversed = false;
        cx.notify();
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn cursor(&self) -> usize {
        if self.reversed { self.selected.start } else { self.selected.end }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected = offset..offset;
        self.reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.selected.start = offset;
        } else {
            self.selected.end = offset;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.text.grapheme_indices(true).rev().find_map(|(at, _)| (at < offset).then_some(at)).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text.grapheme_indices(true).find_map(|(at, _)| (at > offset).then_some(at)).unwrap_or(self.text.len())
    }

    fn word_start(&self, offset: usize) -> usize {
        self.text[..offset]
            .split_word_bound_indices()
            .rev()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(0, |(at, _)| at)
    }

    fn word_end(&self, offset: usize) -> usize {
        self.text[offset..]
            .split_word_bound_indices()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(self.text.len(), |(at, word)| offset + at + word.len())
    }

    fn word_around(&self, offset: usize) -> Range<usize> {
        self.text
            .split_word_bound_indices()
            .map(|(at, word)| at..at + word.len())
            .find(|range| range.contains(&offset) || range.end == offset)
            .unwrap_or(offset..offset)
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let to = if self.selected.is_empty() { self.previous_boundary(self.cursor()) } else { self.selected.start };
        self.move_to(to, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let to = if self.selected.is_empty() { self.next_boundary(self.selected.end) } else { self.selected.end };
        self.move_to(to, cx);
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_start(self.cursor()), cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_end(self.cursor()), cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.text.len(), cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.len(), cx);
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.erase_to(self.previous_boundary(self.cursor()), cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.erase_to(self.next_boundary(self.cursor()), cx);
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_none() && self.selected.is_empty() {
            self.replace_whole(Some(self.word_start(self.cursor())..self.cursor()), "", cx);
        } else {
            self.replace_whole(None, "", cx);
        }
    }

    /// Removes the selection, or without one the character between the cursor and `offset`.
    fn erase_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.marked.is_some() || !self.selected.is_empty() {
            return self.replace_whole(None, "", cx);
        }
        let range = offset.min(self.cursor())..offset.max(self.cursor());
        self.replace(Some(range.clone()), "", cx);
        self.history.commit(&self.text, Edit::Erased(range));
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_whole(None, &text.replace(['\r', '\n'], " "), cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selected.clone()].to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selected.clone()].to_string()));
            self.replace_whole(None, "", cx);
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.snapshot();
        if let Some(before) = self.history.undo(now) {
            self.restore(before, cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.snapshot();
        if let Some(after) = self.history.redo(now) {
            self.restore(after, cx);
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { text: self.text.clone(), selected: self.selected.clone(), reversed: self.reversed }
    }

    fn restore(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        Snapshot { text: self.text, selected: self.selected, reversed: self.reversed } = snapshot;
        cx.emit(InputEvent::Edited);
        cx.notify();
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Submitted);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Cancelled);
    }

    /// A click in the field stays in it; a click anywhere else takes the keyboard away (see the gallery).
    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let at = self.index_at(event.position);
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        match event.click_count {
            2 => {
                let word = self.word_around(at);
                self.move_to(word.start, cx);
                self.select_to(word.end, cx);
            }
            count if count >= 3 => {
                self.move_to(0, cx);
                self.select_to(self.text.len(), cx);
            }
            _ if event.modifiers.shift => self.select_to(at, cx),
            _ => {
                self.selecting = true;
                self.move_to(at, cx);
            }
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            self.select_to(self.index_at(event.position), cx);
        }
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.bounds.as_ref(), self.line.as_ref()) else { return 0 };
        if self.text.is_empty() {
            return 0;
        }
        line.closest_index_for_x(position.x - bounds.left() + self.scroll)
    }

    /// Replaces the range, or else the text being composed, or else the selection. Returns what was replaced and
    /// where the new text is. The caller commits it to the history, unless it is still being composed.
    fn replace(
        &mut self,
        range: Option<Range<usize>>,
        new: &str,
        cx: &mut Context<Self>,
    ) -> (Range<usize>, Range<usize>) {
        self.history.begin(self.snapshot());
        let marked = self.marked.take();
        let range = range.or(marked).unwrap_or_else(|| self.selected.clone());
        self.text = format!("{}{new}{}", &self.text[..range.start], &self.text[range.end..]).into();
        let end = range.start + new.len();
        self.selected = end..end;
        self.reversed = false;
        cx.emit(InputEvent::Edited);
        cx.notify();
        (range.clone(), range.start..end)
    }

    /// An edit that is undone by itself, whatever was typed around it.
    fn replace_whole(&mut self, range: Option<Range<usize>>, new: &str, cx: &mut Context<Self>) {
        self.replace(range, new, cx);
        self.history.commit(&self.text, Edit::Whole);
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.text.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())].chars().map(char::len_utf16).sum()
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range);
        actual.replace(self.range_to_utf16(&range));
        Some(self.text[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected), reversed: self.reversed })
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = self.range_from_utf16(&range);
        self.reversed = false;
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.history.commit(&self.text, Edit::Whole);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composed = self.marked.is_some();
        let range = range.map(|range| self.range_from_utf16(&range));
        let (replaced, _) = self.replace(range, new, cx);
        let edit = if composed || new.is_empty() { Edit::Whole } else { Edit::Typed(replaced) };
        self.history.commit(&self.text, edit);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.range_from_utf16(&range));
        let (_, inserted) = self.replace(range, new, cx);
        if let Some(selected) = new_selected {
            let start = self.offset_to_utf16(inserted.start);
            let length = new.encode_utf16().count();
            self.selected =
                self.range_from_utf16(&(start + selected.start.min(length)..start + selected.end.min(length)));
        }
        self.marked = (!inserted.is_empty()).then_some(inserted);
        if self.marked.is_none() {
            self.history.commit(&self.text, Edit::Whole);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.line.as_ref()?;
        let range = self.range_from_utf16(&range);
        let left = bounds.left() - self.scroll;
        Some(Bounds::from_corners(
            point(left + line.x_for_index(range.start), bounds.top()),
            point(left + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range, bounds, window, cx).into_iter().collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.bounds?.localize(&point)?;
        let line = self.line.as_ref()?;
        Some(self.offset_to_utf16(line.closest_index_for_x(local.x + self.scroll)))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        div()
            .key_context("TextInput")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .w_full()
            .min_w_0()
            .px(px(9.))
            .py(px(4.))
            .when(!self.search, |field| {
                field
                    .corner(8.)
                    .bg(paint(RAISED))
                    .border_1()
                    .border_color(if focused { fade(ACCENT, 0.85) } else { paint(BORDER) })
                    .when(!focused, |field| field.hover(|s| s.border_color(paint(EDGE))))
            })
            .text_size(px(13.))
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(7.))
            .when(self.search, |field| {
                field.h(px(32.)).pr(px(3.)).child(icon(Icon::Search, 16., if focused { ACCENT_TEXT } else { DIM }))
            })
            .child(div().min_w_0().flex_1().overflow_hidden().child(TextField { input: cx.entity() }))
            .when(self.search && !self.text.is_empty(), |field| {
                field.child(
                    tool(
                        "clear-search",
                        Icon::Close,
                        "Clear search",
                        false,
                        cx.listener(|this, _, window, cx| {
                            this.replace_whole(Some(0..this.text.len()), "", cx);
                            this.focus(window, cx);
                        }),
                    )
                    .h(px(22.))
                    .min_w(px(22.))
                    .corner(6.)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .debug_selector(|| "clear-search".into()),
                )
            })
    }
}

/// The text, selection and cursor, painted straight from the shaped line.
struct TextField {
    input: Entity<TextInput>,
}

struct Prepainted {
    line: ShapedLine,
    scroll: Pixels,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for TextField {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepainted {
        let input = self.input.read(cx);
        let style = window.text_style();
        let (shown, color) = if input.text.is_empty() {
            (input.placeholder.clone(), paint(FAINT))
        } else {
            (input.text.clone(), style.color)
        };
        let run = TextRun {
            len: shown.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match input.marked.as_ref().filter(|_| !input.text.is_empty()) {
            Some(marked) => vec![
                TextRun { len: marked.start, ..run.clone() },
                TextRun {
                    len: marked.end - marked.start,
                    underline: Some(UnderlineStyle { color: Some(run.color), thickness: px(1.), wavy: false }),
                    ..run.clone()
                },
                TextRun { len: shown.len() - marked.end, ..run },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            None => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(shown, font_size, &runs, None);

        let cursor_x = if input.text.is_empty() { px(0.) } else { line.x_for_index(input.cursor()) };
        let width = bounds.size.width;
        let mut scroll = input.scroll;
        if cursor_x - scroll > width - px(2.) {
            scroll = cursor_x - width + px(2.);
        } else if cursor_x < scroll {
            scroll = cursor_x;
        }
        let scroll = scroll.max(px(0.));
        let left = bounds.left() - scroll;
        let (selection, cursor) = if input.selected.is_empty() || input.text.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(point(left + cursor_x, bounds.top()), size(px(1.5), bounds.size.height)),
                    paint(ACCENT),
                )),
            )
        } else {
            let selection = Bounds::from_corners(
                point(left + line.x_for_index(input.selected.start), bounds.top()),
                point(left + line.x_for_index(input.selected.end), bounds.bottom()),
            );
            (Some(fill(selection, fade(ACCENT, 0.33))), None)
        };
        Prepainted { line, scroll, cursor, selection }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepainted: &mut Prepainted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.input.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if let Some(selection) = prepainted.selection.take() {
                window.paint_quad(selection);
            }
            let origin = point(bounds.left() - prepainted.scroll, bounds.top());
            let _ = prepainted.line.paint(origin, window.line_height(), TextAlign::Left, None, window, cx);
            if focus.is_focused(window)
                && let Some(cursor) = prepainted.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
        let line = prepainted.line.clone();
        let scroll = prepainted.scroll;
        self.input.update(cx, |input, _| {
            input.line = Some(line);
            input.bounds = Some(bounds);
            input.scroll = scroll;
        });
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use second_media_brain::catalog;
    use second_media_brain_core::Library;

    use super::super::{Gallery, tests::color_pictures};
    use super::*;

    const UNDO: &str = primary!("z");
    const REDO: &str = primary!("shift-z");

    /// A focused field, in a window that sends it keystrokes.
    fn field<'a>(text: &'static str, cx: &'a mut TestAppContext) -> (Entity<TextInput>, &'a mut VisualTestContext) {
        cx.update(|cx| cx.bind_keys(bindings()));
        let (input, cx) = cx.add_window_view(|window, cx| {
            let mut input = TextInput::search("", window, cx);
            input.set_text(text, cx);
            input
        });
        cx.update(|window, _| window.activate_window());
        input.update_in(cx, |input, window, cx| {
            input.focus(window, cx);
            input.move_to(text.len(), cx);
        });
        cx.run_until_parked();
        (input, cx)
    }

    /// The text, with the selection in brackets or a bar at the cursor.
    fn shown(input: &Entity<TextInput>, cx: &mut VisualTestContext) -> String {
        input.read_with(cx, |input, _| {
            let Range { start, end } = input.selected;
            let (before, selected, after) = (&input.text[..start], &input.text[start..end], &input.text[end..]);
            if selected.is_empty() { format!("{before}|{after}") } else { format!("{before}[{selected}]{after}") }
        })
    }

    #[track_caller]
    fn press(input: &Entity<TextInput>, keys: &str, expected: &str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(keys);
        assert_eq!(shown(input, cx), expected, "after {keys}");
    }

    #[gpui::test]
    fn composing_and_committing_text_preserves_utf16_ranges(cx: &mut gpui::TestAppContext) {
        let (input, cx) = cx.add_window_view(|window, cx| TextInput::new("", window, cx));
        input.update_in(cx, |input, window, cx| {
            input.set_text("𝄞 old!", cx);
            input.replace_and_mark_text_in_range(Some(3..6), "東京", Some(1..2), window, cx);
            assert_eq!(input.text(), "𝄞 東京!");
            assert_eq!(input.marked_text_range(window, cx), Some(3..5));
            assert_eq!(input.selected_text_range(false, window, cx).unwrap().range, 4..5);
            input.replace_text_in_range(None, "京", window, cx);
            assert_eq!(input.text(), "𝄞 京!");
            assert_eq!(input.marked_text_range(window, cx), None);
            assert_eq!(input.selected_text_range(false, window, cx).unwrap().range, 4..4);
        });
    }

    #[gpui::test]
    fn typing_is_undone_by_word_and_redone_until_the_next_edit(cx: &mut TestAppContext) {
        let (input, cx) = field("", cx);
        press(&input, UNDO, "|", cx);
        cx.simulate_input("warm red light");
        press(&input, UNDO, "warm red |", cx);
        press(&input, UNDO, "warm |", cx);
        press(&input, REDO, "warm red |", cx);
        press(&input, primary!("y"), "warm red light|", cx);
        press(&input, REDO, "warm red light|", cx);
        press(&input, UNDO, "warm red |", cx);
        cx.simulate_input("sky");
        press(&input, REDO, "warm red sky|", cx);
        for expected in ["warm red |", "warm |", "|", "|"] {
            press(&input, UNDO, expected, cx);
        }
    }

    #[gpui::test]
    fn undo_restores_the_selection_and_the_cursor(cx: &mut TestAppContext) {
        let (input, cx) = field("warm light", cx);
        cx.simulate_keystrokes("shift-left shift-left");
        press(&input, "backspace", "warm lig|", cx);
        press(&input, UNDO, "warm lig[ht]", cx);
        input.read_with(cx, |input, _| assert!(input.reversed, "the selection still grows to the left"));
        press(&input, "n", "warm lign|", cx);
        press(&input, "g", "warm ligng|", cx);
        press(&input, UNDO, "warm lig[ht]", cx);
        press(&input, REDO, "warm ligng|", cx);
        press(&input, "left left x", "warm ligx|ng", cx);
        press(&input, UNDO, "warm lig|ng", cx);
    }

    #[gpui::test]
    fn runs_of_deletions_are_undone_together_and_words_apart(cx: &mut TestAppContext) {
        let (input, cx) = field("one two e\u{301}👩‍👩‍👧𝄞", cx);
        press(&input, "backspace backspace backspace", "one two |", cx);
        press(&input, UNDO, "one two e\u{301}👩‍👩‍👧𝄞|", cx);
        press(&input, "left left delete delete", "one two e\u{301}|", cx);
        press(&input, UNDO, "one two e\u{301}|👩‍👩‍👧𝄞", cx);
        press(&input, REDO, "one two e\u{301}|", cx);
        press(&input, primary!("backspace"), "one two |", cx);
        press(&input, primary!("backspace"), "one |", cx);
        press(&input, UNDO, "one two |", cx);
        press(&input, UNDO, "one two e\u{301}|", cx);
    }

    #[gpui::test]
    fn paste_cut_and_clearing_are_steps_of_their_own(cx: &mut TestAppContext) {
        let (input, cx) = field("", cx);
        cx.simulate_input("é");
        cx.write_to_clipboard(ClipboardItem::new_string("東京\n𝄞".into()));
        press(&input, primary!("v"), "é東京 𝄞|", cx);
        press(&input, "x", "é東京 𝄞x|", cx);
        press(&input, UNDO, "é東京 𝄞|", cx);
        press(&input, UNDO, "é|", cx);
        press(&input, REDO, "é東京 𝄞|", cx);
        cx.simulate_keystrokes("shift-left");
        press(&input, primary!("x"), "é東京 |", cx);
        press(&input, UNDO, "é東京 [𝄞]", cx);
        let clear = cx.debug_bounds("clear-search").unwrap().center();
        cx.simulate_click(clear, Modifiers::default());
        assert_eq!(shown(&input, cx), "|");
        press(&input, UNDO, "é東京 [𝄞]", cx);
    }

    #[gpui::test]
    fn a_composition_is_one_step_and_a_cancelled_one_none(cx: &mut TestAppContext) {
        let (input, cx) = field("𝄞 old", cx);
        cx.simulate_keystrokes("shift-left shift-left shift-left");
        let compose = |text: &str, cx: &mut VisualTestContext| {
            input.update_in(cx, |input, window, cx| input.replace_and_mark_text_in_range(None, text, None, window, cx));
        };
        compose("と", cx);
        compose("とう", cx);
        press(&input, UNDO, "𝄞 とう|", cx);
        input.update_in(cx, |input, window, cx| {
            assert_eq!(input.marked_text_range(window, cx), Some(3..5), "the input method still owns the text");
            input.replace_text_in_range(None, "東", window, cx);
            input.unmark_text(window, cx);
        });
        press(&input, "x", "𝄞 東x|", cx);
        press(&input, UNDO, "𝄞 東|", cx);
        press(&input, UNDO, "𝄞 [old]", cx);
        press(&input, REDO, "𝄞 東|", cx);

        // Left as it is, as a click elsewhere does.
        compose("京", cx);
        input.update_in(cx, |input, window, cx| input.unmark_text(window, cx));
        press(&input, UNDO, "𝄞 東|", cx);
        compose("k", cx);
        compose("", cx);
        press(&input, REDO, "𝄞 東京|", cx);
        press(&input, UNDO, "𝄞 東|", cx);
        press(&input, UNDO, "𝄞 [old]", cx);
    }

    #[gpui::test]
    fn showing_a_text_forgets_what_was_typed_even_when_it_is_the_same(cx: &mut TestAppContext) {
        let (input, cx) = field("", cx);
        cx.simulate_input("private");
        cx.simulate_keystrokes(UNDO);
        cx.simulate_input("mine");
        input.update(cx, |input, cx| input.set_text("mine", cx));
        press(&input, UNDO, "mine|", cx);
        press(&input, REDO, "mine|", cx);

        input.update_in(cx, |input, window, cx| {
            input.replace_and_mark_text_in_range(None, "とう", None, window, cx);
            input.set_text("mineとう", cx);
            assert_eq!(input.marked_text_range(window, cx), None);
        });
        press(&input, "x", "mineとうx|", cx);
        press(&input, UNDO, "mineとう|", cx);
        press(&input, UNDO, "mineとう|", cx);
    }

    #[gpui::test]
    fn undo_edits_the_draft_and_never_brings_back_another_items_text(cx: &mut TestAppContext) {
        let dir = color_pictures(&[("Red", [230, 12, 16]), ("Blue", [21, 78, 201])]);
        let library = Library::open(dir.path());
        cx.update(|cx| cx.bind_keys(bindings()));
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let select = |id: &str, cx: &mut VisualTestContext| {
            gallery.update(cx, |g, cx| g.select_only(id, cx));
            cx.run_until_parked();
        };
        let saved = |name: &str| library.read_item(name).unwrap().notes.unwrap_or_default();
        select("item0", cx);
        let notes = gallery.read_with(cx, |g, cx| g.inspector.read(cx).notes_input());
        let focus = |cx: &mut VisualTestContext| {
            notes.update_in(cx, |notes, window, cx| notes.focus(window, cx));
            cx.run_until_parked();
        };

        // Both notes are empty: the field keeps its text and the keyboard, but not its history.
        focus(cx);
        cx.simulate_input("secret");
        press(&notes, UNDO, "|", cx);
        select("item1", cx);
        press(&notes, REDO, "|", cx);
        press(&notes, UNDO, "|", cx);
        cx.simulate_input("about blue");
        select("item0", cx);
        press(&notes, UNDO, "|", cx);
        assert_eq!((saved("Red.png"), saved("Blue.png")), (String::new(), "about blue".into()));

        // What undo leaves is what Enter and losing the keyboard save, and Escape gives up.
        cx.simulate_input("warm light");
        press(&notes, UNDO, "warm |", cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(saved("Red.png"), "warm");
        focus(cx);
        press(&notes, UNDO, "[warm]", cx);
        cx.simulate_input("cold night");
        cx.simulate_keystrokes(UNDO);
        gallery.update_in(cx, |g, window, cx| window.focus(&g.focus, cx));
        cx.run_until_parked();
        assert_eq!(saved("Red.png"), "cold");
        focus(cx);
        cx.simulate_input("never mind");
        cx.simulate_keystrokes(UNDO);
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(&notes, cx), "cold|");
        focus(cx);
        press(&notes, REDO, "[cold]", cx);
        press(&notes, UNDO, "[cold]", cx);
        assert_eq!(saved("Red.png"), "cold");
    }
}
