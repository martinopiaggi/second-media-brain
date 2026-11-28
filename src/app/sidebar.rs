use abacus_desktop::query::View;
use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight, MouseButton,
    MouseDownEvent, SharedString, Stateful, Subscription, WeakEntity, Window, div, prelude::*, px, rgb,
};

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
    pub fn new(gallery: WeakEntity<Gallery>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let strong = gallery.upgrade().expect("the gallery makes its sidebar while it exists");
        let observe = cx.observe_in(&strong, window, |this, gallery, window, cx| {
            this.sync_rename(&gallery, window, cx);
            cx.notify();
        });
        Sidebar { gallery, rename: None, _observe: observe }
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
        row(id, 0, on).child(div().flex_1().child(label)).child(counter(count)).on_click(cx.listener(
            move |this, _, _, cx| {
                let target = target.clone();
                this.with_gallery(cx, |gallery, cx| gallery.set_view(target, cx));
            },
        ))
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
                    .w(px(14.))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(rgb(FAINT))
                    .hover(|style| style.text_color(rgb(TEXT)))
                    .when(has_children, |chevron| {
                        chevron.child(if open { "\u{25be}" } else { "\u{25b8}" }).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                let folder = toggle.clone();
                                this.with_gallery(cx, |gallery, cx| gallery.toggle_expanded(&folder, cx));
                            },
                        ))
                    });
                let dot = div().flex_shrink_0().size(px(8.)).rounded_full().bg(rgb(folder
                    .color
                    .as_deref()
                    .and_then(hex)
                    .unwrap_or(FAINT)));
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
                row(("folder", at), depth, on)
                    .pl(px(2. + depth as f32 * 14.))
                    .child(chevron)
                    .child(dot)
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
                    .drag_over::<DraggedItems>(|style, _, _, _| style.bg(rgb(ACTIVE)))
                    .drag_over::<DraggedFolder>(|style, _, _, _| style.bg(rgb(ACTIVE)))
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
                row(("tag", index), 0, on)
                    .child(div().text_color(rgb(FAINT)).child("#"))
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
                    .drag_over::<DraggedItems>(|style, _, _, _| style.bg(rgb(ACTIVE)))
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
            self.view_row(gallery, "view-all", "All", stats.all, View::All, cx),
            self.view_row(gallery, "view-uncategorized", "Uncategorized", stats.uncategorized, View::Uncategorized, cx),
            self.view_row(gallery, "view-untagged", "Untagged", stats.untagged, View::Untagged, cx),
            self.view_row(gallery, "view-trash", "Trash", stats.trash, View::Trash, cx)
                .drag_over::<DraggedItems>(|style, _, _, _| style.bg(rgb(DANGER_SOFT)))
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
            .border_r_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .h(px(super::TOOLBAR))
                    .px(px(10.))
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .id("app-menu")
                            .px(px(6.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .font_weight(FontWeight::SEMIBOLD)
                            .hover(|style| style.bg(rgb(HOVER)))
                            .child("Abacus  \u{25be}")
                            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                                let position = event.position();
                                this.with_gallery(cx, |gallery, cx| gallery.open_menu(MenuKind::App, position, cx));
                            })),
                    )
                    .child(div().text_xs().text_color(rgb(FAINT)).child(human_size(stats.bytes))),
            )
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(heading("LIBRARY"))
                    .children(library)
                    .child(
                        div()
                            .id("folders-heading")
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .rounded(px(6.))
                            .drag_over::<DraggedFolder>(|style, _, _, _| style.bg(rgb(ACTIVE)))
                            .on_drop(cx.listener(|this, dragged: &DraggedFolder, _, cx| {
                                this.with_gallery(cx, |gallery, cx| gallery.move_folder(&dragged.id, None, cx));
                            }))
                            .child(heading("FOLDERS"))
                            .child(
                                div()
                                    .id("folder-new")
                                    .px(px(8.))
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .text_color(rgb(DIM))
                                    .hover(|style| style.text_color(rgb(TEXT)).bg(rgb(HOVER)))
                                    .child("+")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.with_gallery(cx, |gallery, cx| gallery.new_folder(None, cx))
                                    })),
                            ),
                    )
                    .children(folders)
                    .when(no_folders, |list| {
                        list.child(
                            div()
                                .id("first-folder")
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(rgb(FAINT))
                                .hover(|style| style.text_color(rgb(TEXT)))
                                .child("+ Create your first folder")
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
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .rounded(px(6.))
                                .hover(|style| style.bg(rgb(HOVER)))
                                .child(heading(format!("{}  TAGS", if tags_open { "\u{25be}" } else { "\u{25b8}" })))
                                .child(
                                    div()
                                        .pr(px(8.))
                                        .pt(px(8.))
                                        .text_xs()
                                        .text_color(rgb(FAINT))
                                        .child(tag_count.to_string()),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.with_gallery(cx, |gallery, cx| gallery.toggle_tags(cx))
                                })),
                        )
                    })
                    .children(tags),
            )
    }
}

fn row(id: impl Into<ElementId>, depth: usize, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .pl(px(8. + depth as f32 * 14.))
        .pr(px(8.))
        .rounded(px(6.))
        .cursor_pointer()
        .when(on, |row| row.bg(rgb(ACTIVE)).text_color(rgb(TEXT)))
        .when(!on, |row| row.text_color(rgb(0xcfd0d5)).hover(|style| style.bg(rgb(HOVER))))
}

fn counter(count: usize) -> Div {
    div().flex_shrink_0().text_xs().text_color(rgb(FAINT)).child(if count == 0 {
        SharedString::default()
    } else {
        count.to_string().into()
    })
}
