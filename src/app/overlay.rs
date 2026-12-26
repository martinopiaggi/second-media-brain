mod frame;

use frame::{Drag, Frame};
use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ClickEvent, Context, CursorStyle, ElementId, Entity, ExternalPaths,
    FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Subscription, WeakEntity,
    Window, WindowControlArea, div, prelude::*, px,
};

use super::{
    Gallery,
    board::{Action, Board, BoardEvent, Mode},
    command,
    imports::Destination,
    menu::Confirm,
    prefs::Float,
    system,
    theme::*,
};

const BAR: f32 = 34.0;
const MENU_WIDTH: f32 = 230.0;
const ROW: f32 = 26.0;
const SEPARATOR: f32 = 9.0;
/// Background opacity presets, from solid to just the references.
const OPACITIES: [f32; 5] = [1., 0.75, 0.5, 0.25, 0.];

/// A board in a window of its own that stays above other programs: a reference to work from in another app. The
/// window has no frame; its bar shows while the pointer is over it.
pub struct Overlay {
    gallery: WeakEntity<Gallery>,
    pub(super) board: Entity<Board>,
    title: SharedString,
    look: Float,
    /// Clicks fall through the window to the program below. Never remembered: a board that started so would be hard
    /// to get hold of.
    through: bool,
    frame: Frame,
    drag: Option<Drag>,
    menu: Option<Point<Pixels>>,
    problem: Option<SharedString>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// Opens a floating board where the last one was, or in the middle of the screen.
pub(super) fn show(
    gallery: &WeakEntity<Gallery>,
    board: &Entity<Board>,
    title: &SharedString,
    look: &Float,
    through: bool,
    cx: &mut App,
) -> anyhow::Result<AnyWindowHandle> {
    frame::open(look, cx, |frame, window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            let mut overlay = Overlay {
                gallery: gallery.clone(),
                board: board.clone(),
                title: title.clone(),
                look: look.clone(),
                through,
                frame,
                drag: None,
                menu: None,
                problem: None,
                focus,
                _subscriptions: Overlay::watch(board, window, cx),
            };
            if frame == Frame::Native && overlay.look.on_top {
                overlay.look.on_top = false;
                overlay.pin_native(true, window);
            }
            if let Frame::Layer(bounds) = frame {
                overlay.remember_bounds(bounds);
            }
            // Only a Wayland pin change carries click-through across windows, never a new board.
            if through {
                window.set_input_region(Some(&[]));
            }
            overlay.update_title(window);
            overlay
        })
    })
}

