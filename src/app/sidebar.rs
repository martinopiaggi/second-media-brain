use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight, MouseButton,
    MouseDownEvent, SharedString, Stateful, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use second_media_brain::query::View;

use super::{
    DragChip, DraggedFolder, DraggedItems, Gallery,
    input::{InputEvent, TextInput},
    menu::MenuKind,
    read,
    theme::*,
};

/// Tags beyond this many are left out: a sidebar of thousands helps nobody, and search finds them.
const MAX_TAGS: usize = 300;

pub struct Sidebar {
    gallery: WeakEntity<Gallery>,
    rename: Option<Rename>,
    _observe: Subscription,
}

/// A folder being renamed in place.
struct Rename {
    folder: String,
    input: Entity<TextInput>,
    _events: Subscription,
}

impl Sidebar {
    pub fn new(gallery: &Entity<Gallery>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe_in(gallery, window, |this, gallery, window, cx| {
            this.sync_rename(&gallery, window, cx);
            cx.notify();
        });
        Sidebar { gallery: gallery.downgrade(), rename: None, _observe: observe }
    }

    fn sync_rename(&mut self, gallery: &Entity<Gallery>, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = gallery.read(cx).renaming.clone();
        match wanted {
            Some(id) if self.rename.as_ref().is_some_and(|rename| rename.folder == id) => {}
            Some(id) => {
                let name = gallery.read(cx).folder(&id).map(|folder| folder.name.clone()).unwrap_or_default();
                let input = cx.new(|cx| TextInput::new("Folder name", window, cx));
                input.update(cx, |input, cx| {
                    input.set_text(name, cx);
                    input.focus(window, cx);
                });
                let events = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
                    this.on_rename(input, *event, window, cx);
                });
                self.rename = Some(Rename { folder: id, input, _events: events });
            }
            None => self.rename = None,
        }
    }

    fn on_rename(&mut self, input: &Entity<TextInput>, event: InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gallery) = self.gallery.upgrade() else { return };
        let Some(folder) = self.rename.as_ref().map(|rename| rename.folder.clone()) else { return };
        match event {
            InputEvent::Edited => return,
            InputEvent::Submitted | InputEvent::Blurred => {
                let name = input.read(cx).text().to_string();
                self.rename = None;
                gallery.update(cx, |gallery, cx| gallery.rename_folder(&folder, &name, cx));
            }
            InputEvent::Cancelled => {
                self.rename = None;
                gallery.update(cx, |gallery, cx| {
                    gallery.renaming = None;
                    cx.notify();
                });
            }
        }
        if event != InputEvent::Blurred {
            let focus: FocusHandle = gallery.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn with_gallery(&self, cx: &mut Context<Self>, run: impl FnOnce(&mut Gallery, &mut Context<Gallery>)) {
        if let Some(gallery) = self.gallery.upgrade() {
            gallery.update(cx, run);
        }
    }

    fn view_row(
        &self,
        gallery: &Gallery,
        id: &'static str,
        label: &'static str,
        count: usize,
        target: View,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let on = gallery.query.view == target;
        let symbol = match target {
            View::All => Icon::Images,
            View::Uncategorized => Icon::Inbox,
            View::Untagged => Icon::Tag,
            View::Trash => Icon::Trash,
            View::Folder(_) | View::Tag(_) => unreachable!("folders and tags have their own rows"),
        };
        row(id, on)
            .child(icon(symbol, 17., if on { ACCENT_TEXT } else { DIM }))
            .child(div().flex_1().child(label))
            .child(counter(count))
            .on_click(cx.listener(move |this, _, _, cx| {
                let target = target.clone();
                this.with_gallery(cx, |gallery, cx| gallery.set_view(target, cx));
            }))
    }

    fn folder_rows(&self, gallery: &Gallery, cx: &Context<Self>) -> Vec<AnyElement> {
        let expanded = &gallery.prefs.expanded;
        let rows = gallery.tree.rows(|at| expanded.contains(&gallery.folders[at].id));
        rows.into_iter()
            .map(|(at, depth)| {
                let folder = &gallery.folders[at];
                let id = folder.id.clone();
                let on = gallery.query.view == View::Folder(id.clone());
                let has_children = !gallery.tree.children(at).is_empty();
                let open = expanded.contains(&id);
                let count = gallery.folder_counts.get(&id).copied().unwrap_or(0);
                let renaming =
                    self.rename.as_ref().filter(|rename| rename.folder == id).map(|rename| rename.input.clone());
                let (toggle, select, menu, drop, nest) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
                let chevron = div()
                    .id(("chevron", at))
                    .w(px(16.))
                    .h(px(26.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(has_children, |chevron| {
                        chevron
                            .corner(5.)
                            .hover(|s| s.bg(paint(HOVER)))
                            .child(icon(if open { Icon::Down } else { Icon::Right }, 14., DIM))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                let folder = toggle.clone();
                                this.with_gallery(cx, |gallery, cx| gallery.toggle_expanded(&folder, cx));
                            }))
                    });
                let symbol = icon(Icon::Folder, 17., DIM)
                    .text_color(swatch(folder.color.as_deref(), if on { ACCENT_TEXT } else { DIM }));
                let label = match renaming {
                    Some(input) => div().flex_1().min_w_0().child(input).into_any_element(),
                    None => div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(folder.name.clone())
                        .into_any_element(),
                };
                row(("folder", at), on)
                    .pl(px((depth.min(6) * 14) as f32))
                    .child(div().flex().items_center().flex_shrink_0().child(chevron).child(symbol))
                    .child(label)
                    .child(counter(count))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        let folder = select.clone();
                        let rename = event.click_count() >= 2;
                        this.with_gallery(cx, |gallery, cx| {
                            if rename {
                                gallery.start_rename(&folder, cx);
                            } else if gallery.query.view != View::Folder(folder.clone()) {
                                gallery.set_view(View::Folder(folder), cx);
                            }
                        });
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let kind = MenuKind::Folder(menu.clone());
                            this.with_gallery(cx, |gallery, cx| gallery.open_menu(kind, event.position, cx));
                        }),
                    )
                    .on_drag(DraggedFolder { id: id.clone(), name: folder.name.clone().into() }, |dragged, _, _, cx| {
                        cx.new(|_| DragChip(dragged.name.clone()))
                    })
                    .drag_over::<DraggedItems>(|style, _, _, _| style.bg(paint(ACTIVE)))
                    .drag_over::<DraggedFolder>(|style, _, _, _| style.bg(paint(ACTIVE)))
                    .on_drop(cx.listener(move |this, dragged: &DraggedItems, _, cx| {
                        let folder = drop.clone();
                        this.with_gallery(cx, |gallery, cx| {
                            let ids = gallery.drag_set(&dragged.id);
                            gallery.add_to_folder(ids, &folder, cx);
                        });
                    }))
                    .on_drop(cx.listener(move |this, dragged: &DraggedFolder, _, cx| {
                        let parent = nest.clone();
                        this.with_gallery(cx, |gallery, cx| gallery.move_folder(&dragged.id, Some(parent), cx));
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn tag_rows(&self, gallery: &Gallery, cx: &Context<Self>) -> Vec<AnyElement> {
        gallery
            .tags
            .iter()
            .take(MAX_TAGS)
            .enumerate()
            .map(|(index, (tag, count))| {
                let on = matches!(&gallery.query.view, View::Tag(have) if have.eq_ignore_ascii_case(tag));
                let (select, drop) = (tag.clone(), tag.clone());
                row(("tag", index), on)
                    .child(icon(Icon::Hash, 16., if on { ACCENT_TEXT } else { FAINT }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(tag.clone()),
                    )
                    .child(counter(*count))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let tag = select.clone();
                        this.with_gallery(cx, |gallery, cx| gallery.set_view(View::Tag(tag), cx));
                    }))
                    .drag_over::<DraggedItems>(|style, _, _, _| style.bg(paint(ACTIVE)))
                    .on_drop(cx.listener(move |this, dragged: &DraggedItems, _, cx| {
                        let tag = drop.clone();
                        this.with_gallery(cx, |gallery, cx| {
                            let ids = gallery.drag_set(&dragged.id);
                            gallery.add_tag(ids, &tag, cx);
                        });
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(gallery) = read(&self.gallery, cx) else { return div().id("sidebar") };
        let stats = gallery.stats;
        let library = vec![
            self.view_row(gallery, "view-all", "All media", stats.all, View::All, cx),
            self.view_row(gallery, "view-uncategorized", "Uncategorized", stats.uncategorized, View::Uncategorized, cx),
            self.view_row(gallery, "view-untagged", "Untagged", stats.untagged, View::Untagged, cx),
            self.view_row(gallery, "view-trash", "Trash", stats.trash, View::Trash, cx)
                .drag_over::<DraggedItems>(|style, _, _, _| style.bg(paint(DANGER_SOFT)))
                .on_drop(cx.listener(|this, dragged: &DraggedItems, _, cx| {
                    this.with_gallery(cx, |gallery, cx| {
                        let ids = gallery.drag_set(&dragged.id);
                        gallery.trash(ids, cx);
                    });
                })),
        ];
        let folders = self.folder_rows(gallery, cx);
        let no_folders = folders.is_empty();
        let tags_open = gallery.prefs.tags_open;
        let tags = if tags_open { self.tag_rows(gallery, cx) } else { Vec::new() };
        let tag_count = gallery.tags.len();

        div()
            .id("sidebar")
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(super::INSET + super::TOOLBAR))
                    .pt(px(6.))
                    .px(px(10.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        div()
                            .id("app-menu")
                            .w_full()
                            .h(px(42.))
                            .px(px(8.))
                            .flex()
                            .gap(px(9.))
                            .items_center()
                            .corner(10.)
                            .cursor_pointer()
                            .font_weight(FontWeight::SEMIBOLD)
                            .hover(|style| style.bg(fade(TEXT, 0.06)))
                            .child(mark(32.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child("Second Media Brain"),
                            )
                            .child(icon(Icon::Down, 15., DIM))
                            .tooltip(hint(format!(
                                "{}  ·  {}",
                                gallery.library_path().display(),
                                human_size(stats.bytes)
                            )))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let position = gpui::point(px(10.), px(super::INSET + super::TOOLBAR - 2.));
                                this.with_gallery(cx, |gallery, cx| gallery.open_menu(MenuKind::App, position, cx));
                            })),
                    ),
            )
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .pt(px(6.))
                    .children(library)
                    .child(
                        div()
                            .id("folders-heading")
                            .flex_shrink_0()
                            .mt(px(12.))
                            .h(px(34.))
                            .pl(px(10.))
                            .pr(px(2.))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .corner(6.)
                            .drag_over::<DraggedFolder>(|style, _, _, _| style.bg(paint(ACTIVE)))
                            .on_drop(cx.listener(|this, dragged: &DraggedFolder, _, cx| {
                                this.with_gallery(cx, |gallery, cx| gallery.move_folder(&dragged.id, None, cx));
                            }))
                            .child(section("Folders"))
                            .child(
                                tool(
                                    "folder-new",
                                    Icon::Plus,
                                    "New folder",
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.with_gallery(cx, |gallery, cx| gallery.new_folder(None, cx))
                                    }),
                                )
                                .min_w(px(28.))
                                .h(px(28.)),
                            ),
                    )
                    .children(folders)
                    .when(no_folders, |list| {
                        list.child(
                            div()
                                .id("first-folder")
                                .px(px(8.))
                                .py(px(4.))
                                .corner(6.)
                                .cursor_pointer()
                                .text_xs()
                                .text_color(paint(FAINT))
                                .hover(|style| style.text_color(paint(TEXT)))
                                .child("Create your first folder")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.with_gallery(cx, |gallery, cx| gallery.new_folder(None, cx))
                                })),
                        )
                    })
                    .when(tag_count > 0, |list| {
                        list.child(
                            div()
                                .id("tags-heading")
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(4.))
                                .mt(px(12.))
                                .h(px(34.))
                                .px(px(10.))
                                .cursor_pointer()
                                .corner(8.)
                                .hover(|style| style.bg(fade(TEXT, 0.05)))
                                .child(section("Tags"))
                                .child(icon(if tags_open { Icon::Down } else { Icon::Right }, 13., FAINT))
                                .child(div().flex_1())
                                .child(div().text_xs().text_color(paint(FAINT)).child(tag_count.to_string()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.with_gallery(cx, |gallery, cx| gallery.toggle_tags(cx))
                                })),
                        )
                    })
                    .children(tags),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(5.))
                    .mx(px(12.))
                    .pt(px(10.))
                    .pb(px(12.))
                    .border_t_1()
                    .border_color(paint(BORDER))
                    .child(
                        tool(
                            "import",
                            Icon::Plus,
                            "Import files   Ctrl+O",
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.with_gallery(cx, |gallery, cx| gallery.import_dialog(cx))
                            }),
                        )
                        .px(px(10.))
                        .bg(fade(TEXT, 0.06))
                        .child("Import"),
                    )
                    .child(div().flex_1())
                    .child(tool(
                        "help",
                        Icon::Keyboard,
                        "Keyboard shortcuts   ?",
                        false,
                        cx.listener(|this, _, window, cx| {
                            this.with_gallery(cx, |gallery, cx| gallery.show_help(window, cx))
                        }),
                    ))
                    .child(tool(
                        "settings",
                        Icon::Settings,
                        "Settings",
                        false,
                        cx.listener(|this, _, window, cx| {
                            this.with_gallery(cx, |gallery, cx| gallery.open_settings(window, cx))
                        }),
                    )),
            )
    }
}

fn section(label: &'static str) -> Div {
    div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(paint(DIM)).child(label)
}

fn row(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(9.))
        .h(px(32.))
        .pl(px(16.))
        .pr(px(10.))
        .corner(8.)
        .cursor_pointer()
        .text_size(px(13.5))
        .when(on, |row| row.bg(paint(ACTIVE)).text_color(paint(TEXT)).font_weight(FontWeight::MEDIUM))
        .when(!on, |row| row.text_color(paint(ROW)).hover(|style| style.bg(fade(TEXT, 0.065)).text_color(paint(TEXT))))
}

fn counter(count: usize) -> Div {
    div().flex_shrink_0().text_xs().text_color(paint(FAINT)).child(if count == 0 {
        SharedString::default()
    } else {
        count.to_string().into()
    })
}
