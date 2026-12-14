use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ClickEvent, Context, ElementId, Entity, ExternalPaths, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Subscription, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowKind, WindowOptions, div, point, prelude::*, px,
    size,
};
use second_media_brain::catalog::Tile;

use super::{
    Gallery,
    board::{Board, BoardEvent, Mode, Place},
    command,
    prefs::Float,
    system,
    theme::*,
    thumbs::Thumbs,
};

const BAR: f32 = 34.0;
const MENU_WIDTH: f32 = 230.0;
const ROW: f32 = 26.0;
const SEPARATOR: f32 = 9.0;
/// The steps the bar's opacity button goes round.
const OPACITIES: [f32; 4] = [1.0, 0.85, 0.7, 0.5];
/// Fainter than this and the board is hard to find again.
const FAINTEST: f32 = 0.2;

/// What a floating board shows, and how floating boards were last left.
pub struct Floating {
    pub title: SharedString,
    pub folder: Option<String>,
    pub members: Vec<Tile>,
    pub saved: Option<second_media_brain_core::Board>,
    pub look: Float,
}

/// A board in a window of its own that stays above other programs: a reference to work from in another app. The
/// window has no frame; its bar shows while the pointer is over it.
pub struct Overlay {
    gallery: WeakEntity<Gallery>,
    board: Entity<Board>,
    title: SharedString,
    look: Float,
    /// Clicks fall through the window to the program below. Never remembered: a board that started so would be hard
    /// to get hold of.
    through: bool,
    /// The system wouldn't make the window see-through as a whole, so its contents are faded instead.
    faded: bool,
    menu: Option<Point<Pixels>>,
    problem: Option<SharedString>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// Opens a floating board where the last one was, or in the middle of the screen.
pub fn open(
    gallery: WeakEntity<Gallery>,
    thumbs: Entity<Thumbs>,
    floating: Floating,
    cx: &mut App,
) -> anyhow::Result<AnyWindowHandle> {
    let bounds = floating
        .look
        .bounds
        .map(|[x, y, w, h]| Bounds::new(point(px(x), px(y)), size(px(w), px(h))))
        .filter(|bounds| cx.displays().iter().any(|display| display.bounds().intersects(bounds)))
        .unwrap_or_else(|| Bounds::centered(None, size(px(560.), px(420.)), cx));
    let handle = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::Normal,
            is_movable: true,
            is_resizable: true,
            is_minimizable: true,
            window_background: WindowBackgroundAppearance::Transparent,
            window_min_size: Some(size(px(240.), px(180.))),
            app_id: Some("second-media-brain-board".into()),
            ..Default::default()
        },
        move |window, cx| {
            let Floating { title, folder, members, saved, look } = floating;
            let board = cx.new(|cx| Board::new(gallery.clone(), thumbs, folder, members, saved, Place::Window, cx));
            cx.new(|cx| Overlay::new(gallery, board, title, look, window, cx))
        },
    )?;
    Ok(handle.into())
}

