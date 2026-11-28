use abacus_desktop::{Layout, SortKey, View, folder_tree};
use gpui::{ClickEvent, Context, FontWeight, SharedString, div, prelude::*, px, rgb};

use super::{
    BAR, Confirm, Dragged, Field, Gallery, INSPECTOR, SIDEBAR, STATUS,
    menu::{MenuKind, direction_label, hex, kind_label},
    plural,
    widgets::*,
};

impl Gallery {
    pub(super) fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let query = &self.query;
        let sort = if query.sort == SortKey::Random {
            "Sort: Random".to_string()
        } else {
            format!("Sort: {}, {}", query.sort.label(), direction_label(query.sort, query.descending).to_lowercase())
        };
        let kinds = match query.kinds.as_slice() {
            [] => "Type: All".to_string(),
            [one] => format!("Type: {}", kind_label(one)),
            many => format!("Type: {} kinds", many.len()),
        };
        let rating = match query.min_rating {
            0 => "Rating: Any".to_string(),
            stars => format!("Rating: {}+", "\u{2605}".repeat(stars as usize)),
        };
        let searching = self.field == Field::Search;
        let search_text = if searching { self.draft.clone() } else { query.text.clone() };
        let can_board = matches!(query.view, View::Folder(_)) || self.selection.len() > 1 || self.board.is_some();
        let layouts: Vec<_> = Layout::ALL
            .into_iter()
            .map(|layout| {
                let pick = cx.listener(move |this, _, _, cx| this.set_layout(layout, this.captions, cx));
                (layout.label(), layout == self.layout, pick)
            })
            .collect();

