use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window,
    div, prelude::*, px,
};
use second_media_brain::{
    layout::Layout,
    query::{KINDS, SortKey, View},
    store::FOLDER_COLORS,
};

use super::{Gallery, board::Action, system::is_web, theme::*};

const MENU_WIDTH: f32 = 256.;
const ROW: f32 = 28.0;
const SEPARATOR: f32 = 9.0;

#[derive(Debug, Clone, PartialEq)]
pub enum MenuKind {
    /// The selection: right-clicking an item selects it first unless it is already selected.
    Items,
    Folder(String),
    Grid,
    Board,
    Sort,
    /// Type, rating and colour.
    Filter,
    /// The layout, names and tile size, for a toolbar too narrow to show them as buttons.
    View,
    App,
}

pub struct Menu {
    at: (f32, f32),
    kind: MenuKind,
}

impl Menu {
    pub fn new(kind: MenuKind, position: Point<Pixels>) -> Self {
        Menu { at: (position.x.as_f32(), position.y.as_f32()), kind }
    }
}

/// The folder list for "Add to folder…" and "Move to folder…".
pub struct Picker {
    pub ids: Vec<String>,
    pub moving: bool,
}

pub enum Confirm {
    DeleteForever(Vec<String>),
    EmptyTrash,
    DeleteFolder(String),
}

type Run = Box<dyn Fn(&mut Gallery, &mut Window, &mut Context<Gallery>)>;

/// An entry of a menu, made into an element only when the menu is drawn.
enum Entry {
    Action {
        label: SharedString,
        hint: &'static str,
        danger: bool,
        checked: Option<bool>,
        keep_open: bool,
        run: Run,
    },
    Colors(String),
    /// A small heading over the entries that follow.
    Label(&'static str),
    Stars,
    /// The colours to search by, and a field for any other.
    Swatches,
    ColorCode,
    Separator,
}

impl Entry {
    fn height(&self) -> f32 {
        match self {
            Entry::Separator => SEPARATOR,
            Entry::Label(_) => 24.,
            Entry::ColorCode => 36.,
            _ => ROW,
        }
    }
}

fn action(
    label: impl Into<SharedString>,
    hint: &'static str,
    run: impl Fn(&mut Gallery, &mut Window, &mut Context<Gallery>) + 'static,
) -> Entry {
    Entry::Action { label: label.into(), hint, danger: false, checked: None, keep_open: false, run: Box::new(run) }
}

fn danger(
    label: impl Into<SharedString>,
    hint: &'static str,
    run: impl Fn(&mut Gallery, &mut Window, &mut Context<Gallery>) + 'static,
) -> Entry {
    Entry::Action { label: label.into(), hint, danger: true, checked: None, keep_open: false, run: Box::new(run) }
}

/// One choice of several, ticked when it is the current one.
fn choice(
    label: impl Into<SharedString>,
    on: bool,
    run: impl Fn(&mut Gallery, &mut Window, &mut Context<Gallery>) + 'static,
) -> Entry {
    Entry::Action {
        label: label.into(),
        hint: "",
        danger: false,
        checked: Some(on),
        keep_open: false,
        run: Box::new(run),
    }
}

/// A box among several that can all be ticked: the menu stays open to tick more.
fn tick(
    label: impl Into<SharedString>,
    on: bool,
    run: impl Fn(&mut Gallery, &mut Window, &mut Context<Gallery>) + 'static,
) -> Entry {
    Entry::Action {
        label: label.into(),
        hint: "",
        danger: false,
        checked: Some(on),
        keep_open: true,
        run: Box::new(run),
    }
}

/// An action that leaves the menu open, to do it again.
fn again(
    label: impl Into<SharedString>,
    hint: &'static str,
    run: impl Fn(&mut Gallery, &mut Window, &mut Context<Gallery>) + 'static,
) -> Entry {
    Entry::Action { label: label.into(), hint, danger: false, checked: None, keep_open: true, run: Box::new(run) }
}

impl Gallery {
    fn entries(&self, kind: &MenuKind) -> Vec<Entry> {
        match kind {
            MenuKind::Items => self.item_entries(),
            MenuKind::Folder(id) => self.folder_entries(id),
            MenuKind::Grid => self.grid_entries(),
            MenuKind::Board => vec![
                action("Frame selection", "F", |this, _, cx| this.board_action(Action::Frame, cx)),
                action("Fit all", "Home", |this, _, cx| this.board_action(Action::Fit, cx)),
                action("Actual size", "Ctrl+0", |this, _, cx| this.board_action(Action::ActualSize, cx)),
                Entry::Separator,
                action("Select all on board", "Ctrl+A", |this, _, cx| this.board_action(Action::SelectAll, cx)),
                action("Toggle grid snapping", "G", |this, _, cx| this.board_action(Action::Snap, cx)),
                Entry::Separator,
                action("Float board", "Shift+B", |this, _, cx| this.float_board(cx)),
                action("Close board", "B", |this, _, cx| this.close_board(cx)),
            ],
            MenuKind::Sort => self.sort_entries(),
            MenuKind::Filter => self.filter_entries(),
            MenuKind::View => self.view_entries(),
            MenuKind::App => {
                let mut entries = vec![
                    action("Open another library\u{2026}", "", |this, window, cx| {
                        this.choose_library(false, window, cx)
                    }),
                    action("New library\u{2026}", "", |this, window, cx| this.choose_library(true, window, cx)),
                    action("Show library folder", "", |this, _, cx| {
                        let root = this.library_path();
                        if let Err(err) = super::system::open(&root) {
                            this.status = format!("Couldn't open {}: {err}", root.display()).into();
                            cx.notify();
                        }
                    }),
                    action("Import\u{2026}", "Ctrl+O", |this, _, cx| this.import_dialog(cx)),
                    action("Paste links or files", "Ctrl+V", |this, _, cx| this.paste(cx)),
                    Entry::Separator,
                    action("Appearance\u{2026}", "", |this, window, cx| this.open_settings(window, cx)),
                    action("Browser extension\u{2026}", "", |this, _, cx| this.open_extension(cx)),
                    action("Keyboard shortcuts", "?", |this, _, cx| this.show_help(cx)),
                ];
                if self.floating_count() > 0 {
                    entries.push(Entry::Separator);
                    entries.push(action("Take clicks back", "Ctrl+Shift+T", |this, _, cx| this.take_clicks_back(cx)));
                }
                entries
            }
        }
    }

