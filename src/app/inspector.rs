use std::collections::HashSet;

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, Div, Entity, FocusHandle, Focusable, FontWeight, ObjectFit,
    Subscription, WeakEntity, Window, div, img, prelude::*, px, relative, rgb,
};
use second_media_brain::{catalog::Tile, color, query::View, store::FOLDER_COLORS};

use super::{
    Gallery, INSPECTOR,
    input::{InputEvent, TextInput},
    menu::Confirm,
    read,
    system::is_web,
    theme::*,
    thumbs::Thumbs,
};

/// The preview's size: the panel's width inside its border and padding, and a fixed height.
const PREVIEW: (f32, f32) = (INSPECTOR - 29., 180.);

pub struct Inspector {
    gallery: WeakEntity<Gallery>,
    name: Entity<TextInput>,
    notes: Entity<TextInput>,
    tag: Entity<TextInput>,
    folder_name: Entity<TextInput>,
    /// The item whose name and notes the fields hold.
    editing: Option<String>,
    editing_folder: Option<String>,
    /// Whether the previewed item had a sharp thumbnail at the last look, to redraw only when it gets one.
    previewed: bool,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fields {
    Name,
    Notes,
    Tag,
    FolderName,
}

impl Inspector {
    pub fn new(gallery: &Entity<Gallery>, thumbs: Entity<Thumbs>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| TextInput::new("Name", window, cx));
        let notes = cx.new(|cx| TextInput::new("Add a note", window, cx));
        let tag = cx.new(|cx| TextInput::new("Add a tag", window, cx));
        let folder_name = cx.new(|cx| TextInput::new("Folder name", window, cx));
        let mut subscriptions = vec![
            cx.observe_in(gallery, window, |this, _, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
            cx.observe(&thumbs, |this, thumbs, cx| {
                let sharp = this.editing.as_ref().is_some_and(|id| thumbs.read(cx).sharp(id).is_some());
                if sharp != this.previewed {
                    this.previewed = sharp;
                    cx.notify();
                }
            }),
        ];
        for (input, field) in
            [(&name, Fields::Name), (&notes, Fields::Notes), (&tag, Fields::Tag), (&folder_name, Fields::FolderName)]
        {
            subscriptions.push(cx.subscribe_in(input, window, move |this, _, event: &InputEvent, window, cx| {
                this.on_input(field, *event, window, cx)
            }));
        }
        cx.defer_in(window, |this, window, cx| this.sync(window, cx));
        Inspector {
            gallery: gallery.downgrade(),
            name,
            notes,
            tag,
            folder_name,
            editing: None,
            editing_folder: None,
            previewed: false,
            _subscriptions: subscriptions,
        }
    }

    fn input(&self, field: Fields) -> &Entity<TextInput> {
        match field {
            Fields::Name => &self.name,
            Fields::Notes => &self.notes,
            Fields::Tag => &self.tag,
            Fields::FolderName => &self.folder_name,
        }
    }

    /// Shows the selected item's name and notes, saving what was typed for the one shown before.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gallery) = read(&self.gallery, cx) else { return };
        let item = gallery.single().map(|tile| (tile.id.clone(), tile.name.clone(), tile.notes.clone()));
        let folder = match &gallery.query.view {
            View::Folder(id) if gallery.selection.is_empty() => {
                gallery.folder(id).map(|folder| (folder.id.clone(), folder.name.clone()))
            }
            _ => None,
        };
        let item_id = item.as_ref().map(|(id, _, _)| id.clone());
        if item_id != self.editing {
            self.commit(Fields::Name, cx);
            self.commit(Fields::Notes, cx);
            self.editing = item_id;
            self.tag.update(cx, |tag, cx| tag.set_text("", cx));
            self.previewed = false;
            if let Some(id) = self.editing.clone() {
                self.with_gallery(cx, |gallery, cx| gallery.request_palette(&id, cx));
            }
        }
        if let Some((_, name, notes)) = item {
            for (field, text) in [(Fields::Name, name), (Fields::Notes, notes)] {
                self.input(field).update(cx, |input, cx| {
                    if !input.is_focused(window) {
                        input.set_text(text, cx);
                    }
                });
            }
        }
        let folder_id = folder.as_ref().map(|(id, _)| id.clone());
        if folder_id != self.editing_folder {
            self.commit(Fields::FolderName, cx);
            self.editing_folder = folder_id;
        }
        if let Some((_, name)) = folder {
            self.folder_name.update(cx, |input, cx| {
                if !input.is_focused(window) {
                    input.set_text(name, cx);
                }
            });
        }
    }

