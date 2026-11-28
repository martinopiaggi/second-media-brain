use abacus_desktop::{FOLDER_COLORS, KINDS, SortKey, View, folder_tree, set_folder_color, set_folder_parent, set_folders};
use gpui::{
    AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point, SharedString,
    Window, div, prelude::*, px, rgb, rgba,
};

use super::{BAR, Confirm, Field, Gallery, open_with_system, plural, reveal_in_folder, widgets::*};

const MENU_WIDTH: f32 = 230.0;
const ROW: f32 = 28.0;

#[derive(Clone)]
pub(super) enum MenuKind {
    /// The selection: right-clicking an item selects it first unless it is already selected.
    Items,
    Folder(String),
    Grid,
    /// Toolbar dropdowns: every choice listed, the current one ticked.
    Sort,
    Kind,
    Rating,
    App,
}

pub(super) struct Menu {
    at: (f32, f32),
    kind: MenuKind,
}

/// The folder list shown for "Add to folder…" and "Move to folder…".
pub(super) struct Picker {
    ids: Vec<String>,
    moving: bool,
}

/// One entry of a menu, made into an element only when the menu is drawn.
enum Entry {
    Action { label: String, hint: &'static str, danger: bool, checked: Option<bool>, keep_open: bool, run: Run },
    Colors(String),
    Separator,
}

type Run = Box<dyn Fn(&mut Gallery, &mut Window, &mut Context<Gallery>)>;

fn action(label: impl Into<String>, hint: &'static str, run: impl Fn(&mut Gallery, &mut Context<Gallery>) + 'static) -> Entry {
    Entry::Action { label: label.into(), hint, danger: false, checked: None, keep_open: false, run: Box::new(move |this, _, cx| run(this, cx)) }
}

fn danger(label: impl Into<String>, hint: &'static str, run: impl Fn(&mut Gallery, &mut Context<Gallery>) + 'static) -> Entry {
    Entry::Action { label: label.into(), hint, danger: true, checked: None, keep_open: false, run: Box::new(move |this, _, cx| run(this, cx)) }
}

/// One choice of several: ticked when it is the current one.
fn choice(label: impl Into<String>, on: bool, run: impl Fn(&mut Gallery, &mut Context<Gallery>) + 'static) -> Entry {
    Entry::Action { label: label.into(), hint: "", danger: false, checked: Some(on), keep_open: false, run: Box::new(move |this, _, cx| run(this, cx)) }
}

impl Gallery {
    pub(super) fn open_menu(&mut self, kind: MenuKind, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(Menu { at: (position.x.as_f32(), position.y.as_f32()), kind });
        cx.notify();
    }