impl Overlay {
    fn new(
        gallery: WeakEntity<Gallery>,
        board: Entity<Board>,
        title: SharedString,
        look: Float,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let subscriptions = vec![
            cx.subscribe(&board, |this, _, event: &BoardEvent, cx| {
                if let BoardEvent::Menu(at) = event {
                    this.menu = Some(*at);
                    cx.notify();
                }
            }),
            cx.observe_window_bounds(window, |this, window, _| {
                if let WindowBounds::Windowed(bounds) = window.window_bounds() {
                    this.look.bounds = Some([
                        bounds.origin.x.as_f32(),
                        bounds.origin.y.as_f32(),
                        bounds.size.width.as_f32(),
                        bounds.size.height.as_f32(),
                    ]);
                }
            }),
        ];
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| this.keep(cx));
            }
            true
        });
        let mut overlay = Overlay {
            gallery,
            board,
            title,
            look,
            through: false,
            faded: false,
            menu: None,
            problem: None,
            focus,
            _subscriptions: subscriptions,
        };
        overlay.pin(overlay.look.on_top, window);
        overlay.layer(window);
        overlay
    }

    fn pin(&mut self, on_top: bool, window: &mut Window) {
        self.problem = system::keep_on_top(window, on_top).err().map(|err| format!("{err:#}").into());
        self.look.on_top = on_top && self.problem.is_none();
    }

    /// Applies the opacity and the click-through to the window as a whole, or fades the contents where it can't.
    fn layer(&mut self, window: &mut Window) {
        self.faded = system::set_layering(window, self.look.opacity, self.through).is_err();
        let through = if self.through { "  (clicks pass through: Ctrl+Shift+T)" } else { "" };
        window.set_window_title(&format!("{} \u{2014} Second Media Brain board{through}", self.title));
    }

    fn set_opacity(&mut self, opacity: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.look.opacity = opacity.clamp(FAINTEST, 1.);
        self.layer(window);
        cx.notify();
    }

    fn next_opacity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = OPACITIES.into_iter().find(|&step| step < self.look.opacity - 0.01).unwrap_or(1.);
        self.set_opacity(next, window, cx);
    }

    /// Lets clicks fall through to the program below, or takes them back. The gallery calls it too, so it says
    /// nothing to the gallery: see `toggle_through`.
    pub(super) fn set_through(&mut self, through: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.through = through;
        self.menu = None;
        self.layer(window);
        cx.notify();
    }

    /// The board's own switch, which tells the gallery's status line how to undo it.
    fn toggle_through(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let through = !self.through;
        self.set_through(through, window, cx);
        let _ = self.gallery.update(cx, |gallery, cx| gallery.say_through(through, cx));
    }

    #[cfg(test)]
    pub(super) fn lets_clicks_through(&self) -> bool {
        self.through
    }

    /// Saves what moved on the board, and how the window was left for the next one.
    fn keep(&mut self, cx: &mut Context<Self>) {
        let changes = self.board.update(cx, |board, _| board.take_changes());
        let look = self.look.clone();
        let _ = self.gallery.update(cx, |gallery, cx| {
            if let Some((folder, board)) = changes {
                gallery.save_board(&folder, &board);
            }
            gallery.remember_float(look, cx);
        });
    }

    #[cfg(test)]
    pub(super) fn look(&self) -> &Float {
        &self.look
    }

    #[cfg(test)]
    pub(super) fn board_ids(&self, cx: &App) -> Vec<String> {
        self.board.read(cx).ids().to_vec()
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep(cx);
        window.remove_window();
    }

    /// Puts the board back in the gallery's window, as it is now.
    pub(super) fn dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep(cx);
        let (folder, ids, snapshot) = {
            let board = self.board.read(cx);
            (board.folder().map(str::to_string), board.ids().to_vec(), board.snapshot())
        };
        let _ = self.gallery.update(cx, |gallery, cx| gallery.dock_board(folder, ids, snapshot, cx));
        window.remove_window();
    }

    /// Files dropped on a folder's board go into the folder, and so onto the board.
    pub(super) fn drop_files(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let paths = paths.paths().to_vec();
        self.import_to_folder(cx, |gallery, folder, cx| gallery.import_into(paths, Some(folder), cx));
    }

    /// Ctrl+V: pictures, files and links pasted on a folder's board go into the folder, and so onto the board.
    fn paste(&mut self, cx: &mut Context<Self>) {
        self.import_to_folder(cx, |gallery, folder, cx| gallery.paste_into(Some(folder), cx));
    }

    /// Imports into the board's folder. A board of picked items has none, and says where to drop instead.
    fn import_to_folder(
        &mut self,
        cx: &mut Context<Self>,
        import: impl FnOnce(&mut Gallery, String, &mut Context<Gallery>),
    ) {
        let folder = self.board.read(cx).folder().map(str::to_string);
        let _ = self.gallery.update(cx, |gallery, cx| match folder {
            Some(folder) => import(gallery, folder, cx),
            None => {
                gallery.status = "Drop or paste on a folder's floating board to add to it".into();
                cx.notify();
            }
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if command(&keystroke.modifiers) {
            match keystroke.key.as_str() {
                "w" => self.close(window, cx),
                "v" => self.paste(cx),
                "t" if keystroke.modifiers.shift => self.toggle_through(window, cx),
                _ => {}
            }
            return;
        }
        match keystroke.key.as_str() {
            "escape" => self.menu = None,
            "f" => self.board.update(cx, |board, cx| board.refit(cx)),
            "t" => self.pin(!self.look.on_top, window),
            "[" => self.set_opacity(self.look.opacity - 0.1, window, cx),
            "]" => self.set_opacity(self.look.opacity + 0.1, window, cx),
            _ => return,
        }
        cx.notify();
    }

    /// The window's bar: a handle to move it by, and what can be done with the board.
    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let opacity = format!("{:.0}%", self.look.opacity * 100.);
        let title = self.problem.clone().unwrap_or_else(|| self.title.clone());
        div()
            .id("overlay-bar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(BAR))
            .px(px(6.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .occlude()
            .bg(fade(PANEL, 0.94))
            .border_b_1()
            .border_color(paint(BORDER))
            .child(
                div()
                    .id("overlay-handle")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .text_xs()
                    .text_color(paint(if self.problem.is_some() { DANGER } else { DIM }))
                    .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(title)),
            )
            .child(button(
                "overlay-fit",
                "Fit",
                false,
                cx.listener(|this, _, _, cx| this.board.update(cx, |board, cx| board.refit(cx))),
            ))
            .child(button(
                "overlay-opacity",
                opacity,
                self.look.opacity < 1.,
                cx.listener(|this, _, window, cx| this.next_opacity(window, cx)),
            ))
            .child(button(
                "overlay-pin",
                if self.look.on_top { "On top" } else { "Pin" },
                self.look.on_top,
                cx.listener(|this, _, window, cx| {
                    this.pin(!this.look.on_top, window);
                    cx.notify();
                }),
            ))
            .child(button("overlay-dock", "Dock", false, cx.listener(|this, _, window, cx| this.dock(window, cx))))
            .child(button(
                "overlay-close",
                "\u{2715}",
                false,
                cx.listener(|this, _, window, cx| this.close(window, cx)),
            ))
    }

    fn menu_layer(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.menu?;
        let mode = self.board.read(cx).mode();
        let mut rows: Vec<(f32, AnyElement)> = vec![
            (
                ROW,
                menu_row(
                    "overlay-menu-fit",
                    "Fit all",
                    "F",
                    None,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        this.board.update(cx, |board, cx| board.refit(cx));
                    }),
                ),
            ),
            (SEPARATOR, separator()),
        ];
        for (index, choice) in Mode::ALL.into_iter().enumerate() {
            let pick = cx.listener(move |this, _, _, cx| {
                this.menu = None;
                this.board.update(cx, |board, cx| board.set_mode(choice, cx));
            });
            rows.push((ROW, menu_row(("overlay-menu-mode", index), choice.label(), "", Some(choice == mode), pick)));
        }
        rows.push((SEPARATOR, separator()));
        for (index, step) in OPACITIES.into_iter().enumerate() {
            let on = (self.look.opacity - step).abs() < 0.01;
            let pick = cx.listener(move |this, _, window, cx| {
                this.menu = None;
                this.set_opacity(step, window, cx);
            });
            let label = format!("Opacity {:.0}%", step * 100.);
            rows.push((ROW, menu_row(("overlay-menu-opacity", index), label, "", Some(on), pick)));
        }
        let pin = cx.listener(|this, _, window, cx| {
            this.menu = None;
            this.pin(!this.look.on_top, window);
            cx.notify();
        });
        rows.push((ROW, menu_row("overlay-menu-pin", "Keep on top", "T", Some(self.look.on_top), pin)));
        let through = cx.listener(|this, _, window, cx| this.toggle_through(window, cx));
        rows.push((
            ROW,
            menu_row("overlay-menu-through", "Let clicks through", "Ctrl+Shift+T", Some(self.through), through),
        ));
        rows.push((SEPARATOR, separator()));
        let dock = cx.listener(|this, _, window, cx| this.dock(window, cx));
        rows.push((ROW, menu_row("overlay-menu-dock", "Back to Second Media Brain", "", None, dock)));
        let close = cx.listener(|this, _, window, cx| this.close(window, cx));
        rows.push((ROW, menu_row("overlay-menu-close", "Close", "Ctrl+W", None, close)));

        let height = rows.iter().map(|(height, _)| height).sum::<f32>() + 12.;
        let viewport = window.viewport_size();
        let x = at.x.as_f32().min(viewport.width.as_f32() - MENU_WIDTH - 4.).max(4.);
        let y = at.y.as_f32().min(viewport.height.as_f32() - height - 4.).max(4.);
        let dismiss = |this: &mut Self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
            this.menu = None;
            cx.notify();
        };
        Some(
            div()
                .id("overlay-menu-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(dismiss))
                .on_mouse_down(MouseButton::Right, cx.listener(dismiss))
                .child(
                    div()
                        .id("overlay-menu")
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(MENU_WIDTH))
                        .p(px(6.))
                        .rounded(px(8.))
                        .bg(paint(PANEL))
                        .border_1()
                        .border_color(paint(BORDER))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
                        .children(rows.into_iter().map(|(_, row)| row)),
                )
                .into_any_element(),
        )
    }
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chrome = window.is_window_hovered() || self.menu.is_some() || self.problem.is_some();
        let menu = self.menu_layer(window, cx);
        let faded = self.faded.then_some(self.look.opacity);
        div()
            .id("overlay")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.drop_files(paths, cx)))
            .size_full()
            .relative()
            .text_color(paint(TEXT))
            .text_sm()
            .child(
                div().size_full().when_some(faded, |board, opacity| board.opacity(opacity)).child(self.board.clone()),
            )
            .when(chrome, |overlay| overlay.child(self.bar(cx)))
            .children(menu)
    }
}

fn menu_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    hint: &'static str,
    ticked: Option<bool>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .h(px(ROW))
        .px(px(8.))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|style| style.bg(paint(HOVER)))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .child(div().w(px(18.)).text_color(paint(ACCENT)).child(if ticked == Some(true) {
                    "\u{2713}"
                } else {
                    ""
                }))
                .child(label.into()),
        )
        .child(div().text_xs().text_color(paint(FAINT)).child(hint))
        .on_click(click)
        .into_any_element()
}

fn separator() -> AnyElement {
    div().my(px(4.)).h(px(1.)).bg(paint(BORDER)).into_any_element()
}
