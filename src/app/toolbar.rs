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
    board::{Board, BoardEvent, Mode},
    input::{InputEvent, TextInput},
    menu::{MenuKind, sort_summary},
    prefs::Prefs,
    read,
    theme::*,
};

/// Below this width the layout and caption actions share a single menu.
const COMPACT: f32 = 880.;

fn layout_icon(layout: Layout) -> Icon {
    match layout {
        Layout::Masonry => Icon::Waterfall,
        Layout::Justified => Icon::Justified,
        Layout::Grid => Icon::Grid,
    }
}

pub struct Toolbar {
    gallery: WeakEntity<Gallery>,
    search: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

impl Toolbar {
    pub fn new(gallery: &Entity<Gallery>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::search("Search", window, cx));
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
            position.y = px(super::INSET + super::TOOLBAR - 4.);
            this.with_gallery(cx, |gallery, cx| gallery.open_menu(kind, position, cx));
        })
    }

    fn toggle_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_gallery(cx, |gallery, cx| gallery.set_query(|q| q.regex = !q.regex, cx));
        let focus = self.search.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    fn search_box(&self, gallery: &Gallery, width: f32, window: &Window, cx: &Context<Self>) -> Div {
        let focused = self.search.read(cx).is_focused(window);
        let invalid = gallery.search_error.is_some();
        let regex = gallery.query.regex;
        div()
            .w(px((width * 0.30).clamp(204., 350.)))
            .mr(px(6.))
            .pr(px(5.))
            .flex()
            .items_center()
            .flex_shrink_0()
            .corner(10.)
            .bg(paint(RAISED))
            .border_1()
            .border_color(if invalid {
                paint(DANGER)
            } else if focused {
                fade(ACCENT, 0.85)
            } else {
                paint(BORDER)
            })
            .when(!invalid && !focused, |el| el.hover(|s| s.border_color(paint(EDGE))))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.alt && event.keystroke.key == "r" {
                    cx.stop_propagation();
                    if !event.is_held {
                        this.toggle_regex(window, cx);
                    }
                }
            }))
            .child(div().min_w_0().flex_1().child(self.search.clone()))
            .child(
                tool(
                    "regex",
                    Icon::Regex,
                    if regex { "Use plain search   Alt+R" } else { "Use regular expressions   Alt+R" },
                    regex,
                    cx.listener(|this, _, window, cx| this.toggle_regex(window, cx)),
                )
                .h(px(24.))
                .min_w(px(25.))
                .corner(6.)
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .debug_selector(|| "regex-toggle".into()),
            )
    }

    /// The view's name; inside nested folders, the path to it, each step a way back up.
    fn title(&self, gallery: &Gallery, cx: &Context<Self>) -> AnyElement {
        let plain = |text: String| div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(text);
        let title = match &gallery.query.view {
            View::All => plain("All media".into()),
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
                        .child(icon(Icon::Right, 14., FAINT))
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
        title.text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).into_any_element()
    }
}

impl Toolbar {
    /// Keep the camera controls out of the picture, even on a narrow board with the inspector open.
    fn board_buttons(&self, board: &Entity<Board>, cx: &Context<Self>) -> Div {
        let current = board.read(cx).mode();
        let modes = Mode::ALL.into_iter().enumerate().map(|(index, mode)| {
            let board = board.clone();
            let symbol = match mode {
                Mode::Waterfall => Icon::Waterfall,
                Mode::Grid => Icon::Grid,
                Mode::Free => Icon::Board,
            };
            tool(
                ("board-mode", index),
                symbol,
                mode.label(),
                current == mode,
                cx.listener(move |_, _, _, cx| {
                    board.update(cx, |board, cx| board.set_mode(mode, cx));
                    cx.notify();
                }),
            )
            .h(px(28.))
            .corner(7.)
        });
        let fit = board.clone();
        let float = board.clone();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .child(div().flex().corner(10.).bg(paint(RAISED)).p(px(3.)).gap(px(2.)).children(modes))
            .child(tool("board-fit", Icon::Fit, "Fit all   Home", false, move |_, _, cx| fit.update(cx, Board::refit)))
            .child(tool("board-float", Icon::Float, "Float over other apps   Shift+B", false, move |_, _, cx| {
                float.update(cx, |_, cx| cx.emit(BoardEvent::Float));
            }))
    }