    fn sort_entries(&self) -> Vec<Entry> {
        let current = self.query.sort;
        let mut entries: Vec<Entry> = SortKey::ALL
            .into_iter()
            .map(|key| choice(key.label(), key == current, move |this, _, cx| this.set_sort(key, None, cx)))
            .collect();
        entries.push(Entry::Separator);
        if current == SortKey::Random {
            entries.push(action("Shuffle again", "", |this, _, cx| this.set_sort(SortKey::Random, None, cx)));
            return entries;
        }
        for descending in [true, false] {
            let on = self.query.descending == descending;
            entries.push(choice(direction_label(current, descending), on, move |this, _, cx| {
                this.set_sort(current, Some(descending), cx)
            }));
        }
        entries
    }

    fn view_entries(&self) -> Vec<Entry> {
        let current = self.prefs.layout;
        let mut entries: Vec<Entry> = Layout::ALL
            .into_iter()
            .map(|layout| choice(layout.label(), layout == current, move |this, _, cx| this.set_layout(layout, cx)))
            .collect();
        entries.push(Entry::Separator);
        entries.push(tick("Names under the tiles", self.prefs.captions, |this, _, cx| this.toggle_captions(cx)));
        entries.push(again("Bigger tiles", "]", |this, _, cx| this.resize_tiles(1., cx)));
        entries.push(again("Smaller tiles", "[", |this, _, cx| this.resize_tiles(-1., cx)));
        entries
    }

    /// Every filter at once, the menu staying open while they change, as in the web app.
    fn filter_entries(&self) -> Vec<Entry> {
        let mut entries = vec![Entry::Label("Type")];
        for kind in KINDS {
            let on = self.query.kinds.iter().any(|have| have == kind);
            entries.push(tick(kind_label(kind), on, move |this, _, cx| {
                this.set_query(
                    |query| match query.kinds.iter().position(|have| have == kind) {
                        Some(place) => {
                            query.kinds.remove(place);
                        }
                        None => query.kinds.push(kind.to_string()),
                    },
                    cx,
                )
            }));
        }
        entries.extend([Entry::Separator, Entry::Label("Minimum rating"), Entry::Stars]);
        entries.extend([Entry::Separator, Entry::Label("Colour"), Entry::Swatches, Entry::ColorCode]);
        if self.query.filters() > 0 {
            entries.push(Entry::Separator);
            entries.push(action("Clear all filters", "", |this, _, cx| this.clear_filters(false, cx)));
        }
        entries
    }

