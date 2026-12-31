use std::collections::HashSet;

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight,
    MouseButton, MouseDownEvent, ObjectFit, Subscription, WeakEntity, Window, div, img, prelude::*, px, relative, rgb,
};
use second_media_brain::{
    catalog::Tile,
    color,
    query::{self, View},
    store,
};

use super::{
    Gallery, INSPECTOR,
    editor::{Drafts, Target},
    input::{InputEvent, TextInput},
    menu::Confirm,
    read,
    system::is_web,
    theme::*,
    thumbs::Thumbs,
};

/// The preview's size: the panel's width inside its border and padding, and a fixed height.
const PREVIEW: (f32, f32) = (INSPECTOR - 38., 184.);

pub struct Inspector {
    gallery: WeakEntity<Gallery>,
    name: Entity<TextInput>,
    notes: Entity<TextInput>,
    tag: Entity<TextInput>,
    folder_name: Entity<TextInput>,
    /// The item whose name and notes the fields hold.
    editing: Option<String>,
    editing_folder: Option<String>,
    pub(super) drafts: Drafts,
    previewed: Option<gpui::ImageId>,
    details_open: bool,
    /// The tag whose × is held down, and the selection it was pressed for.
    removing: Option<(String, HashSet<String>)>,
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
        let tag = cx.new(|cx| TextInput::new("Add a tag, e.g. art/lighting", window, cx));
        let folder_name = cx.new(|cx| TextInput::new("Folder name", window, cx));
        let mut subscriptions = vec![
            cx.observe_in(gallery, window, |this, _, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
            cx.observe(&thumbs, |this, thumbs, cx| {
                let sharp = this.editing.as_ref().and_then(|id| thumbs.read(cx).sharp(id)).map(|image| image.id);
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
            drafts: Drafts::default(),
            previewed: None,
            details_open: false,
            removing: None,
            _subscriptions: subscriptions,
        }
    }

    #[cfg(test)]
    pub(super) fn notes_input(&self) -> Entity<TextInput> {
        self.notes.clone()
    }

    #[cfg(test)]
    pub(super) fn name_input(&self) -> Entity<TextInput> {
        self.name.clone()
    }

    #[cfg(test)]
    pub(super) fn folder_name_input(&self) -> Entity<TextInput> {
        self.folder_name.clone()
    }

    pub(super) fn editing_metadata(&self, window: &Window, cx: &gpui::App) -> bool {
        [&self.name, &self.notes, &self.folder_name].iter().any(|field| field.read(cx).is_focused(window))
    }

    fn input(&self, field: Fields) -> &Entity<TextInput> {
        match field {
            Fields::Name => &self.name,
            Fields::Notes => &self.notes,
            Fields::Tag => &self.tag,
            Fields::FolderName => &self.folder_name,
        }
    }

    /// What the field edits now. Tags are added, not edited, so they have no draft to keep.
    fn target(&self, field: Fields) -> Option<Target> {
        match field {
            Fields::Name => self.editing.clone().map(Target::Name),
            Fields::Notes => self.editing.clone().map(Target::Notes),
            Fields::FolderName => self.editing_folder.clone().map(Target::FolderName),
            Fields::Tag => None,
        }
    }

    /// Shows the selected item's name and notes, saving what was typed for the one shown before.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gallery) = read(&self.gallery, cx) else { return };
        let item = gallery.single().map(|tile| tile.id.clone());
        let folder = match &gallery.query.view {
            View::Folder(id) if gallery.selection.is_empty() => gallery.folder(id).map(|folder| folder.id.clone()),
            _ => None,
        };
        let item_changed = item != self.editing;
        if item_changed {
            self.save(Fields::Name, cx);
            self.save(Fields::Notes, cx);
            self.editing = item;
            self.tag.update(cx, |tag, cx| tag.set_text("", cx));
            self.previewed = None;
            if let Some(id) = self.editing.clone() {
                self.with_gallery(cx, |gallery, cx| gallery.request_palette(&id, cx));
            }
        }
        let folder_changed = folder != self.editing_folder;
        if folder_changed {
            self.save(Fields::FolderName, cx);
            self.editing_folder = folder;
        }
        for (field, changed) in
            [(Fields::Name, item_changed), (Fields::Notes, item_changed), (Fields::FolderName, folder_changed)]
        {
            let focused = self.input(field).read(cx).is_focused(window);
            if changed || !focused {
                self.show(field, cx);
            }
            if focused && self.target(field).is_none() {
                // The field is gone from the window: without the keyboard back, no shortcut would work.
                self.focus_gallery(window, cx);
            }
        }
    }

    /// Fills the field with its draft, or else with what is saved.
    fn show(&self, field: Fields, cx: &mut Context<Self>) {
        let Some(target) = self.target(field) else { return };
        let saved = read(&self.gallery, cx).and_then(|gallery| gallery.saved_text(&target));
        let Some(text) = self.drafts.text(&target).or(saved).map(str::to_string) else { return };
        self.input(field).update(cx, |input, cx| input.set_text(text, cx));
    }

    /// Saves the field's draft, if it has one. False when it couldn't, which keeps the draft.
    fn save(&mut self, field: Fields, cx: &mut Context<Self>) -> bool {
        let (Some(target), Some(gallery)) = (self.target(field), self.gallery.upgrade()) else { return true };
        cx.notify();
        gallery.update(cx, |gallery, cx| self.drafts.save(&target, gallery, cx))
    }

    fn focus_gallery(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(gallery) = self.gallery.upgrade() {
            let focus: FocusHandle = gallery.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    fn on_input(&mut self, field: Fields, event: InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gallery) = self.gallery.upgrade() else { return };
        match (field, event) {
            (_, InputEvent::Edited) => {
                if let Some(target) = self.target(field)
                    && let Some(base) = gallery.read(cx).saved_text(&target)
                {
                    let text = self.input(field).read(cx).text().to_string();
                    self.drafts.edit(target, base, text);
                }
                return;
            }
            (Fields::Tag, InputEvent::Submitted) => {
                let input = self.tag.read(cx).text();
                let tag = store::new_tag(input);
                if tag.is_empty() && input.contains('/') {
                    gallery.update(cx, |gallery, cx| {
                        gallery.status =
                            format!("Enter a tag path of 1–{} characters", store::MAX_TAG_PATH_CHARS).into();
                        cx.notify();
                    });
                    return;
                }
                self.tag.update(cx, |input, cx| input.set_text("", cx));
                gallery.update(cx, |gallery, cx| {
                    let ids = gallery.selected_ids();
                    gallery.add_tag(ids, &tag, cx);
                });
            }
            (Fields::Tag, InputEvent::Blurred | InputEvent::Cancelled) => {
                self.tag.update(cx, |input, cx| input.set_text("", cx))
            }
            (_, InputEvent::Submitted | InputEvent::Blurred) => {
                if !self.save(field, cx) {
                    // The keyboard stays where it is, so that Enter tries again.
                    return;
                }
                self.show(field, cx);
            }
            (_, InputEvent::Cancelled) => {
                if let Some(target) = self.target(field) {
                    self.drafts.discard(&target);
                }
                self.show(field, cx);
                cx.notify();
            }
        }
        if event != InputEvent::Blurred {
            self.focus_gallery(window, cx);
        }
    }

    fn unsaved_notice(&self, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .mb(px(10.))
            .child(div().flex_1().text_sm().text_color(paint(DANGER)).child("Some text isn't saved yet"))
            .child(button(
                "retry-edits",
                "Retry",
                false,
                cx.listener(|this, _, _, cx| {
                    // The gallery takes the drafts from this inspector: after this update, then.
                    let gallery = this.gallery.clone();
                    cx.defer(move |cx| {
                        let _ = gallery.update(cx, |gallery, cx| gallery.flush_edits(cx));
                    });
                }),
            ))
    }

    fn with_gallery(&self, cx: &mut Context<Self>, run: impl FnOnce(&mut Gallery, &mut Context<Gallery>)) {
        if let Some(gallery) = self.gallery.upgrade() {
            gallery.update(cx, run);
        }
    }

    fn item_panel(&self, gallery: &Gallery, tile: &Tile, cx: &Context<Self>) -> Div {
        let picture = gallery.thumbs.read(cx).picture(&tile.id).cloned();
        let preview_id = tile.id.clone();
        let mut summary = vec![if tile.ext.is_empty() { tile.kind.clone() } else { tile.ext.to_uppercase() }];
        if let (Some(w), Some(h)) = (tile.width, tile.height) {
            summary.push(format!("{w} × {h}"));
        }
        if tile.size > 0 {
            summary.push(human_size(tile.size));
        }
        let mut details = vec![label_value("Added", day(tile.created))];
        if let Some(seconds) = tile.duration {
            details.push(label_value("Duration", clock(seconds)));
        }
        if let Some(posted) = tile.posted {
            details.push(label_value("Posted", day(posted)));
        }
        if !tile.author.is_empty() {
            details.push(label_value("Author", tile.author.clone()));
        }
        let link = tile.url.clone().filter(|url| is_web(url));
        let text = (!tile.text.is_empty()).then(|| tile.text.chars().take(600).collect::<String>());
        let trashed = tile.trashed.is_some();
        let has_file = tile.file.is_some();
        let tags = query::tag_labels(&tile.tags);

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .id("preview")
                    .h(px(PREVIEW.1))
                    .w_full()
                    .corner(10.)
                    .bg(paint(STAGE))
                    .cursor_pointer()
                    .tooltip(hint("Preview   Space"))
                    .children(picture.map(|image| {
                        img(image)
                            .size_full()
                            .aspect_ratio(PREVIEW.0 / PREVIEW.1)
                            .object_fit(ObjectFit::Contain)
                            .corner(10.)
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let id = preview_id.clone();
                        this.with_gallery(cx, |gallery, cx| gallery.open_viewer(&id, window, cx));
                    })),
            )
            .children(self.palette_row(gallery, &tile.id, cx))
            .child(self.name.clone())
            .child(stars("rate", tile.rating, 2., self.rate()))
            .child(
                div()
                    .id("file-details")
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(9.))
                    .corner(9.)
                    .bg(fade(TEXT, 0.036))
                    .cursor_pointer()
                    .hover(|s| s.bg(paint(HOVER)))
                    .tooltip(hint(if self.details_open { "Hide file details" } else { "Show file details" }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_xs()
                            .text_color(paint(ROW))
                            .child(div().flex_1().min_w_0().truncate().child(summary.join("  ·  ")))
                            .child(icon(if self.details_open { Icon::Down } else { Icon::Right }, 14., DIM)),
                    )
                    .when(self.details_open, |details_box| {
                        details_box
                            .children(details)
                            .children(text.map(|text| div().text_xs().text_color(paint(DIM)).child(text)))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.details_open = !this.details_open;
                        cx.notify();
                    })),
            )
            .when(!tags.is_empty(), |panel| panel.child(self.tag_chips(&tags, cx)))
            .child(self.tag.clone())
            .child(self.notes.clone())
            .children(tile.fields.iter().map(|(key, value)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(heading(key.clone()).px_0())
                    .child(div().text_sm().text_color(paint(ROW)).child(value.clone()))
            }))
            .when(!gallery.folders.is_empty(), |panel| {
                panel.child(heading("Folders").px_0()).child(self.folder_toggles(
                    gallery,
                    |folder| tile.folders.iter().any(|have| have == folder),
                    cx,
                ))
            })
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .when(has_file, |row| {
                        row.child(tool(
                            "open",
                            Icon::External,
                            "Open in default app   Enter",
                            false,
                            cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.open_current(cx))),
                        ))
                        .child(tool(
                            "reveal",
                            Icon::Folder,
                            "Show in folder",
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.with_gallery(cx, |gallery, cx| gallery.reveal_current(cx))
                            }),
                        ))
                        .child(tool(
                            "copy",
                            Icon::Copy,
                            "Copy path   Ctrl+C",
                            false,
                            cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.copy_paths(cx))),
                        ))
                    })
                    .when_some(link, |row, url| {
                        row.child(tool(
                            "open-link",
                            Icon::Link,
                            "Open link",
                            false,
                            cx.listener(move |this, _, _, cx| {
                                let url = url.clone();
                                this.with_gallery(cx, |gallery, cx| gallery.open_link(&url, cx));
                            }),
                        ))
                    })
                    .child(div().flex_1())
                    .children(self.trash_buttons(trashed, gallery.board_open(), cx)),
            )
    }

    /// Swatch width reflects colour coverage. Alt+click copies the code instead of searching.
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
        let shared = query::tag_labels(tiles.iter().flat_map(|tile| &tile.tags));
        let all_trashed = tiles.iter().all(|tile| tile.trashed.is_some());
        let members: Vec<HashSet<&str>> =
            tiles.iter().map(|tile| tile.folders.iter().map(String::as_str).collect()).collect();

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} selected", tiles.len())))
            .child(stars("rate-many", 0, 2., self.rate()))
            .when(!shared.is_empty(), |panel| panel.child(self.tag_chips(&shared, cx)))
            .child(self.tag.clone())
            .when(!gallery.folders.is_empty(), |panel| {
                panel.child(heading("Folders").px_0()).child(self.folder_toggles(
                    gallery,
                    |folder| members.iter().all(|folders| folders.contains(folder)),
                    cx,
                ))
            })
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(tool(
                        "copy-many",
                        Icon::Copy,
                        "Copy paths   Ctrl+C",
                        false,
                        cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.copy_paths(cx))),
                    ))
                    .child(div().flex_1())
                    .children(self.trash_buttons(all_trashed, gallery.board_open(), cx)),
            )
    }

    fn board_panel(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(icon(Icon::Board, 17., ACCENT_TEXT))
                    .child("Temporary board"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(paint(DIM))
                    .child("Select an image to see its details. Use a folder board to keep your arrangement."),
            )
            .child(label_value("Pan", "Right-drag"))
            .child(label_value("Zoom", "Scroll"))
            .child(label_value("All shortcuts", "?"))
    }

    fn folder_panel(&self, gallery: &Gallery, id: &str, cx: &Context<Self>) -> Div {
        let count = gallery.folder_counts.get(id).copied().unwrap_or(0);
        let children = gallery.tree.find(id).map(|at| gallery.tree.children(at).len()).unwrap_or(0);
        let current = gallery.folder(id).and_then(|folder| folder.color.as_deref());
        let (child, delete, folder) = (id.to_owned(), id.to_owned(), id.to_owned());
        let colors = folder_colors(
            "folder-color",
            current,
            cx.listener(move |this, &color, _, cx| {
                this.with_gallery(cx, |gallery, cx| gallery.set_folder_color(&folder, color, cx));
            }),
        );
        let mut summary = plural(count);
        if children > 0 {
            summary.push_str(&format!("  \u{00b7}  {children} subfolder{}", if children == 1 { "" } else { "s" }));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::Folder, 18., DIM).text_color(swatch(current, DIM)))
                    .child(div().flex_1().min_w_0().child(self.folder_name.clone())),
            )
            .child(div().text_sm().text_color(paint(DIM)).child(summary))
            .child(colors.gap(px(6.)))
            .child(
                div()
                    .pt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(!gallery.board_open(), |row| {
                        row.child(tool(
                            "folder-float",
                            Icon::Float,
                            "Float board   Shift+B",
                            false,
                            cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.float_board(cx))),
                        ))
                    })
                    .child(button(
                        "folder-child",
                        "New subfolder",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            let parent = child.clone();
                            this.with_gallery(cx, |gallery, cx| gallery.new_folder(Some(parent), cx));
                        }),
                    ))
                    .child(div().flex_1())
                    .child(tool(
                        "folder-delete",
                        Icon::Trash,
                        "Delete folder",
                        false,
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
                        this.with_gallery(cx, |gallery, cx| gallery.ask_empty_trash(cx));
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

    /// A chip's name shows everything with that tag; only its × takes the tag off the selection.
    fn tag_chips(&self, tags: &[String], cx: &Context<Self>) -> Div {
        let selected = read(&self.gallery, cx).map_or(0, |gallery| gallery.selection.len());
        let from = if selected == 1 { "this item".to_string() } else { format!("{selected} selected items") };
        div().flex().flex_row().flex_wrap().gap(px(4.)).children(tags.iter().enumerate().map(|(index, tag)| {
            let (show, press, remove) = (tag.clone(), tag.clone(), tag.clone());
            // Named by tag, not by place: a click must not end on the chip that took another's place.
            let id = |part: &'static str| ElementId::from((ElementId::from(part), tag.clone()));
            div()
                .flex()
                .max_w_full()
                .corner(10.)
                .bg(paint(ACTIVE))
                .text_xs()
                .child(
                    div()
                        .id(id("tag-show"))
                        .debug_selector(move || format!("tag-show-{index}"))
                        .min_w_0()
                        .truncate()
                        .pl(px(7.))
                        .pr(px(4.))
                        .py(px(2.))
                        .corner(10.)
                        .cursor_pointer()
                        .hover(|style| style.bg(fade(ACCENT, 0.24)))
                        .tooltip(hint(format!("Search for #{tag} and its subtags")))
                        .child(tag.clone())
                        .on_click(cx.listener(move |this, _, window, cx| this.show_tag(&show, window, cx))),
                )
                .child(
                    div()
                        .id(id("tag-remove"))
                        .debug_selector(move || format!("tag-remove-{index}"))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .w(px(22.))
                        .corner(10.)
                        .cursor_pointer()
                        .hover(|style| style.bg(paint(DANGER_SOFT)))
                        .tooltip(hint(format!("Remove #{tag} from {from}")))
                        .child(icon(Icon::Close, 13., TEXT))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                // Removing a tag moves the next × under the pointer: a double click must not take both.
                                this.removing = read(&this.gallery, cx)
                                    .filter(|_| event.click_count == 1)
                                    .map(|gallery| (press.clone(), gallery.selection.clone()));
                            }),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| this.remove_pressed_tag(&remove, window, cx))),
                )
        }))
    }

    fn show_tag(&self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.with_gallery(cx, |gallery, cx| gallery.search_tag(tag, cx));
        self.focus_gallery(window, cx);
    }

    /// Removes the tag, unless the selection changed while its × was held down.
    fn remove_pressed_tag(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((pressed, selection)) = self.removing.take() else { return };
        self.with_gallery(cx, |gallery, cx| {
            if pressed == tag && gallery.selection == selection {
                gallery.remove_tag(tag, cx);
            }
        });
        self.focus_gallery(window, cx);
    }

    fn folder_toggles(&self, gallery: &Gallery, is_in: impl Fn(&str) -> bool, cx: &Context<Self>) -> Div {
        let rows = gallery.tree.rows(|_| true);
        let empty = rows.is_empty();
        let toggles = rows.into_iter().map(|(at, depth)| {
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
                .child(checkmark(on).flex_shrink_0())
                .child(div().min_w_0().truncate().child(folder.name.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.with_gallery(cx, |gallery, cx| gallery.toggle_folder(&id, cx));
                }))
        });
        div()
            .flex()
            .flex_col()
            .children(toggles)
            .when(empty, |list| list.child(div().text_xs().text_color(paint(FAINT)).child("No folders yet.")))
    }

    fn trash_buttons(&self, trashed: bool, board: bool, cx: &Context<Self>) -> Vec<AnyElement> {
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
        } else if board {
            vec![
                button(
                    "board-remove",
                    "Remove from board",
                    false,
                    cx.listener(|this, _, window, cx| {
                        this.with_gallery(cx, |gallery, cx| gallery.board_action(super::board::Action::Remove, cx));
                        this.focus_gallery(window, cx);
                    }),
                )
                .into_any_element(),
                danger_button(
                    "board-trash",
                    "Move to trash",
                    cx.listener(|this, _, window, cx| {
                        this.with_gallery(cx, |gallery, cx| gallery.board_action(super::board::Action::Trash, cx));
                        this.focus_gallery(window, cx);
                    }),
                )
                .into_any_element(),
            ]
        } else {
            vec![
                tool(
                    "trash",
                    Icon::Trash,
                    "Move to trash   Delete",
                    false,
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
        } else if gallery.board.as_ref().is_some_and(|board| board.read(cx).folder().is_none()) {
            self.board_panel()
        } else if let View::Folder(id) = &gallery.query.view {
            self.folder_panel(gallery, id, cx)
        } else {
            self.trash_panel(gallery, cx)
        };
        div().id("inspector").size_full().pr(px(10.)).pt(px(6.)).child(
            div()
                .id("details-scroll")
                .size_full()
                .overflow_y_scroll()
                .corner(12.)
                .border_1()
                .border_color(paint(BORDER))
                .bg(paint(PANEL))
                .p(px(13.))
                .when(self.drafts.failed, |panel| panel.child(self.unsaved_notice(cx)))
                .child(body)
                .when(
                    gallery.selection.is_empty()
                        && gallery.board.as_ref().is_some_and(|board| board.read(cx).has_removed()),
                    |panel| {
                        panel.child(div().mt(px(12.)).child(button(
                            "board-show-removed",
                            "Show removed items",
                            false,
                            cx.listener(|this, _, window, cx| {
                                this.with_gallery(cx, |gallery, cx| {
                                    gallery.board_action(super::board::Action::ShowRemoved, cx)
                                });
                                this.focus_gallery(window, cx);
                            }),
                        )))
                    },
                ),
        )
    }
}

#[cfg(test)]
mod tag_tests;