        div()
            .h(px(BAR))
            .px(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                dropdown("app-menu", "Abacus", cx.listener(|this, event: &ClickEvent, _, cx| this.open_dropdown(MenuKind::App, event, cx)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .border_color(rgb(BG))
                    .bg(rgb(BG)),
            )
            .child(div().w(px(SIDEBAR - 130.)).flex_shrink_0())
            .child(
                text_box("search", &search_text, "Search  (/)", searching, cx.listener(|this, _, _, cx| this.start_field(Field::Search, cx)))
                    .w(px(220.))
                    .flex_shrink_0(),
            )
            .child(dropdown("sort", sort, cx.listener(|this, event: &ClickEvent, _, cx| this.open_dropdown(MenuKind::Sort, event, cx))))
            .child(
                dropdown("kinds", kinds, cx.listener(|this, event: &ClickEvent, _, cx| this.open_dropdown(MenuKind::Kind, event, cx)))
                    .when(!query.kinds.is_empty(), |button| button.border_color(rgb(ACCENT))),
            )
            .child(
                dropdown("rating", rating, cx.listener(|this, event: &ClickEvent, _, cx| this.open_dropdown(MenuKind::Rating, event, cx)))
                    .when(query.min_rating > 0, |button| button.border_color(rgb(ACCENT))),
            )
            .child(div().flex_1())
            .child(segmented("layout", layouts))
            .child(checkbox_button("captions", "Names", self.captions, cx.listener(|this, _, _, cx| this.set_layout(this.layout, !this.captions, cx))))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.))
                    .child(div().text_xs().text_color(rgb(DIM)).pr(px(4.)).child("Size"))
                    .child(button("smaller", "\u{2212}", false, cx.listener(|this, _, _, cx| this.set_tile_size(this.tile_size - 24., cx))))
                    .child(button("bigger", "+", false, cx.listener(|this, _, _, cx| this.set_tile_size(this.tile_size + 24., cx)))),
            )
            .when(can_board, |bar| {
                let label = if self.board.is_some() { "Close board" } else { "Open board" };
                bar.child(button("board", label, self.board.is_some(), cx.listener(|this, _, _, cx| this.toggle_board(cx))))
            })
    }

    /// Below the grid: how many items are shown and selected, and what the last action did.
    pub(super) fn status_bar(&self) -> impl IntoElement + use<> {
        let mut parts = vec![plural(self.shown.len())];
        if !self.selection.is_empty() {
            parts.push(format!("{} selected", self.selection.len()));
        }
        div()
            .h(px(STATUS))
            .px(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(BORDER))
            .text_xs()
            .text_color(rgb(DIM))
            .child(div().flex_shrink_0().child(parts.join("  \u{00b7}  ")))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(self.status.clone()))
            .child(div().flex_shrink_0().text_color(rgb(FAINT)).child("Press ? for shortcuts"))
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = &self.query.view;
        let stats = self.stats;
        let library_row = |id: &'static str, label: &'static str, count: usize, target: View, cx: &mut Context<Self>| {
            let on = *view == target;
            side_row(id, label, Some(count), 0, on, cx.listener(move |this, _, _, cx| this.set_view(target.clone(), cx)))
        };
        let rows = vec![
            library_row("view-all", "All", stats.all, View::All, cx),
            library_row("view-uncategorized", "Uncategorized", stats.uncategorized, View::Uncategorized, cx),
            library_row("view-untagged", "Untagged", stats.untagged, View::Untagged, cx),
            library_row("view-trash", "Trash", stats.trash, View::Trash, cx)
                .drag_over::<Dragged>(|style, _, _, _| style.bg(rgb(0x3a1d1d)))
                .on_drop(cx.listener(|this, dragged: &Dragged, _, cx| this.trash_ids(dragged.ids.to_vec(), cx))),
        ];
        let folders: Vec<_> = folder_tree(&self.folders)
            .into_iter()
            .map(|(folder, depth)| {
                let target = View::Folder(folder.id.clone());
                let on = *view == target;
                let count = self.folder_counts.get(&folder.id).copied().unwrap_or(0);
                let renaming = self.field == Field::FolderName(folder.id.clone());
                let drop_id = folder.id.clone();
                let (drag_id, drag_name, nest_id) = (folder.id.clone(), folder.name.clone(), folder.id.clone());
                let menu_id = folder.id.clone();
                let label = if renaming { format!("{}\u{258f}", self.draft) } else { folder.name.clone() };
                dotted_row(
                    SharedString::from(format!("folder-{}", folder.id)),
                    label,
                    Some(count),
                    depth,
                    on,
                    folder.color.as_deref().and_then(hex),
                    cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        if event.click_count() >= 2 {
                            this.start_field(Field::FolderName(folder.id.clone()), cx);
                            return;
                        }
                        if this.query.view != target {
                            this.set_view(target.clone(), cx);
                        }
                    }),
                )
                .when(renaming, |row| row.border_1().border_color(rgb(ACCENT)))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        this.blur(cx);
                        this.open_menu(MenuKind::Folder(menu_id.clone()), event.position, cx)
                    }),
                )
                .drag_over::<Dragged>(|style, _, _, _| style.bg(rgb(ACTIVE)))
                .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                    this.add_to_folder(dragged.ids.to_vec(), drop_id.clone(), cx)
                }))
                .on_drag(DraggedFolder { id: drag_id, name: drag_name }, |folder, _, _, cx| {
                    let name = folder.name.clone();
                    cx.new(|_| FolderPreview { name })
                })
                .drag_over::<DraggedFolder>(|style, _, _, _| style.bg(rgb(ACTIVE)))
                .on_drop(cx.listener(move |this, dragged: &DraggedFolder, _, cx| {
                    this.move_folder(dragged.id.clone(), Some(nest_id.clone()), cx)
                }))
            })
            .collect();
        let tags: Vec<_> = self
            .tags
            .iter()
            .map(|(tag, count)| {
                let target = View::Tag(tag.clone());
                let on = *view == target;
                side_row(
                    SharedString::from(format!("tag-{tag}")),
                    format!("# {tag}"),
                    Some(*count),
                    0,
                    on,
                    cx.listener(move |this, _, _, cx| this.set_view(target.clone(), cx)),
                )
            })
            .collect();

        div()
            .id("sidebar")
            .w(px(SIDEBAR))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .p(px(8.))
            .gap(px(1.))
            .child(heading("LIBRARY"))
            .children(rows)
            .child(
                div()
                    .id("folders-heading")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .drag_over::<DraggedFolder>(|style, _, _, _| style.bg(rgb(ACTIVE)))
                    .on_drop(cx.listener(|this, dragged: &DraggedFolder, _, cx| this.move_folder(dragged.id.clone(), None, cx)))
                    .child(heading("FOLDERS"))
                    .child(
                        div()
                            .id("folder-new")
                            .px(px(8.))
                            .cursor_pointer()
                            .text_color(rgb(DIM))
                            .hover(|style| style.text_color(rgb(TEXT)))
                            .child("+")
                            .on_click(cx.listener(|this, _, _, cx| this.new_folder(None, cx))),
                    ),
            )
            .children(folders)
            .when(!self.tags.is_empty(), |side| side.child(heading("TAGS")))
            .children(tags)
    }

    pub(super) fn inspector(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.inspector_open() {
            return None;
        }
        let body = if let Some(tile) = self.single() {
            self.item_panel(tile.clone(), cx).into_any_element()
        } else if !self.selection.is_empty() {
            self.selection_panel(cx).into_any_element()
        } else if let View::Folder(id) = &self.query.view {
            self.folder_panel(id.clone(), cx).into_any_element()
        } else {
            self.trash_panel(cx).into_any_element()
        };
        Some(
            div()
                .id("inspector")
                .w(px(INSPECTOR))
                .h_full()
                .flex_shrink_0()
                .overflow_y_scroll()
                .border_l_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .p(px(12.))
                .child(body),
        )
    }

    fn item_panel(&self, tile: abacus_desktop::Tile, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editing_name = self.field == Field::Name;
        let editing_notes = self.field == Field::Notes;
        let adding_tag = self.field == Field::Tag;
        let dimensions = match (tile.width, tile.height) {
            (Some(w), Some(h)) => format!("{w} \u{00d7} {h}"),
            _ => "\u{2014}".into(),
        };
        let trashed = tile.trashed.is_some();
        let file = tile.file.clone();
        let link = tile.url.clone().filter(|url| url.starts_with("http://") || url.starts_with("https://"));

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(text_box(
                "name",
                if editing_name { &self.draft } else { &tile.name },
                "Name",
                editing_name,
                cx.listener(|this, _, _, cx| this.start_field(Field::Name, cx)),
            ))
            .child(stars("rate", tile.rating, cx.listener(|this, star: &u8, _, cx| this.rate(*star, cx))).into_any_element())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(label_value("Type", format!("{} {}", tile.kind, tile.ext.to_uppercase())))
                    .child(label_value("Dimensions", dimensions))
                    .child(label_value("Size", human_size(tile.size)))
                    .child(label_value("Added", day(tile.created)))
                    .child(label_value("Source", tile.source.clone())),
            )
            .when_some(link, |panel, url| {
                let shown = url.clone();
                panel.child(
                    div()
                        .id("source-link")
                        .text_xs()
                        .text_color(rgb(ACCENT))
                        .cursor_pointer()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .hover(|style| style.underline())
                        .child(shown)
                        .on_click(move |_, _, _| super::menu::open_url(&url)),
                )
            })
            .child(heading("TAGS"))
            .child(self.tag_chips(&tile.tags, cx))
            .child(text_box(
                "tag-add",
                if adding_tag { &self.draft } else { "" },
                "Add a tag",
                adding_tag,
                cx.listener(|this, _, _, cx| this.start_field(Field::Tag, cx)),
            ))
            .child(heading("NOTES"))
            .child(
                text_box(
                    "notes",
                    if editing_notes { &self.draft } else { &tile.notes },
                    "Add a note",
                    editing_notes,
                    cx.listener(|this, _, _, cx| this.start_field(Field::Notes, cx)),
                )
                .min_h(px(48.)),
            )
            .child(heading("FOLDERS"))
            .children(self.folder_toggles(|folder| tile.folders.contains(folder), cx))
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .when(file.is_some(), |row| {
                        row.child(button("open", "Open  (Enter)", false, cx.listener(|this, _, _, _| {
                            if let Some(path) = this.current_file() {
                                super::open_with_system(&path);
                            }
                        })))
                        .child(button("copy", "Copy path", false, cx.listener(|this, _, _, cx| this.copy_paths(cx))))
                    })
                    .children(self.trash_buttons(trashed, cx)),
            )
    }

    fn selection_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ids = self.selected_ids();
        let tiles: Vec<_> = ids.iter().filter_map(|id| self.tile(id)).collect();
        let mut shared: Vec<String> = Vec::new();
        for tag in tiles.iter().flat_map(|tile| tile.tags.iter()) {
            if !shared.iter().any(|have| have.eq_ignore_ascii_case(tag)) {
                shared.push(tag.clone());
            }
        }
        let all_trashed = tiles.iter().all(|tile| tile.trashed.is_some());
        let adding_tag = self.field == Field::Tag;
        let members: Vec<Vec<String>> = tiles.iter().map(|tile| tile.folders.clone()).collect();

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} selected", ids.len())))
            .child(stars("rate-many", 0, cx.listener(|this, star: &u8, _, cx| this.rate(*star, cx))).into_any_element())
            .child(heading("TAGS ON THESE"))
            .child(self.tag_chips(&shared, cx))
            .child(text_box(
                "tag-add-many",
                if adding_tag { &self.draft } else { "" },
                "Add a tag to all",
                adding_tag,
                cx.listener(|this, _, _, cx| this.start_field(Field::Tag, cx)),
            ))
            .child(heading("FOLDERS"))
            .children(self.folder_toggles(move |folder| members.iter().all(|folders| folders.contains(folder)), cx))
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(button("copy-many", "Copy paths", false, cx.listener(|this, _, _, cx| this.copy_paths(cx))))
                    .children(self.trash_buttons(all_trashed, cx)),
            )
    }

    fn folder_panel(&self, id: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let name = self.folders.iter().find(|folder| folder.id == id).map(|folder| folder.name.clone()).unwrap_or_default();
        let renaming = self.field == Field::FolderName(id.clone());
        let count = self.folder_counts.get(&id).copied().unwrap_or(0);
        let rename_id = id.clone();
        let child_id = id.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(text_box(
                "folder-name",
                if renaming { &self.draft } else { &name },
                "Folder name",
                renaming,
                cx.listener(move |this, _, _, cx| this.start_field(Field::FolderName(rename_id.clone()), cx)),
            ))
            .child(div().text_sm().text_color(rgb(DIM)).child(plural(count)))
            .child(div().text_xs().text_color(rgb(FAINT)).child("Files dropped on the window go into this folder."))
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(button("folder-board", "Open board  (B)", self.board.is_some(), cx.listener(|this, _, _, cx| this.toggle_board(cx))))
                    .child(button("folder-child", "New subfolder", false, cx.listener(move |this, _, _, cx| this.new_folder(Some(child_id.clone()), cx))))
                    .child(danger_button("folder-delete", "Delete folder", cx.listener(move |this, _, _, cx| {
                        this.confirm = Some(Confirm::DeleteFolder(id.clone()));
                        cx.notify();
                    }))),
            )
    }

    fn trash_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.stats.trash;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Trash"))
            .child(div().text_sm().text_color(rgb(DIM)).child(plural(count)))
            .child(div().text_xs().text_color(rgb(FAINT)).child("Select items to restore them or delete them for good."))
            .when(count > 0, |panel| {
                panel.child(danger_button("empty-trash", "Empty trash", cx.listener(|this, _, _, cx| {
                    this.confirm = Some(Confirm::EmptyTrash);
                    cx.notify();
                })))
            })
    }

    fn tag_chips(&self, tags: &[String], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div().flex().flex_row().flex_wrap().gap(px(4.)).children(tags.iter().map(|tag| {
            let remove = tag.clone();
            div()
                .id(SharedString::from(format!("chip-{tag}")))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(rgb(ACTIVE))
                .text_xs()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(0x3a1d1d)))
                .child(format!("{tag}  \u{00d7}"))
                .on_click(cx.listener(move |this, _, _, cx| this.remove_tag(remove.clone(), cx)))
        }))
    }

    fn folder_toggles(&self, is_in: impl Fn(&String) -> bool, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        folder_tree(&self.folders)
            .into_iter()
            .map(|(folder, depth)| {
                let on = is_in(&folder.id);
                let id = folder.id.clone();
                side_row(
                    SharedString::from(format!("toggle-{}", folder.id)),
                    format!("{} {}", if on { "\u{2611}" } else { "\u{2610}" }, folder.name),
                    None,
                    depth,
                    false,
                    cx.listener(move |this, _, _, cx| this.toggle_folder(id.clone(), cx)),
                )
                .into_any_element()
            })
            .collect()
    }

    fn trash_buttons(&self, trashed: bool, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        if trashed {
            vec![
                button("restore", "Restore", false, cx.listener(|this, _, _, cx| this.restore_selection(cx))).into_any_element(),
                danger_button("delete-forever", "Delete forever", cx.listener(|this, _, _, cx| {
                    let ids = this.selected_ids();
                    this.confirm = Some(Confirm::DeleteForever(ids));
                    cx.notify();
                }))
                .into_any_element(),
            ]
        } else {
            vec![danger_button("trash", "Move to trash  (Del)", cx.listener(|this, _, _, cx| this.trash_selection(cx))).into_any_element()]
        }
    }

    pub(super) fn confirm_layer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let confirm = self.confirm.as_ref()?;
        let (title, message, action) = match confirm {
            Confirm::DeleteForever(ids) => (
                format!("Delete {} for good?", plural(ids.len())),
                "Their files are removed from disk. This cannot be undone.".to_string(),
                "Delete forever",
            ),
            Confirm::EmptyTrash => (
                format!("Empty the trash ({})?", plural(self.stats.trash)),
                "Their files are removed from disk. This cannot be undone.".to_string(),
                "Empty trash",
            ),
            Confirm::DeleteFolder(id) => {
                let name = self.folders.iter().find(|folder| &folder.id == id).map(|folder| folder.name.clone()).unwrap_or_default();
                (
                    format!("Delete \u{201c}{name}\u{201d}?"),
                    "The folder and its subfolders are removed. Items inside stay in your library.".to_string(),
                    "Delete folder",
                )
            }
        };
        Some(
            div()
                .id("confirm")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .occlude()
                .bg(gpui::rgba(0x000000aa))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(400.))
                        .p(px(20.))
                        .rounded(px(10.))
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_sm().text_color(rgb(DIM)).child(message))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.))
                                .child(button("confirm-cancel", "Cancel  (Esc)", false, cx.listener(|this, _, _, cx| {
                                    this.confirm = None;
                                    cx.notify();
                                })))
                                .child(danger_button("confirm-ok", format!("{action}  (Enter)"), cx.listener(|this, _, _, cx| this.run_confirmed(cx)))),
                        ),
                ),
        )
    }
}

