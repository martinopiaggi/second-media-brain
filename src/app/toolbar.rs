use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Subscription, WeakEntity, Window,
    div, prelude::*, px,
};
use second_media_brain::{
    layout::Layout,
    query::{SortKey, View},
};

use super::{
    Gallery,
    input::{InputEvent, TextInput},
    menu::{MenuKind, sort_summary},
    prefs::Prefs,
    read,
    theme::*,
};

/// Below this many pixels the view's buttons fold into a menu; below `NARROW` the search shrinks too.
const COMPACT: f32 = 1010.0;
const NARROW: f32 = 800.0;

pub struct Toolbar {
    gallery: WeakEntity<Gallery>,
    search: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

impl Toolbar {
    pub fn new(gallery: &Entity<Gallery>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search    /", window, cx));
        let subscriptions = [
            cx.observe_in(gallery, window, |this, gallery, window, cx| {
                let text = gallery.read(cx).query.text.clone();
                this.search.update(cx, |search, cx| {
                    if !search.is_focused(window) {
                        search.set_text(text, cx);
                    }
                });
                cx.notify();
            }),
            cx.subscribe_in(&search, window, |this, search, event: &InputEvent, window, cx| {
                this.on_search(search, *event, window, cx)
            }),
        ];
        Toolbar { gallery: gallery.downgrade(), search, _subscriptions: subscriptions }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.focus(window, cx));
    }

    fn on_search(
        &mut self,
        search: &Entity<TextInput>,
        event: InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gallery) = self.gallery.upgrade() else { return };
        match event {
            InputEvent::Edited => {
                let text = search.read(cx).text().to_string();
                gallery.update(cx, |gallery, cx| gallery.set_search(text, cx));
            }
            InputEvent::Submitted => {
                let focus: FocusHandle = gallery.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            InputEvent::Cancelled => {
                search.update(cx, |search, cx| search.set_text("", cx));
                gallery.update(cx, |gallery, cx| gallery.set_search(String::new(), cx));
                let focus: FocusHandle = gallery.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            InputEvent::Blurred => {}
        }
    }

    fn with_gallery(&self, cx: &mut Context<Self>, run: impl FnOnce(&mut Gallery, &mut Context<Gallery>)) {
        if let Some(gallery) = self.gallery.upgrade() {
            gallery.update(cx, run);
        }
    }

    fn dropdown_menu(
        &self,
        kind: MenuKind,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, event: &ClickEvent, _, cx| {
            let kind = kind.clone();
            let mut position = event.position();
            position.y = px(super::TOOLBAR - 6.);
            this.with_gallery(cx, |gallery, cx| gallery.open_menu(kind, position, cx));
        })
    }

    /// The view's name; inside nested folders, the path to it, each step a way back up.
    fn title(&self, gallery: &Gallery, cx: &Context<Self>) -> AnyElement {
        let plain = |text: String| div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(text);
        let title = match &gallery.query.view {
            View::All => plain("All".into()),
            View::Uncategorized => plain("Uncategorized".into()),
            View::Untagged => plain("Untagged".into()),
            View::Trash => plain("Trash".into()),
            View::Tag(tag) => plain(format!("# {tag}")),
            View::Folder(id) => {
                let Some(at) = gallery.tree.find(id) else { return plain("Folder".into()).into_any_element() };
                let steps = gallery.tree.ancestors(at).into_iter().map(|ancestor| {
                    let folder = &gallery.folders[ancestor];
                    let target = folder.id.clone();
                    div()
                        .flex()
                        .flex_row()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .id(("crumb", ancestor))
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .cursor_pointer()
                                .text_color(paint(DIM))
                                .hover(|style| style.text_color(paint(TEXT)).underline())
                                .child(folder.name.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let target = View::Folder(target.clone());
                                    this.with_gallery(cx, |gallery, cx| gallery.set_view(target, cx));
                                })),
                        )
                        .child(div().flex_shrink_0().text_color(paint(FAINT)).child("\u{203a}"))
                });
                div()
                    .flex()
                    .flex_row()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .children(steps)
                    .child(plain(gallery.folders[at].name.clone()))
            }
        };
        title.font_weight(FontWeight::SEMIBOLD).into_any_element()
    }
}

impl Toolbar {
    /// The layouts side by side, the names box and the size buttons: the view, for a toolbar wide enough.
    fn view_buttons(&self, prefs: &Prefs, layouts: Vec<(&'static str, bool, Click)>, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .debug_selector(|| "view-buttons".into())
            .child(segmented("layout", layouts))
            .child(checkbox(
                "captions",
                "Names",
                prefs.captions,
                cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.toggle_captions(cx))),
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .gap(px(2.))
                    .child(button(
                        "smaller",
                        "\u{2212}",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.with_gallery(cx, |gallery, cx| gallery.resize_tiles(-1., cx))
                        }),
                    ))
                    .child(button(
                        "bigger",
                        "+",
                        false,
                        cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.resize_tiles(1., cx))),
                    )),
            )
    }
}

impl Render for Toolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(gallery) = read(&self.gallery, cx) else { return div() };
        // A window too narrow for every button folds the view's buttons into one menu, then shrinks the search.
        let width = window.viewport_size().width.as_f32() - super::SIDEBAR;
        let compact = width < COMPACT;
        let search = if width < NARROW { 150. } else { 200. };
        let query = &gallery.query;
        let prefs = &gallery.prefs;
        let filters = match query.filters() {
            0 => "Filter".to_string(),
            count => format!("Filter \u{00b7} {count}"),
        };
        let layouts: Vec<(&'static str, bool, Click)> = Layout::ALL
            .into_iter()
            .map(|layout| {
                let pick: Click = Box::new(cx.listener(move |this, _, _, cx| {
                    this.with_gallery(cx, |gallery, cx| gallery.set_layout(layout, cx))
                }));
                (layout.label(), layout == prefs.layout, pick)
            })
            .collect();
        let board_open = gallery.board_open();
        let can_board = board_open || gallery.selection.len() > 1 || matches!(query.view, View::Folder(_));
        let sort = if query.sort == SortKey::Random {
            "Sort: Shuffled".to_string()
        } else {
            format!("Sort: {}", sort_summary(query.sort, query.descending))
        };

        div()
            .size_full()
            .px(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .border_b_1()
            .border_color(paint(BORDER))
            .child(div().flex_1().min_w(px(60.)).flex().flex_row().items_center().child(self.title(gallery, cx)))
            .child(div().w(px(search)).flex_shrink_0().child(self.search.clone()))
            .child(dropdown(
                "sort",
                sort,
                query.sort != SortKey::Created || !query.descending,
                self.dropdown_menu(MenuKind::Sort, cx),
            ))
            .child(dropdown("filter", filters, query.filters() > 0, self.dropdown_menu(MenuKind::Filter, cx)))
            .child(div().w(px(6.)).flex_shrink_0())
            .when(compact, |bar| {
                let menu = dropdown("view", prefs.layout.label(), false, self.dropdown_menu(MenuKind::View, cx));
                bar.child(menu.debug_selector(|| "view-menu".into()))
            })
            .when(!compact, |bar| bar.child(self.view_buttons(prefs, layouts, cx)))
            .when(can_board, |bar| {
                bar.child(button(
                    "board",
                    if board_open { "Close board" } else { "Board" },
                    board_open,
                    cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.toggle_board(cx))),
                ))
            })
    }
}