    fn view_buttons(&self, prefs: &Prefs, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .debug_selector(|| "view-buttons".into())
            .child(div().flex().corner(10.).bg(paint(RAISED)).p(px(3.)).gap(px(2.)).children(
                Layout::ALL.into_iter().enumerate().map(|(index, layout)| {
                    tool(
                        ("layout", index),
                        layout_icon(layout),
                        layout.label(),
                        prefs.layout == layout,
                        cx.listener(move |this, _, _, cx| {
                            this.with_gallery(cx, |gallery, cx| gallery.set_layout(layout, cx))
                        }),
                    )
                    .h(px(28.))
                    .min_w(px(32.))
                    .corner(7.)
                }),
            ))
            .child(tool(
                "captions",
                Icon::Captions,
                if prefs.captions { "Hide names" } else { "Show names" },
                prefs.captions,
                cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.toggle_captions(cx))),
            ))
    }
}

impl Render for Toolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(gallery) = read(&self.gallery, cx) else { return div() };
        let width = window.viewport_size().width.as_f32() - gallery.sidebar_width() - super::INSET;
        let compact = width < COMPACT;
        let query = &gallery.query;
        let prefs = &gallery.prefs;
        let filters = query.filters();
        let board_open = gallery.board_open();
        let can_board = board_open || gallery.selection.len() > 1 || matches!(query.view, View::Folder(_));
        let sort = sort_summary(query.sort, query.descending);
        let sorted = query.sort != SortKey::Created || !query.descending;
        let divider = || div().mx(px(5.)).w(px(1.)).h(px(18.)).flex_shrink_0().bg(paint(EDGE));

        div()
            .size_full()
            .px(px(12.))
            .pt(px(4.))
            .flex()
            .items_center()
            .gap(px(5.))
            .child(
                tool(
                    "toggle-sidebar",
                    Icon::Sidebar,
                    if gallery.sidebar_hidden { "Show sidebar   Ctrl+B" } else { "Hide sidebar   Ctrl+B" },
                    false,
                    cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.toggle_sidebar(cx))),
                )
                .debug_selector(|| "toggle-sidebar".into()),
            )
            .child(
                div()
                    .pl(px(4.))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .child(self.title(gallery, cx)),
            )
            .when(!board_open, |bar| {
                bar.child(self.search_box(gallery, width, window, cx))
                    .child(tool(
                        "sort",
                        Icon::Sort,
                        format!("Sort: {sort}"),
                        sorted,
                        self.dropdown_menu(MenuKind::Sort, cx),
                    ))
                    .child(
                        tool(
                            "filter",
                            Icon::Filter,
                            "Filter media",
                            filters > 0,
                            self.dropdown_menu(MenuKind::Filter, cx),
                        )
                        .when(filters > 0, |b| b.px(px(8.)).child(filters.to_string())),
                    )
                    .child(divider())
                    .when(compact, |bar| {
                        let menu = tool(
                            "view",
                            layout_icon(prefs.layout),
                            "View options",
                            false,
                            self.dropdown_menu(MenuKind::View, cx),
                        );
                        bar.child(
                            menu.px(px(6.)).child(icon(Icon::Down, 13., DIM)).debug_selector(|| "view-menu".into()),
                        )
                    })
                    .when(!compact, |bar| bar.child(self.view_buttons(prefs, cx)))
            })
            .when_some(gallery.board.as_ref(), |bar, board| bar.child(self.board_buttons(board, cx)))
            .when(can_board, |bar| {
                bar.child(
                    tool(
                        "board",
                        if board_open { Icon::Close } else { Icon::Board },
                        if board_open { "Close board   B" } else { "Open board   B" },
                        board_open,
                        cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.toggle_board(cx))),
                    )
                    .debug_selector(|| "board-toggle".into()),
                )
            })
            .when(gallery.has_details(), |bar| {
                bar.child(divider()).child(
                    tool(
                        "toggle-details",
                        Icon::Details,
                        if gallery.inspector_open() { "Hide details   I" } else { "Show details   I" },
                        gallery.inspector_open(),
                        cx.listener(|this, _, _, cx| this.with_gallery(cx, |gallery, cx| gallery.toggle_details(cx))),
                    )
                    .debug_selector(|| "toggle-details".into()),
                )
            })
    }
}