    fn item_entries(&self) -> Vec<Entry> {
        let count = self.selection.len();
        if count == 0 {
            return self.grid_entries();
        }
        if self.query.view == View::Trash {
            return vec![
                action(
                    if count > 1 { format!("Restore {count} items") } else { "Restore".into() },
                    "",
                    |this, _, cx| this.restore_selection(cx),
                ),
                Entry::Separator,
                danger("Delete forever", "Del", |this, _, cx| {
                    this.ask(Confirm::DeleteForever(this.selected_ids()), cx)
                }),
            ];
        }
        let mut entries = Vec::new();
        if let Some(tile) = self.single() {
            let id = tile.id.clone();
            entries.push(action("Preview", "Space", move |this, window, cx| this.open_viewer(&id, window, cx)));
            if tile.file.is_some() {
                entries.push(action("Open with the default app", "Enter", |this, _, cx| this.open_current(cx)));
                entries.push(action("Show in folder", "", |this, _, cx| this.reveal_current(cx)));
            }
            if let Some(url) = tile.url.clone().filter(|url| is_web(url)) {
                let copied = url.clone();
                entries.push(action("Open link", "", move |this, _, cx| this.open_link(&url, cx)));
                entries.push(action("Copy link", "", move |this, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    this.status = "Link copied".into();
                    cx.notify();
                }));
            }
            if tile.file.is_some() {
                entries.push(action("Copy path", "Ctrl+C", |this, _, cx| this.copy_paths(cx)));
            }
        } else {
            if !self.board_open() {
                entries.push(action(format!("Open {count} on a board"), "B", |this, _, cx| this.toggle_board(cx)));
                entries.push(action("Float them over other apps", "Shift+B", |this, _, cx| this.float_board(cx)));
            }
            entries.push(action("Copy paths", "Ctrl+C", |this, _, cx| this.copy_paths(cx)));
        }
        entries.push(Entry::Separator);
        entries.push(action("Add to folder\u{2026}", "", |this, _, cx| this.open_picker(false, cx)));
        entries.push(action("Move to folder\u{2026}", "", |this, _, cx| this.open_picker(true, cx)));
        if let View::Folder(folder) = &self.query.view {
            let folder = folder.clone();
            entries.push(action("Remove from this folder", "", move |this, _, cx| {
                let ids = this.selected_ids();
                this.remove_from_folder(ids, &folder, cx)
            }));
        }
        entries.push(Entry::Separator);
        if self.board_open() {
            entries.push(action("Frame selection", "F", |this, _, cx| this.board_action(Action::Frame, cx)));
            entries
                .push(action("Select all on board", "Ctrl+A", |this, _, cx| this.board_action(Action::SelectAll, cx)));
        } else {
            entries.push(action("Select all", "Ctrl+A", |this, _, cx| this.select_all(cx)));
        }
        entries.push(danger(
            if count > 1 { format!("Move {count} items to the trash") } else { "Move to the trash".into() },
            "Del",
            |this, _, cx| this.trash_selection(cx),
        ));
        entries
    }

    fn folder_entries(&self, id: &str) -> Vec<Entry> {
        let Some(folder) = self.folder(id) else { return Vec::new() };
        let owned = |id: &str| id.to_string();
        let (open, board, float, child, rename, top, delete) =
            (owned(id), owned(id), owned(id), owned(id), owned(id), owned(id), owned(id));
        let mut entries = vec![
            action("Open", "", move |this, _, cx| this.set_view(View::Folder(open.clone()), cx)),
            action("Open its board", "", move |this, _, cx| {
                this.set_view(View::Folder(board.clone()), cx);
                this.toggle_board(cx);
            }),
            action("Float its board over other apps", "", move |this, _, cx| {
                this.set_view(View::Folder(float.clone()), cx);
                this.float_board(cx);
            }),
            Entry::Separator,
            action("New subfolder", "", move |this, _, cx| this.new_folder(Some(child.clone()), cx)),
            action("Rename", "", move |this, _, cx| this.start_rename(&rename, cx)),
            Entry::Colors(id.to_string()),
        ];
        if folder.parent.is_some() {
            entries.push(action("Move to the top level", "", move |this, _, cx| this.move_folder(&top, None, cx)));
        }
        entries.push(Entry::Separator);
        entries
            .push(danger("Delete folder", "", move |this, _, cx| this.ask(Confirm::DeleteFolder(delete.clone()), cx)));
        entries
    }