    /// A toolbar dropdown opens just under the toolbar, where the click was.
    pub(super) fn open_dropdown(&mut self, kind: MenuKind, event: &gpui::ClickEvent, cx: &mut Context<Self>) {
        self.blur(cx);
        let x = (event.position().x.as_f32() - 24.).max(4.);
        self.menu = Some(Menu { at: (x, BAR - 4.), kind });
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn entries(&self, kind: &MenuKind) -> Vec<Entry> {
        match kind {
            MenuKind::Items => self.item_entries(),
            MenuKind::Folder(id) => self.folder_entries(id),
            MenuKind::Grid => self.grid_entries(),
            MenuKind::Sort => self.sort_entries(),
            MenuKind::Kind => self.kind_entries(),
            MenuKind::Rating => self.rating_entries(),
            MenuKind::App => self.app_entries(),
        }
    }

    fn sort_entries(&self) -> Vec<Entry> {
        let current = self.query.sort;
        let mut entries: Vec<Entry> = SortKey::ALL
            .into_iter()
            .map(|key| choice(key.label(), key == current, move |this, cx| this.set_sort(key, None, cx)))
            .collect();
        if current == SortKey::Random {
            entries.push(Entry::Separator);
            entries.push(action("Shuffle again", "", |this, cx| this.set_sort(SortKey::Random, None, cx)));
            return entries;
        }
        entries.push(Entry::Separator);
        for descending in [true, false] {
            let on = self.query.descending == descending;
            entries.push(choice(direction_label(current, descending), on, move |this, cx| {
                this.set_sort(current, Some(descending), cx)
            }));
        }
        entries
    }

    fn kind_entries(&self) -> Vec<Entry> {
        let mut entries = vec![
            choice("All types", self.query.kinds.is_empty(), |this, cx| this.set_query(|query| query.kinds.clear(), cx)),
            Entry::Separator,
        ];
        for kind in KINDS {
            let on = self.query.kinds.iter().any(|have| have == kind);
            entries.push(checkbox(kind_label(kind), on, move |this, cx| {
                this.set_query(
                    |query| {
                        if let Some(place) = query.kinds.iter().position(|have| have == kind) {
                            query.kinds.remove(place);
                        } else {
                            query.kinds.push(kind.to_string());
                        }
                    },
                    cx,
                )
            }));
        }
        entries
    }

    fn rating_entries(&self) -> Vec<Entry> {
        let current = self.query.min_rating;
        (0..=5u8)
            .map(|rating| {
                let label = if rating == 0 { "Any rating".to_string() } else { format!("{}  and up", "\u{2605}".repeat(rating as usize)) };
                choice(label, rating == current, move |this, cx| this.set_query(|query| query.min_rating = rating, cx))
            })
            .collect()
    }

    fn app_entries(&self) -> Vec<Entry> {
        let library = self.library.clone();
        vec![
            action("Open another library\u{2026}", "", |this, cx| this.choose_library(cx)),
            action("Show the library in Explorer", "", move |_, _| open_with_system(&library)),
            Entry::Separator,
            action("Keyboard shortcuts", "?", |this, cx| {
                this.help = true;
                cx.notify();
            }),
        ]
    }

    fn item_entries(&self) -> Vec<Entry> {
        let ids = self.selected_ids();
        let count = ids.len();
        if count == 0 {
            return self.grid_entries();
        }
        if self.query.view == View::Trash {
            return vec![
                action(if count > 1 { format!("Restore {count} items") } else { "Restore".into() }, "", |this, cx| this.restore_selection(cx)),
                Entry::Separator,
                danger("Delete forever", "Del", |this, cx| {
                    this.confirm = Some(Confirm::DeleteForever(this.selected_ids()));
                    cx.notify();
                }),
            ];
        }
        let mut entries = Vec::new();
        if let Some(tile) = self.single() {
            let id = tile.id.clone();
            entries.push(Entry::Action {
                label: "Preview".into(),
                hint: "Space",
                danger: false,
                checked: None,
                keep_open: false,
                run: Box::new(move |this, window, cx| this.open_viewer(id.clone(), window, cx)),
            });
            if let Some(file) = tile.file.clone() {
                let open = file.clone();
                entries.push(action("Open with default app", "Enter", move |_, _| open_with_system(&open)));
                entries.push(action("Show in Explorer", "", move |_, _| reveal_in_folder(&file)));
            }
            if let Some(url) = tile.url.clone().filter(|url| url.starts_with("http://") || url.starts_with("https://")) {
                let label = if tile.source == "x" { "Open post on X" } else { "Open source page" };
                let copied = url.clone();
                entries.push(action(label, "", move |_, _| open_url(&url)));
                entries.push(action("Copy link", "", move |this, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()));
                    this.status = "Link copied".into();
                    cx.notify();
                }));
            }
            entries.push(action("Copy path", "Ctrl+C", |this, cx| this.copy_paths(cx)));
        } else {
            entries.push(action(format!("Open {count} in a board"), "B", |this, cx| this.toggle_board(cx)));
            entries.push(action("Copy paths", "Ctrl+C", |this, cx| this.copy_paths(cx)));
        }
        entries.push(Entry::Separator);
        entries.push(action("Add to folder\u{2026}", "", |this, cx| this.open_picker(false, cx)));
        entries.push(action("Move to folder\u{2026}", "", |this, cx| this.open_picker(true, cx)));
        if let View::Folder(folder) = &self.query.view {
            let folder = folder.clone();
            entries.push(action("Remove from this folder", "", move |this, cx| {
                let ids = this.selected_ids();
                this.remove_from_folder(ids, folder.clone(), cx)
            }));
        }
        entries.push(Entry::Separator);
        entries.push(action("Select all", "Ctrl+A", |this, cx| this.select_all(cx)));
        entries.push(danger(
            if count > 1 { format!("Move {count} items to the trash") } else { "Move to the trash".into() },
            "Del",
            |this, cx| this.trash_selection(cx),
        ));
        entries
    }

    fn folder_entries(&self, id: &str) -> Vec<Entry> {
        let Some(folder) = self.folders.iter().find(|folder| folder.id == id) else { return Vec::new() };
        let (board, child, rename, top, delete) = (id.to_string(), id.to_string(), id.to_string(), id.to_string(), id.to_string());
        let mut entries = vec![
            action("Open board", "", move |this, cx| {
                this.set_view(View::Folder(board.clone()), cx);
                this.toggle_board(cx);
            }),
            Entry::Separator,
            action("New subfolder", "", move |this, cx| this.new_folder(Some(child.clone()), cx)),
            action("Rename", "", move |this, cx| this.start_field(Field::FolderName(rename.clone()), cx)),
            Entry::Colors(id.to_string()),
        ];
        if folder.parent.is_some() {
            entries.push(action("Move to the top level", "", move |this, cx| this.move_folder(top.clone(), None, cx)));
        }
        entries.push(Entry::Separator);
        entries.push(danger("Delete folder", "", move |this, cx| {
            this.confirm = Some(Confirm::DeleteFolder(delete.clone()));
            cx.notify();
        }));
        entries
    }

    fn grid_entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        let folder = match &self.query.view {
            View::Folder(id) => Some(id.clone()),
            _ => None,
        };
        if folder.is_some() && self.selection.len() < 2 {
            entries.push(action("Open folder board", "B", |this, cx| this.toggle_board(cx)));
        }
        if self.selection.len() > 1 {
            entries.push(action(format!("Open {} in a board", self.selection.len()), "B", |this, cx| this.toggle_board(cx)));
        }
        if !entries.is_empty() {
            entries.push(Entry::Separator);
        }
        if self.query.view != View::Trash {
            entries.push(action("Import\u{2026}", "", |this, cx| this.import_dialog(cx)));
            entries.push(action("New folder", "", move |this, cx| this.new_folder(folder.clone(), cx)));
        }
        entries.push(action("Select all", "Ctrl+A", |this, cx| this.select_all(cx)));
        entries
    }

    /// Nests the folder in `parent`, or brings it to the top level.
    pub(super) fn move_folder(&mut self, id: String, parent: Option<String>, cx: &mut Context<Self>) {
        let current = self.folders.iter().find(|folder| folder.id == id).and_then(|folder| folder.parent.clone());
        if current == parent || parent.as_deref() == Some(id.as_str()) {
            return;
        }
        if self.report(set_folder_parent(&self.library, &id, parent.as_deref()), "Folder moved").is_some()
            && let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id)
        {
            folder.parent = parent;
        }
        self.refresh();
        cx.notify();
    }

    fn set_color(&mut self, id: &str, color: Option<&str>, cx: &mut Context<Self>) {
        if self.report(set_folder_color(&self.library, id, color), "Colour saved").is_some()
            && let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id)
        {
            folder.color = color.map(str::to_string);
        }
        cx.notify();
    }

    pub(super) fn import_dialog(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match chosen.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    this.update(cx, |this, cx| {
                        this.status = format!("Couldn't open the file dialog: {err:#}");
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            this.update(cx, |this, cx| this.import_paths(paths, cx)).ok();
        })
        .detach();
    }

    fn open_picker(&mut self, moving: bool, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if !ids.is_empty() {
            self.picker = Some(Picker { ids, moving });
        }
        cx.notify();
    }

    /// Adds the items to the folder. Moving also takes them out of the folder on screen, or out of every folder
    /// when the view isn't one, as the web app does.
    fn pick_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else { return };
        let from = match &self.query.view {
            View::Folder(id) => Some(id.clone()),
            _ => None,
        };
        let name = self.folders.iter().find(|have| have.id == folder).map(|have| have.name.clone()).unwrap_or_default();
        let done = format!("{} {} to {name}", if picker.moving { "Moved" } else { "Added" }, plural(picker.ids.len()));
        let moving = picker.moving;
        self.edit_tiles(
            &picker.ids,
            &done,
            |tile| {
                if moving {
                    match &from {
                        Some(from) => tile.folders.retain(|have| have != from),
                        None => tile.folders.clear(),
                    }
                }
                if !tile.folders.contains(&folder) {
                    tile.folders.push(folder.clone());
                }
            },
            |library, tile| set_folders(library, &tile.id, &tile.folders),
        );
        cx.notify();
    }

    fn remove_from_folder(&mut self, ids: Vec<String>, folder: String, cx: &mut Context<Self>) {
        self.edit_tiles(
            &ids,
            &format!("Removed {} from the folder", plural(ids.len())),
            |tile| tile.folders.retain(|have| have != &folder),
            |library, tile| set_folders(library, &tile.id, &tile.folders),
        );
        cx.notify();
    }

    pub(super) fn menu_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let entries = self.entries(&menu.kind);
        if entries.is_empty() {
            return None;
        }
        let height: f32 = entries.iter().map(|entry| if matches!(entry, Entry::Separator) { 9. } else { ROW }).sum::<f32>() + 12.;
        let ticks = entries.iter().any(|entry| matches!(entry, Entry::Action { checked: Some(_), .. }));
        let x = menu.at.0.min(self.viewport.0 - MENU_WIDTH - 8.).max(4.);
        let y = menu.at.1.min(self.viewport.1 - height - 8.).max(4.);
        let rows: Vec<AnyElement> = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                Entry::Separator => div().my(px(4.)).h(px(1.)).bg(rgb(BORDER)).into_any_element(),
                Entry::Colors(id) => self.color_row(id, cx),
                Entry::Action { label, hint, danger, checked, keep_open, run } => div()
                    .id(("menu", index))
                    .h(px(ROW))
                    .px(px(10.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_sm()
                    .when(danger, |row| row.text_color(rgb(DANGER)))
                    .hover(|style| style.bg(rgb(HOVER)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .when(ticks, |line| {
                                line.child(
                                    div()
                                        .w(px(18.))
                                        .text_color(rgb(ACCENT))
                                        .child(if checked == Some(true) { "\u{2713}" } else { "" }),
                                )
                            })
                            .child(label),
                    )
                    .child(div().text_xs().text_color(rgb(FAINT)).child(hint))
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
                .right_0()
                .bottom_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close_menu(cx)))
                .child(
                    div()
                        .id("menu")
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(MENU_WIDTH))
                        .p(px(6.))
                        .rounded(px(8.))
                        .bg(rgb(0x1a1a1a))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    fn color_row(&self, id: String, cx: &mut Context<Self>) -> AnyElement {
        let current = self.folders.iter().find(|folder| folder.id == id).and_then(|folder| folder.color.clone());
        let none_id = id.clone();
        div()
            .h(px(ROW))
            .px(px(10.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .id("color-none")
                    .size(px(14.))
                    .rounded_full()
                    .border_1()
                    .border_color(if current.is_none() { rgb(TEXT) } else { rgb(FAINT) })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.set_color(&none_id, None, cx);
                    })),
            )
            .children(FOLDER_COLORS.iter().map(|color| {
                let id = id.clone();
                let on = current.as_deref() == Some(*color);
                div()
                    .id(SharedString::from(format!("color-{color}")))
                    .size(px(14.))
                    .rounded_full()
                    .bg(rgb(hex(color).unwrap_or(0x888888)))
                    .when(on, |dot| dot.border_2().border_color(rgb(TEXT)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.set_color(&id, Some(color), cx);
                    }))
            }))
            .into_any_element()
    }

    pub(super) fn picker_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let title = format!("{} {} to\u{2026}", if picker.moving { "Move" } else { "Add" }, plural(picker.ids.len()));
        let rows: Vec<AnyElement> = folder_tree(&self.folders)
            .into_iter()
            .map(|(folder, depth)| {
                let id = folder.id.clone();
                side_row(
                    SharedString::from(format!("pick-{}", folder.id)),
                    folder.name.clone(),
                    self.folder_counts.get(&folder.id).copied(),
                    depth,
                    false,
                    cx.listener(move |this, _, _, cx| this.pick_folder(id.clone(), cx)),
                )
                .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        Some(
            div()
                .id("picker")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .occlude()
                .bg(rgba(0x000000aa))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(360.))
                        .max_h(px(self.viewport.1 * 0.7))
                        .p(px(16.))
                        .rounded(px(10.))
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(
                            div()
                                .id("picker-list")
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .children(rows)
                                .when(empty, |list| list.child(div().text_sm().text_color(rgb(DIM)).child("No folders yet."))),
                        )
                        .child(
                            div().flex().flex_row().justify_end().child(button(
                                "picker-cancel",
                                "Cancel  (Esc)",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.picker = None;
                                    cx.notify();
                                }),
                            )),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// `#rrggbb` as a number GPUI's `rgb` takes.
pub(super) fn hex(color: &str) -> Option<u32> {
    let digits = color.strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

pub(super) fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// What "descending" means for a sort, in words: a bare arrow doesn't say which end comes first.
pub(super) fn direction_label(key: SortKey, descending: bool) -> &'static str {
    match (key, descending) {
        (SortKey::Created, true) => "Newest first",
        (SortKey::Created, false) => "Oldest first",
        (SortKey::Name, true) => "Z to A",
        (SortKey::Name, false) => "A to Z",
        (SortKey::Size | SortKey::Dimensions, true) => "Largest first",
        (SortKey::Size | SortKey::Dimensions, false) => "Smallest first",
        (SortKey::Rating, true) => "Highest first",
        (SortKey::Rating, false) => "Lowest first",
        (SortKey::Random, _) => "Shuffled",
    }
}

/// A box to tick among several that can all be on. The menu stays open to tick more.
fn checkbox(label: impl Into<String>, on: bool, run: impl Fn(&mut Gallery, &mut Context<Gallery>) + 'static) -> Entry {
    Entry::Action {
        label: label.into(),
        hint: "",
        danger: false,
        checked: Some(on),
        keep_open: true,
        run: Box::new(move |this, _, cx| run(this, cx)),
    }
}

pub(super) fn kind_label(kind: &str) -> &'static str {
    match kind {
        "image" => "Images",
        "gif" => "GIFs",
        "video" => "Videos",
        "bookmark" => "Links",
        _ => "Files",
    }
}