const SHORTCUTS: [(&str, &str); 18] = [
    ("Space", "Preview the selected item, or close the preview"),
    ("Double-click", "Preview"),
    ("Enter", "Open with the default app"),
    ("Arrow keys", "Move between items"),
    ("Click, Ctrl+click, Shift+click", "Select one, add one, select a range"),
    ("Drag on empty space", "Select everything the box touches"),
    ("Ctrl+A", "Select all"),
    ("Esc", "Close, or clear the selection"),
    ("1 to 5, 0", "Rate, or clear the rating"),
    ("Delete", "Move to the trash (in the trash: delete forever)"),
    ("Ctrl+C", "Copy the file paths"),
    ("/ or Ctrl+F", "Search; #tag finds tags"),
    ("[ and ]", "Smaller and bigger tiles"),
    ("B", "Board of the selection, or of the folder"),
    ("Right-click", "Everything that can be done to what is under the mouse"),
    ("Drag tiles to a folder", "Add them to it; to Trash, trash them"),
    ("Drag a folder", "Onto a folder to nest it, onto FOLDERS for the top level"),
    ("Drop files on the window", "Import them, into the open folder"),
];

impl Gallery {
    pub(super) fn help_layer(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .id("help")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .bg(gpui::rgba(0x000000aa))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.help = false;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(560.))
                    .p(px(20.))
                    .rounded(px(10.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).pb(px(6.)).child("Keyboard and mouse"))
                    .children(SHORTCUTS.iter().map(|(keys, what)| {
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.))
                            .text_sm()
                            .child(div().w(px(200.)).flex_shrink_0().text_color(rgb(ACCENT)).child(*keys))
                            .child(div().text_color(rgb(TEXT)).child(*what))
                    }))
                    .child(div().pt(px(8.)).text_xs().text_color(rgb(FAINT)).child("Click anywhere or press Esc to close")),
            )
            .into_any_element()
    }
}

/// A folder dragged in the sidebar, to nest it in another or bring it to the top level.
pub(super) struct DraggedFolder {
    id: String,
    name: String,
}

struct FolderPreview {
    name: String,
}

impl Render for FolderPreview {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(10.)).py(px(6.)).rounded(px(6.)).bg(rgb(ACCENT)).text_color(rgb(TEXT)).text_sm().child(self.name.clone())
    }
}