    fn grid_entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        let folder = match &self.query.view {
            View::Folder(id) => Some(id.clone()),
            _ => None,
        };
        if folder.is_some() && self.selection.len() < 2 {
            entries.push(action("Open the folder's board", "B", |this, _, cx| this.toggle_board(cx)));
            entries.push(action("Float it over other apps", "Shift+B", |this, _, cx| this.float_board(cx)));
        }
        if self.selection.len() > 1 {
            entries.push(action(format!("Open {} on a board", self.selection.len()), "B", |this, _, cx| {
                this.toggle_board(cx)
            }));
            entries.push(action("Float them over other apps", "Shift+B", |this, _, cx| this.float_board(cx)));
        }
        if !entries.is_empty() {
            entries.push(Entry::Separator);
        }
        if self.query.view != View::Trash {
            entries.push(action("Import\u{2026}", "Ctrl+O", |this, _, cx| this.import_dialog(cx)));
            entries.push(action("Paste links or files", "Ctrl+V", |this, _, cx| this.paste(cx)));
            let label = if folder.is_some() { "New subfolder" } else { "New folder" };
            entries.push(action(label, "", move |this, _, cx| this.new_folder(folder.clone(), cx)));
        }
        entries.push(action("Select all", "Ctrl+A", |this, _, cx| this.select_all(cx)));
        entries
    }

    pub(super) fn menu_layer(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let entries = self.entries(&menu.kind);
        if entries.is_empty() {
            return None;
        }
        let height: f32 = entries.iter().map(Entry::height).sum::<f32>() + 12.;
        let ticks = entries.iter().any(|entry| matches!(entry, Entry::Action { checked: Some(_), .. }));
        let viewport = window.viewport_size();
        let x = menu.at.0.min(viewport.width.as_f32() - MENU_WIDTH - 8.).max(4.);
        let y = menu.at.1.min(viewport.height.as_f32() - height - 8.).max(4.);
        let rows: Vec<AnyElement> = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                Entry::Separator => div().my(px(4.)).h(px(1.)).bg(paint(BORDER)).into_any_element(),
                Entry::Colors(id) => self.color_row(id, cx),
                Entry::Label(text) => div()
                    .h(px(24.))
                    .px(px(10.))
                    .pt(px(8.))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(paint(FAINT))
                    .child(text)
                    .into_any_element(),
                Entry::Stars => self.rating_row(cx),
                Entry::Swatches => self.swatch_row(cx),
                Entry::ColorCode => self.color_code_row(),
                Entry::Action { label, hint, danger, checked, keep_open, run } => div()
                    .id(("menu", index))
                    .h(px(ROW))
                    .px(px(10.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .corner(7.)
                    .cursor_pointer()
                    .text_size(px(13.))
                    .when(checked == Some(true), |row| row.text_color(paint(ACCENT_TEXT)))
                    .when(danger, |row| row.text_color(paint(DANGER)))
                    .hover(|style| style.bg(paint(HOVER)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .when(ticks, |line| {
                                line.child(
                                    div().w(px(18.)).text_color(paint(ACCENT_TEXT)).child(if checked == Some(true) {
                                        "\u{2713}"
                                    } else {
                                        ""
                                    }),
                                )
                            })
                            .child(label),
                    )
                    .child(div().text_xs().text_color(paint(FAINT)).child(hint))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !keep_open {
                            this.menu = None;
                        }
                        run(this, window, cx);
                        cx.notify();
                    }))
                    .into_any_element(),
            })
            .collect();
        Some(
            div()
                .id("menu-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.dismiss(cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.dismiss(cx);
                    }),
                )
                .child(
                    div()
                        .id("menu")
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(MENU_WIDTH))
                        .p(px(6.))
                        .corner(13.)
                        .bg(gradient(paint(FLOAT), fade(PANEL, 0.985)))
                        .border_1()
                        .border_color(paint(EDGE))
                        .shadow_xl()
                        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    fn rating_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.query.min_rating;
        div()
            .h(px(ROW))
            .px(px(8.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.))
            .children((1..=5u8).map(|stars| {
                div()
                    .id(("min-rating", stars as usize))
                    .px(px(3.))
                    .cursor_pointer()
                    .text_base()
                    .text_color(paint(if stars <= current { STAR } else { FAINT }))
                    .hover(|style| style.text_color(paint(STAR)))
                    .child("\u{2605}")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_query(|query| query.min_rating = if query.min_rating == stars { 0 } else { stars }, cx)
                    }))
            }))
            .into_any_element()
    }

    fn color_row(&self, id: String, cx: &mut Context<Self>) -> AnyElement {
        let current = self.folder(&id).and_then(|folder| folder.color.clone());
        let swatches = std::iter::once(None).chain(FOLDER_COLORS.iter().map(|color| Some(*color))).enumerate().map(
            |(index, color)| {
                let folder = id.clone();
                let on = current.as_deref() == color;
                div()
                    .id(("menu-color", index))
                    .size(px(16.))
                    .circular()
                    .cursor_pointer()
                    .border_2()
                    .border_color(paint(if on { TEXT } else { PANEL }))
                    .bg(swatch(color, RAISED))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.set_folder_color(&folder, color, cx);
                    }))
            },
        );
        div().h(px(ROW)).px(px(10.)).flex().flex_row().items_center().gap(px(5.)).children(swatches).into_any_element()
    }

    pub(super) fn picker_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let title = format!("{} {} to\u{2026}", if picker.moving { "Move" } else { "Add" }, plural(picker.ids.len()));
        let rows: Vec<AnyElement> = self
            .tree
            .rows(|_| true)
            .into_iter()
            .map(|(at, depth)| {
                let folder = &self.folders[at];
                let id = folder.id.clone();
                let count = self.folder_counts.get(&folder.id).copied().unwrap_or(0);
                div()
                    .id(("pick", at))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .py(px(5.))
                    .pl(px(8. + depth as f32 * 14.))
                    .pr(px(8.))
                    .corner(6.)
                    .cursor_pointer()
                    .hover(|style| style.bg(paint(HOVER)))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(folder.name.clone()),
                    )
                    .child(div().flex_shrink_0().text_xs().text_color(paint(FAINT)).child(count.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_folder(&id, cx)))
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        Some(
            scrim("picker")
                .child(
                    dialog(380.)
                        .max_h(px(560.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().id("picker-list").flex().flex_col().overflow_y_scroll().children(rows).when(
                            empty,
                            |list| {
                                list.child(
                                    div()
                                        .text_sm()
                                        .text_color(paint(DIM))
                                        .child("No folders yet: create one in the sidebar."),
                                )
                            },
                        ))
                        .child(div().flex().flex_row().justify_end().child(button(
                            "picker-cancel",
                            "Cancel",
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.dismiss(cx);
                            }),
                        ))),
                )
                .into_any_element(),
        )
    }

    pub(super) fn confirm_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirm = self.confirm.as_ref()?;
        let (title, message, verb) = match confirm {
            Confirm::DeleteForever(ids) => (
                format!("Delete {} for good?", plural(ids.len())),
                "Their files are removed from disk. This can't be undone.",
                "Delete forever",
            ),
            Confirm::EmptyTrash => (
                format!("Empty the trash ({})?", plural(self.stats.trash)),
                "Their files are removed from disk. This can't be undone.",
                "Empty trash",
            ),
            Confirm::DeleteFolder(id) => {
                let name = self.folder(id).map(|folder| folder.name.clone()).unwrap_or_default();
                (
                    format!("Delete \u{201c}{name}\u{201d}?"),
                    "The folder and its subfolders go. The items in them stay in the library.",
                    "Delete folder",
                )
            }
        };
        Some(
            scrim("confirm")
                .child(
                    dialog(420.)
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_sm().text_color(paint(DIM)).child(message))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.))
                                .child(button(
                                    "confirm-cancel",
                                    "Cancel  (Esc)",
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.dismiss(cx);
                                    }),
                                ))
                                .child(danger_button(
                                    "confirm-ok",
                                    format!("{verb}  (Enter)"),
                                    cx.listener(|this, _, _, cx| this.run_confirmed(cx)),
                                )),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn help_layer(&self, cx: &mut Context<Self>) -> AnyElement {
        scrim("help")
            .on_click(cx.listener(|this, _, _, cx| {
                this.dismiss(cx);
            }))
            .child(
                dialog(600.)
                    .id("shortcuts")
                    .max_h(gpui::relative(0.9))
                    .overflow_y_scroll()
                    .gap(px(5.))
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).pb(px(6.)).child("Keyboard and mouse"))
                    .children(SHORTCUTS.iter().map(|(keys, what)| {
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.))
                            .flex_shrink_0()
                            .text_size(px(13.))
                            .child(div().w(px(210.)).flex_shrink_0().text_color(paint(ACCENT_TEXT)).child(*keys))
                            .child(div().flex_1().min_w_0().text_color(paint(TEXT)).child(*what))
                    }))
                    .child(
                        div()
                            .pt(px(8.))
                            .text_xs()
                            .text_color(paint(FAINT))
                            .child("Click anywhere or press Esc to close"),
                    ),
            )
            .into_any_element()
    }
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("Space, double-click", "Preview the item; Space again closes it"),
    ("Drag, scroll, double-click", "Pan, zoom at the pointer or toggle zoom in preview"),
    ("+ / −, F, Ctrl+0", "In preview: zoom, fit and center, or show at 100%"),
    ("K or a click, M", "In the preview of a video: play and pause, mute"),
    ("Enter", "Open with the default app"),
    ("Arrow keys", "Move between items; in the preview, the next one"),
    ("Page Up, Page Down, Home, End", "Scroll the grid"),
    ("Click, Ctrl+click, Shift+click", "Select one, add one, select a range"),
    ("Drag on empty space", "Select everything the box touches"),
    ("Ctrl+A, Esc", "Select all; close, or clear the selection"),
    ("1 to 5, 0", "Rate, or clear the rating"),
    ("Delete", "Move to the trash; in the trash, delete for good"),
    ("Ctrl+C", "Copy the file paths"),
    ("/ or Ctrl+F", "Search; #tag finds tags"),
    ("Alt+R in search", "Toggle regular expressions, e.g. ^sketch.*[0-9]$"),
    ("Ctrl+B", "Show or hide the sidebar"),
    ("I", "Show or hide details for the selection, folder or trash"),
    ("Ctrl+O", "Import files"),
    ("Ctrl+V", "Paste media, files or links"),
    ("[ and ]", "Tile size, or background opacity on a floating board"),
    ("B", "A board of the selection, or of the folder"),
    ("Shift+B", "The board in a window that floats over other apps, as a reference"),
    ("Right-drag or middle-drag", "Pan the board from anywhere; scroll to zoom at the pointer"),
    ("V, M, H, Z", "Board tools: select and move, marquee, hand, zoom"),
    ("Shift / Ctrl + marquee", "Add to or subtract from the selection"),
    ("Drag a selected corner", "Resize the image; hold Shift to keep its proportions"),
    ("F, Home, Ctrl+0", "Frame the selection, fit all, or zoom to 100%"),
    ("G, Alt-drag", "Toggle grid snapping or bypass it for one drag"),
    ("Arrows, Shift+arrows", "Nudge selected images by 1 or 10 board units"),
    ("Esc, Ctrl+Z, Ctrl+Shift+Z", "Cancel a drag, undo or redo a layout edit"),
    ("Right-click", "Everything that can be done to what is under the pointer"),
    ("Drag tiles", "Onto a folder, a tag or the trash; or out to another app"),
    ("Drag a folder", "Onto another to nest it, onto Folders for the top level"),
    ("Double-click a folder", "Rename it"),
    ("\u{25b8} beside a folder", "Show or hide its subfolders"),
    ("Drop files on the window", "Import them, into the open folder"),
];

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "image" => "Images",
        "gif" => "GIFs",
        "video" => "Videos",
        _ => "Other",
    }
}