    fn commit(&mut self, field: Fields, cx: &mut Context<Self>) {
        let Some(gallery) = self.gallery.upgrade() else { return };
        let text = self.input(field).read(cx).text().to_string();
        match (field, self.editing.clone(), self.editing_folder.clone()) {
            (Fields::Name, Some(id), _) if !text.trim().is_empty() => {
                gallery.update(cx, |gallery, cx| gallery.set_name(&id, &text, cx))
            }
            (Fields::Notes, Some(id), _) => gallery.update(cx, |gallery, cx| gallery.set_notes(&id, &text, cx)),
            (Fields::FolderName, _, Some(id)) => {
                gallery.update(cx, |gallery, cx| gallery.rename_folder(&id, &text, cx))
            }
            _ => {}
        }
    }

    fn on_input(&mut self, field: Fields, event: InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gallery) = self.gallery.upgrade() else { return };
        match (field, event) {
            (_, InputEvent::Edited) => return,
            (Fields::Tag, InputEvent::Submitted) => {
                let tag = self.tag.read(cx).text().to_string();
                self.tag.update(cx, |input, cx| input.set_text("", cx));
                gallery.update(cx, |gallery, cx| {
                    let ids = gallery.selected_ids();
                    gallery.add_tag(ids, &tag, cx);
                });
                return;
            }
            (Fields::Tag, InputEvent::Blurred | InputEvent::Cancelled) => {
                self.tag.update(cx, |input, cx| input.set_text("", cx))
            }
            (_, InputEvent::Submitted | InputEvent::Blurred) => self.commit(field, cx),
            (_, InputEvent::Cancelled) => {
                self.editing.take();
                self.editing_folder.take();
                self.sync(window, cx);
            }
        }
        if event != InputEvent::Blurred {
            let focus: FocusHandle = gallery.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    fn with_gallery(&self, cx: &mut Context<Self>, run: impl FnOnce(&mut Gallery, &mut Context<Gallery>)) {
        if let Some(gallery) = self.gallery.upgrade() {
            gallery.update(cx, run);
        }
    }

    fn item_panel(&self, gallery: &Gallery, tile: &Tile, cx: &Context<Self>) -> Div {
        let picture = gallery.thumbs.read(cx).picture(&tile.id).cloned();
        let preview_id = tile.id.clone();
        let mut details = vec![label_value("Type", format!("{} \u{00b7} {}", tile.kind, tile.ext.to_uppercase()))];
        if let (Some(w), Some(h)) = (tile.width, tile.height) {
            details.push(label_value("Dimensions", format!("{w} \u{00d7} {h}")));
        }
        if let Some(seconds) = tile.duration {
            details.push(label_value("Duration", clock(seconds)));
        }
        if tile.size > 0 {
            details.push(label_value("Size", human_size(tile.size)));
        }
        details.push(label_value("Added", day(tile.created)));
        if let Some(posted) = tile.posted {
            details.push(label_value("Posted", day(posted)));
        }
        details.push(label_value(
            "Source",
            if tile.author.is_empty() {
                tile.source.clone()
            } else {
                format!("{} \u{00b7} {}", tile.source, tile.author)
            },
        ));
        let link = tile.url.clone().filter(|url| is_web(url));
        let text = (!tile.text.is_empty()).then(|| tile.text.chars().take(600).collect::<String>());
        let trashed = tile.trashed.is_some();
        let has_file = tile.file.is_some();

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .id("preview")
                    .h(px(PREVIEW.1))
                    .w_full()
                    .corner(8.)
                    .bg(paint(RAISED))
                    .cursor_pointer()
                    .children(picture.map(|image| {
                        img(image)
                            .size_full()
                            .aspect_ratio(PREVIEW.0 / PREVIEW.1)
                            .object_fit(ObjectFit::Contain)
                            .corner(8.)
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let id = preview_id.clone();
                        this.with_gallery(cx, |gallery, cx| gallery.open_viewer(&id, window, cx));
                    })),
            )
            .children(self.palette_row(gallery, &tile.id, cx))
            .child(self.name.clone())
            .child(stars("rate", tile.rating, self.rate()))
            .child(div().flex().flex_col().gap(px(4.)).children(details))
            .children(text.map(|text| div().text_xs().text_color(paint(DIM)).child(text)))
            .children(link.map(|url| {
                let shown = url.clone();
                div()
                    .id("source-link")
                    .text_xs()
                    .text_color(paint(ACCENT_TEXT))
                    .cursor_pointer()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .hover(|style| style.underline())
                    .child(shown)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let url = url.clone();
                        this.with_gallery(cx, |gallery, cx| gallery.open_link(&url, cx));
                    }))
            }))
            .child(heading("TAGS").px_0())
            .child(self.tag_chips(&tile.tags, cx))
            .child(self.tag.clone())
            .child(heading("NOTES").px_0())
            .child(self.notes.clone())
            .child(heading("FOLDERS").px_0())
            .child(self.folder_toggles(gallery, |folder| tile.folders.iter().any(|have| have == folder), cx))
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .when(has_file, |row| {
                        row.child(button(
                            "open",
                            "Open",
                            false,
                            cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.open_current(cx))),
                        ))
                        .child(button(
                            "reveal",
                            "Show in Explorer",
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.with_gallery(cx, |gallery, cx| gallery.reveal_current(cx))
                            }),
                        ))
                        .child(button(
                            "copy",
                            "Copy path",
                            false,
                            cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.copy_paths(cx))),
                        ))
                    })
                    .children(self.trash_buttons(trashed, cx)),
            )
    }

    /// The picture's main colours, each as wide as it is common. Clicking one shows the pictures that hold it, as in
    /// the web app; Alt+click copies its code.
    fn palette_row(&self, gallery: &Gallery, id: &str, cx: &Context<Self>) -> Option<Div> {
        let swatches = gallery.colors.palette(id).filter(|swatches| !swatches.is_empty())?;
        let weights: Vec<f32> = swatches.iter().map(|swatch| (swatch.share * 10.).max(0.6)).collect();
        let total: f32 = weights.iter().sum();
        let cells = swatches.iter().zip(weights).enumerate().map(|(index, (swatch, weight))| {
            let picked = swatch.rgb;
            let [red, green, blue] = picked;
            div()
                .id(("palette", index))
                .h_full()
                .w(relative(weight / total))
                .bg(rgb(u32::from_be_bytes([0, red, green, blue])))
                .cursor_pointer()
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let code = color::to_hex(picked);
                    if event.modifiers().alt {
                        cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                        this.with_gallery(cx, |gallery, cx| {
                            gallery.status = format!("Copied {code}").into();
                            cx.notify();
                        });
                    } else {
                        this.with_gallery(cx, |gallery, cx| gallery.set_color(Some(picked), cx));
                    }
                }))
        });
        Some(div().h(px(22.)).flex().flex_row().corner(6.).overflow_hidden().children(cells))
    }

    fn selection_panel(&self, gallery: &Gallery, cx: &Context<Self>) -> Div {
        let tiles: Vec<&Tile> = gallery.selection.iter().filter_map(|id| gallery.tile(id)).collect();
        let mut shared: Vec<String> = Vec::new();
        for tag in tiles.iter().flat_map(|tile| &tile.tags) {
            if !shared.iter().any(|have| have.eq_ignore_ascii_case(tag)) {
                shared.push(tag.clone());
            }
        }
        let all_trashed = tiles.iter().all(|tile| tile.trashed.is_some());
        let members: Vec<HashSet<&str>> =
            tiles.iter().map(|tile| tile.folders.iter().map(String::as_str).collect()).collect();

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} selected", tiles.len())))
            .child(stars("rate-many", 0, self.rate()))
            .child(heading("TAGS ON THESE").px_0())
            .child(self.tag_chips(&shared, cx))
            .child(self.tag.clone())
            .child(heading("FOLDERS").px_0())
            .child(self.folder_toggles(gallery, |folder| members.iter().all(|folders| folders.contains(folder)), cx))
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(button(
                        "board-many",
                        "Board",
                        false,
                        cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.toggle_board(cx))),
                    ))
                    .child(button(
                        "copy-many",
                        "Copy paths",
                        false,
                        cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.copy_paths(cx))),
                    ))
                    .children(self.trash_buttons(all_trashed, cx)),
            )
    }

    fn folder_panel(&self, gallery: &Gallery, id: &str, cx: &Context<Self>) -> Div {
        let count = gallery.folder_counts.get(id).copied().unwrap_or(0);
        let children = gallery.tree.find(id).map(|at| gallery.tree.children(at).len()).unwrap_or(0);
        let current = gallery.folder(id).and_then(|folder| folder.color.clone());
        let (child, delete) = (id.to_string(), id.to_string());
        let colors = std::iter::once(None).chain(FOLDER_COLORS.iter().map(|color| Some(*color))).enumerate().map(
            |(index, color)| {
                let folder = id.to_string();
                let on = current.as_deref() == color;
                div()
                    .id(("folder-color", index))
                    .size(px(16.))
                    .circular()
                    .cursor_pointer()
                    .border_2()
                    .border_color(paint(if on { TEXT } else { PANEL }))
                    .bg(swatch(color, RAISED))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let folder = folder.clone();
                        this.with_gallery(cx, |gallery, cx| gallery.set_folder_color(&folder, color, cx));
                    }))
            },
        );
        let mut summary = plural(count);
        if children > 0 {
            summary.push_str(&format!("  \u{00b7}  {children} subfolder{}", if children == 1 { "" } else { "s" }));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(self.folder_name.clone())
            .child(div().text_sm().text_color(paint(DIM)).child(summary))
            .child(div().flex().flex_row().gap(px(6.)).children(colors))
            .child(div().text_xs().text_color(paint(FAINT)).child("Files dropped on the window go into this folder."))
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(button(
                        "folder-board",
                        "Board",
                        gallery.board_open(),
                        cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.toggle_board(cx))),
                    ))
                    .child(button(
                        "folder-float",
                        "Float board",
                        false,
                        cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.float_board(cx))),
                    ))
                    .child(button(
                        "folder-child",
                        "New subfolder",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            let parent = child.clone();
                            this.with_gallery(cx, |gallery, cx| gallery.new_folder(Some(parent), cx));
                        }),
                    ))
                    .child(danger_button(
                        "folder-delete",
                        "Delete folder",
                        cx.listener(move |this, _, _, cx| {
                            let folder = delete.clone();
                            this.with_gallery(cx, |gallery, cx| gallery.ask(Confirm::DeleteFolder(folder), cx));
                        }),
                    )),
            )
    }

    fn trash_panel(&self, gallery: &Gallery, cx: &Context<Self>) -> Div {
        let count = gallery.stats.trash;
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Trash"))
            .child(div().text_sm().text_color(paint(DIM)).child(plural(count)))
            .child(
                div()
                    .text_xs()
                    .text_color(paint(FAINT))
                    .child("Select items to restore them, or to delete them for good."),
            )
            .when(count > 0, |panel| {
                panel.child(danger_button(
                    "empty-trash",
                    "Empty trash",
                    cx.listener(|this, _, _, cx| {
                        this.with_gallery(cx, |gallery, cx| gallery.ask(Confirm::EmptyTrash, cx));
                    }),
                ))
            })
    }

    fn rate(&self) -> impl Fn(&u8, &mut Window, &mut gpui::App) + 'static {
        let gallery = self.gallery.clone();
        move |star, _, cx| {
            if let Some(gallery) = gallery.upgrade() {
                gallery.update(cx, |gallery, cx| gallery.rate(*star, cx));
            }
        }
    }

    fn tag_chips(&self, tags: &[String], cx: &Context<Self>) -> Div {
        div().flex().flex_row().flex_wrap().gap(px(4.)).children(tags.iter().enumerate().map(|(index, tag)| {
            let remove = tag.clone();
            div()
                .id(("chip", index))
                .px(px(7.))
                .py(px(2.))
                .corner(10.)
                .bg(paint(ACTIVE))
                .text_xs()
                .cursor_pointer()
                .hover(|style| style.bg(paint(DANGER_SOFT)))
                .child(format!("{tag}  \u{00d7}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let tag = remove.clone();
                    this.with_gallery(cx, |gallery, cx| gallery.remove_tag(&tag, cx));
                }))
        }))
    }

    fn folder_toggles(&self, gallery: &Gallery, is_in: impl Fn(&str) -> bool, cx: &Context<Self>) -> Div {
        let rows: Vec<AnyElement> = gallery
            .tree
            .rows(|_| true)
            .into_iter()
            .map(|(at, depth)| {
                let folder = &gallery.folders[at];
                let on = is_in(&folder.id);
                let id = folder.id.clone();
                div()
                    .id(("toggle", at))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .py(px(3.))
                    .pl(px(depth as f32 * 14.))
                    .corner(4.)
                    .cursor_pointer()
                    .text_sm()
                    .hover(|style| style.bg(paint(HOVER)))
                    .child(
                        div()
                            .size(px(14.))
                            .flex_shrink_0()
                            .corner(3.)
                            .border_1()
                            .border_color(paint(if on { ACCENT } else { FAINT }))
                            .bg(paint(if on { ACCENT } else { RAISED }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(paint(INK))
                            .child(if on { "\u{2713}" } else { "" }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(folder.name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let folder = id.clone();
                        this.with_gallery(cx, |gallery, cx| gallery.toggle_folder(&folder, cx));
                    }))
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .children(rows)
            .when(empty, |list| list.child(div().text_xs().text_color(paint(FAINT)).child("No folders yet.")))
    }

    fn trash_buttons(&self, trashed: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        if trashed {
            vec![
                button(
                    "restore",
                    "Restore",
                    false,
                    cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.restore_selection(cx))),
                )
                .into_any_element(),
                danger_button(
                    "delete-forever",
                    "Delete forever",
                    cx.listener(|this, _, _, cx| {
                        this.with_gallery(cx, |gallery, cx| {
                            gallery.ask(Confirm::DeleteForever(gallery.selected_ids()), cx)
                        });
                    }),
                )
                .into_any_element(),
            ]
        } else {
            vec![
                danger_button(
                    "trash",
                    "Move to trash",
                    cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.trash_selection(cx))),
                )
                .into_any_element(),
            ]
        }
    }
}

impl Render for Inspector {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(gallery) = read(&self.gallery, cx) else { return div().id("inspector") };
        let body = if let Some(tile) = gallery.single() {
            self.item_panel(gallery, tile, cx)
        } else if !gallery.selection.is_empty() {
            self.selection_panel(gallery, cx)
        } else if let View::Folder(id) = &gallery.query.view {
            self.folder_panel(gallery, id, cx)
        } else {
            self.trash_panel(gallery, cx)
        };
        div()
            .id("inspector")
            .size_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(paint(BORDER))
            .bg(paint(PANEL))
            .p(px(14.))
            .child(body)
    }
}