impl Overlay {
    fn watch(board: &Entity<Board>, window: &mut Window, cx: &mut Context<Self>) -> Vec<Subscription> {
        let mut previous = window.bounds();
        let subscriptions = vec![
            cx.subscribe(board, |this, _, event: &BoardEvent, cx| {
                if let BoardEvent::Menu(at) = event {
                    this.menu = Some(*at);
                    cx.notify();
                }
            }),
            cx.observe_window_bounds(window, move |this, window, cx| {
                let current = window.bounds();
                if !matches!(this.frame, Frame::Layer(_))
                    && current.size == previous.size
                    && current.origin != previous.origin
                {
                    let delta = current.origin - previous.origin;
                    this.board.update(cx, |board, cx| board.window_moved(delta, cx));
                }
                previous = current;
                this.bounds_changed(window);
            }),
        ];
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            this.upgrade().is_none_or(|this| this.update(cx, |this, cx| this.can_close(cx)))
        });
        subscriptions
    }

    fn remember_bounds(&mut self, bounds: Bounds<Pixels>) {
        self.look.bounds = Some([
            bounds.origin.x.as_f32(),
            bounds.origin.y.as_f32(),
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
        ]);
    }

    fn pin_native(&mut self, on_top: bool, window: &Window) {
        match system::keep_on_top(window, on_top) {
            Ok(()) => {
                self.look.on_top = on_top;
                self.problem = None;
            }
            Err(err) => self.problem = Some(format!("Couldn't change pin: {err:#}").into()),
        }
    }

    fn toggle_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match self.frame {
            Frame::Native => self.pin_native(!self.look.on_top, window),
            Frame::DesktopMenu => window.show_window_menu(window.mouse_position()),
            Frame::Wayland | Frame::Layer(_) => {
                // A Wayland surface's role can't change. Keep the live board, including its camera and decoded
                // images, and retire the old window only once the new one has opened.
                let mut look = self.look.clone();
                look.on_top = !look.on_top;
                match show(&self.gallery, &self.board, &self.title, &look, self.through, cx) {
                    Ok(next) => {
                        let _ = self.gallery.update(cx, |gallery, _| {
                            if let Some(old) = gallery.floating.iter_mut().find(|old| **old == window.window_handle()) {
                                *old = next;
                            }
                        });
                        window.remove_window();
                    }
                    Err(err) => self.problem = Some(format!("Couldn't change pin: {err:#}").into()),
                }
            }
            #[cfg(test)]
            Frame::Test => self.look.on_top = !self.look.on_top,
        }
        cx.notify();
    }

    fn update_title(&self, window: &mut Window) {
        let through = if self.through { "  (clicks pass through: Ctrl+Shift+T)" } else { "" };
        window.set_window_title(&format!("{} \u{2014} Second Media Brain board{through}", self.title));
    }

    fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.look.opacity = (opacity.clamp(0., 1.) * 100.).round() / 100.;
        cx.notify();
    }

    fn next_opacity(&mut self, cx: &mut Context<Self>) {
        let next = OPACITIES.into_iter().find(|&step| step < self.look.opacity).unwrap_or(1.);
        self.set_opacity(next, cx);
    }

    /// The gallery also calls this to recover a board that can't be clicked.
    pub(super) fn set_through(
        &mut self,
        through: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.menu = None;
        self.drag = None;
        cx.notify();
        if self.through != through {
            self.frame.click_through(window, through)?;
            self.through = through;
            self.update_title(window);
        }
        Ok(())
    }

    fn toggle_through(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let through = !self.through;
        match self.set_through(through, window, cx) {
            Ok(()) => {
                self.problem = None;
                let _ = self.gallery.update(cx, |gallery, cx| gallery.say_through(through, cx));
            }
            Err(err) => self.problem = Some(format!("Couldn't change click-through: {err:#}").into()),
        }
    }

    #[cfg(test)]
    pub(super) fn lets_clicks_through(&self) -> bool {
        self.through
    }

    /// Saves what moved on the board, and how the window was left for the next one. False when the board couldn't be
    /// saved and its changes are only here.
    fn keep(&mut self, cx: &mut Context<Self>) -> bool {
        let look = self.look.clone();
        self.gallery
            .update(cx, |gallery, cx| {
                gallery.remember_float(look, cx);
                gallery.save_board(&self.board, cx)
            })
            .unwrap_or(true)
    }

    pub(super) fn look(&self) -> &Float {
        &self.look
    }

    #[cfg(test)]
    pub(super) fn board_ids(&self, cx: &App) -> Vec<String> {
        self.board.read(cx).ids().to_vec()
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_close(cx) {
            window.remove_window();
        }
    }

    /// Whether closing loses nothing. If it would, the gallery asks whether to discard the changes.
    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        let saved = self.keep(cx);
        if !saved {
            let board = self.board.clone();
            let _ = self.gallery.update(cx, |gallery, cx| gallery.ask(Confirm::DiscardBoards(vec![board]), cx));
        }
        saved
    }

    /// Puts the board back in the gallery's window, as it is now, even with changes that couldn't be saved.
    pub(super) fn dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep(cx);
        let docked = self.gallery.update(cx, |gallery, cx| gallery.dock_board(self.board.clone(), cx)).unwrap_or(true);
        if docked {
            window.remove_window();
        } else {
            self.problem = Some("Couldn't dock: the board in the gallery isn't saved".into());
            cx.notify();
        }
    }

    /// Files dropped on a folder's board go into the folder, and so onto the board.
    pub(super) fn drop_files(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let paths = paths.paths().to_vec();
        self.import_to_folder(cx, |gallery, destination, cx| gallery.import_into(paths, destination, cx));
    }

    /// Ctrl+V: pictures, files and links pasted on a folder's board go into the folder, and so onto the board.
    fn paste(&mut self, cx: &mut Context<Self>) {
        self.import_to_folder(cx, Gallery::paste_into);
    }

    /// Imports into the board's folder. A board of picked items has none, and says where to drop instead.
    fn import_to_folder(
        &mut self,
        cx: &mut Context<Self>,
        import: impl FnOnce(&mut Gallery, Destination, &mut Context<Gallery>),
    ) {
        let folder = self.board.read(cx).folder().map(str::to_string);
        let _ = self.gallery.update(cx, |gallery, cx| match folder {
            Some(folder) => {
                import(gallery, Destination { folder: Some(folder), board: Some(self.board.entity_id()) }, cx)
            }
            None => {
                gallery.status = "Drop or paste on a folder's floating board to add to it".into();
                cx.notify();
            }
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if self.menu.is_none() {
            if let Some(action) = self.board.read(cx).shortcut(event) {
                self.board.update(cx, |board, cx| board.act(action, cx));
                return;
            }
            if self.board.read(cx).is_dragging() {
                return;
            }
        }
        if command(&keystroke.modifiers) {
            match keystroke.key.as_str() {
                "w" => self.close(window, cx),
                "v" => self.paste(cx),
                "t" if keystroke.modifiers.shift && !event.is_held => self.toggle_through(window, cx),
                _ => {}
            }
            return;
        }
        match keystroke.key.as_str() {
            "escape" => self.menu = None,
            "t" if !event.is_held => self.toggle_pin(window, cx),
            "[" => self.set_opacity(self.look.opacity - 0.1, cx),
            "]" => self.set_opacity(self.look.opacity + 0.1, cx),
            _ => return,
        }
        cx.notify();
    }

    /// The window's bar: a handle to move it by, and what can be done with the board.
    fn bar(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let opacity = format!("Background {:.0}%   [ / ]", self.look.opacity * 100.);
        let wide = width >= px(320.);
        let desktop = self.frame == Frame::DesktopMenu;
        let unsaved = self.board.read(cx).save_error().map(|error| format!("Unsaved, see the gallery: {error}").into());
        let problem = unsaved.or_else(|| self.problem.clone());
        let color = if problem.is_some() { DANGER } else { DIM };
        let title = problem.unwrap_or_else(|| self.title.clone());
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
            .bg(paint(PANEL))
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
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event, window, cx| {
                            this.start_drag(None, event, window, cx);
                        }),
                    )
                    .text_xs()
                    .text_color(paint(color))
                    .child(div().truncate().child(title)),
            )
            .when(wide, |bar| {
                bar.child(tool(
                    "overlay-fit",
                    Icon::Fit,
                    "Fit all   Home",
                    false,
                    cx.listener(|this, _, _, cx| this.board.update(cx, Board::refit)),
                ))
            })
            .child(tool(
                "overlay-opacity",
                Icon::Opacity,
                opacity,
                self.look.opacity < 1.,
                cx.listener(|this, _, _, cx| this.next_opacity(cx)),
            ))
            .child(tool(
                "overlay-pin",
                Icon::Pin,
                if desktop {
                    "Window menu"
                } else if self.look.on_top {
                    "Unpin   T"
                } else {
                    "Keep on top   T"
                },
                !desktop && self.look.on_top,
                cx.listener(|this, _, window, cx| this.toggle_pin(window, cx)),
            ))
            .child(tool(
                "overlay-dock",
                Icon::Dock,
                "Dock in gallery",
                false,
                cx.listener(|this, _, window, cx| this.dock(window, cx)),
            ))
            .child(tool(
                "overlay-close",
                Icon::Close,
                "Close board   Ctrl+W",
                false,
                cx.listener(|this, _, window, cx| this.close(window, cx)),
            ))
    }

    fn menu_layer(&self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.menu? - bounds.origin;
        let mode = self.board.read(cx).mode();
        let mut rows: Vec<(f32, AnyElement)> = vec![
            (
                ROW,
                menu_row(
                    "overlay-menu-frame",
                    "Frame selection",
                    "F",
                    None,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        this.board.update(cx, |board, cx| board.act(Action::Frame, cx));
                        cx.notify();
                    }),
                ),
            ),
            (
                ROW,
                menu_row(
                    "overlay-menu-fit",
                    "Fit all",
                    "Home",
                    None,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        this.board.update(cx, |board, cx| board.refit(cx));
                        cx.notify();
                    }),
                ),
            ),
            (SEPARATOR, separator()),
        ];
        for (index, choice) in Mode::ALL.into_iter().enumerate() {
            let pick = cx.listener(move |this, _, _, cx| {
                this.menu = None;
                this.board.update(cx, |board, cx| board.set_mode(choice, cx));
                cx.notify();
            });
            rows.push((ROW, menu_row(("overlay-menu-mode", index), choice.label(), "", Some(choice == mode), pick)));
        }
        rows.push((SEPARATOR, separator()));
        for (index, step) in OPACITIES.into_iter().enumerate() {
            let on = (self.look.opacity - step).abs() < 0.01;
            let pick = cx.listener(move |this, _, _, cx| {
                this.menu = None;
                this.set_opacity(step, cx);
            });
            let label = format!("Background {:.0}%", step * 100.);
            rows.push((ROW, menu_row(("overlay-menu-opacity", index), label, "", Some(on), pick)));
        }
        let pin = cx.listener(|this, _, window, cx| this.toggle_pin(window, cx));
        let desktop = self.frame == Frame::DesktopMenu;
        rows.push((
            ROW,
            menu_row(
                "overlay-menu-pin",
                if desktop { "Window menu…" } else { "Keep on top" },
                "T",
                (!desktop).then_some(self.look.on_top),
                pin,
            ),
        ));
        let through = cx.listener(|this, _, window, cx| this.toggle_through(window, cx));
        rows.push((
            ROW,
            menu_row("overlay-menu-through", "Click-through", "Ctrl+Shift+T", Some(self.through), through),
        ));
        rows.push((SEPARATOR, separator()));
        let dock = cx.listener(|this, _, window, cx| this.dock(window, cx));
        rows.push((ROW, menu_row("overlay-menu-dock", "Back to Second Media Brain", "", None, dock)));
        let close = cx.listener(|this, _, window, cx| this.close(window, cx));
        rows.push((ROW, menu_row("overlay-menu-close", "Close", "Ctrl+W", None, close)));

        let board = self.board.read(cx);
        let mut actions = Vec::new();
        if board.has_selection(cx) {
            actions.push(("overlay-remove", "Remove from board", "Del", Action::Remove));
            actions.push(("overlay-trash", "Move to trash", "Shift+Del", Action::Trash));
        }
        if board.has_removed() {
            actions.push(("overlay-show", "Show removed items", "", Action::ShowRemoved));
        }
        if !actions.is_empty() {
            rows.insert(0, (SEPARATOR, separator()));
            for (id, label, hint, action) in actions.into_iter().rev() {
                let run = cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.board.update(cx, |board, cx| board.act(action, cx));
                    cx.notify();
                });
                rows.insert(0, (ROW, menu_row(id, label, hint, None, run)));
            }
        }
        let height = rows.iter().map(|(height, _)| height).sum::<f32>() + 12.;
        let viewport = bounds.size;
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
                        .max_h(viewport.height - px(8.))
                        .overflow_y_scroll()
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
        let unsaved = self.board.read(cx).save_error().is_some();
        let chrome =
            !self.through && (window.is_window_hovered() || self.menu.is_some() || self.drag.is_some() || unsaved);
        let bounds = self.frame.bounds(window);
        self.board.update(cx, |board, _| board.set_window_stage(bounds, chrome));
        let menu = self.menu_layer(bounds, cx);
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
                div()
                    .absolute()
                    .left(bounds.origin.x)
                    .top(bounds.origin.y)
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    // Only the canvas contributes variable alpha. Never fade a parent of the images.
                    .bg(fade(STAGE, self.look.opacity))
                    .child(self.board.clone())
                    .when(chrome, |overlay| {
                        overlay
                            .child(div().absolute().top_0().left_0().size_full().border_1().border_color(paint(BORDER)))
                            .child(self.bar(bounds.size.width, cx))
                    })
                    .when(cfg!(any(target_os = "linux", target_os = "freebsd")), |overlay| {
                        overlay.children(self.edges(cx))
                    })
                    .children(menu),
            )
            .children(self.drag_layer(cx))
    }
}

fn menu_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    hint: &'static str,
    ticked: Option<bool>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let label = label.into();
    div()
        .id(id)
        .debug_selector({
            let label = label.clone();
            move || format!("overlay-{label}")
        })
        .when(label == "Move to trash", |row| row.text_color(paint(DANGER)))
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
                .child(label),
        )
        .child(div().text_xs().text_color(paint(FAINT)).child(hint))
        .on_click(click)
        .into_any_element()
}

fn separator() -> AnyElement {
    div().my(px(4.)).h(px(1.)).bg(paint(BORDER)).into_any_element()
}