/// What "descending" means for a sort, in words: an arrow alone doesn't say which end comes first.
pub fn direction_label(key: SortKey, descending: bool) -> &'static str {
    match (key, descending) {
        (SortKey::Created | SortKey::Posted, true) => "Newest first",
        (SortKey::Created | SortKey::Posted, false) => "Oldest first",
        (SortKey::Name, true) => "Z to A",
        (SortKey::Name, false) => "A to Z",
        (SortKey::Size | SortKey::Dimensions, true) => "Largest first",
        (SortKey::Size | SortKey::Dimensions, false) => "Smallest first",
        (SortKey::Rating, true) => "Highest first",
        (SortKey::Rating, false) => "Lowest first",
        (SortKey::Random, _) => "Shuffled",
    }
}

/// The sort in a few words, for the toolbar.
pub fn sort_summary(key: SortKey, descending: bool) -> &'static str {
    match (key, descending) {
        (SortKey::Posted, true) => "Newest posts",
        (SortKey::Posted, false) => "Oldest posts",
        (SortKey::Size, true) => "Biggest files",
        (SortKey::Size, false) => "Smallest files",
        (SortKey::Dimensions, true) => "Most pixels",
        (SortKey::Dimensions, false) => "Fewest pixels",
        (SortKey::Rating, true) => "Best rated",
        (SortKey::Rating, false) => "Least rated",
        _ => direction_label(key, descending),
    }
}
