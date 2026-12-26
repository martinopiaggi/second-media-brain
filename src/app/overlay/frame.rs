//! A floating board's window. On Windows and X11 pinning changes the stacking of an ordinary window.
//! Wayland doesn't allow that: to pin, put the same board on a top layer, with input restricted to the
//! board's rectangle. Moving and resizing that rectangle doesn't move anything else on the desktop.

use gpui::{
    AnyWindowHandle, App, Bounds, Context, CursorStyle, Entity, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ResizeEdge, Size, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, div, point, prelude::*, px, size,
};

use super::{Float, Overlay, system};

const APP_ID: &str = "second-media-brain-board";

fn minimum() -> Size<Pixels> {
    size(px(240.), px(180.))
}

#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) enum Frame {
    Native,
    Wayland,
    Layer(Bounds<Pixels>),
    /// No layer shell (e.g. GNOME): leave stacking to the compositor's window menu.
    DesktopMenu,
    #[cfg(test)]
    Test,
}

pub(super) fn open(
    look: &Float,
    cx: &mut App,
    build: impl Fn(Frame, &mut Window, &mut App) -> Entity<Overlay>,
) -> anyhow::Result<AnyWindowHandle> {
    let saved = look.bounds.map(|[x, y, w, h]| Bounds::new(point(px(x), px(y)), size(px(w), px(h)).max(&minimum())));
    let bounds = saved
        .filter(|bounds| cx.displays().iter().any(|display| display.bounds().intersects(bounds)))
        .unwrap_or_else(|| Bounds::centered(None, size(px(560.), px(420.)), cx));
    let options = || WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // GPUI only requests AppKit's resizable style when a titlebar is configured.
        titlebar: cfg!(target_os = "macos")
            .then_some(gpui::TitlebarOptions { appears_transparent: true, ..Default::default() }),
        app_owns_titlebar_drag: cfg!(target_os = "macos"),
        window_decorations: Some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Transparent,
        window_min_size: Some(minimum()),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    #[cfg(test)]
    if cx.compositor_name().is_empty() {
        return Ok(cx.open_window(options(), |window, cx| build(Frame::Test, window, cx))?.into());
    }
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "Wayland" {
        use gpui::{
            WindowKind,
            layer_shell::{Anchor, Layer, LayerShellNotSupportedError, LayerShellOptions},
        };
        let mut frame = Frame::Wayland;
        if look.on_top {
            let display = cx.active_display().or_else(|| cx.displays().into_iter().next());
            let display_id = display.map(|display| display.id());
            let screen = Bounds::new(Point::default(), Bounds::maximized(display_id, cx).size);
            let area = saved.unwrap_or_else(|| Bounds::centered_at(screen.center(), bounds.size));
            let layer = WindowOptions {
                display_id,
                window_bounds: Some(WindowBounds::Windowed(screen)),
                kind: WindowKind::LayerShell(LayerShellOptions {
                    namespace: APP_ID.into(),
                    layer: Layer::Top,
                    anchor: Anchor::TOP | Anchor::LEFT,
                    exclusive_zone: Some(px(-1.)),
                    ..Default::default()
                }),
                ..options()
            };
            match cx.open_window(layer, |window, cx| {
                let area = fit(area, window.viewport_size());
                window.set_input_region(Some(&[area]));
                build(Frame::Layer(area), window, cx)
            }) {
                Ok(handle) => return Ok(handle.into()),
                Err(err) if err.is::<LayerShellNotSupportedError>() => frame = Frame::DesktopMenu,
                Err(err) => return Err(err),
            }
        }
        return Ok(cx.open_window(options(), |window, cx| build(frame, window, cx))?.into());
    }
    Ok(cx
        .open_window(options(), |window, cx| {
            #[cfg(target_os = "macos")]
            window.set_native_titlebar_visibility(false);
            build(Frame::Native, window, cx)
        })?
        .into())
}

impl Frame {
    pub(super) fn bounds(self, window: &Window) -> Bounds<Pixels> {
        match self {
            Self::Layer(area) => area,
            _ => Bounds::new(Point::default(), window.viewport_size()),
        }
    }

    pub(super) fn click_through(self, window: &Window, through: bool) -> anyhow::Result<()> {
        match self {
            Self::Native => return system::click_through(window, through),
            Self::Layer(area) => window.set_input_region(Some(if through { &[] } else { std::slice::from_ref(&area) })),
            Self::Wayland | Self::DesktopMenu => window.set_input_region(through.then_some(&[])),
            #[cfg(test)]
            Self::Test => {}
        }
        Ok(())
    }
}

fn fit(bounds: Bounds<Pixels>, screen: Size<Pixels>) -> Bounds<Pixels> {
    let size = bounds.size.max(&minimum()).min(&screen);
    let end = point(screen.width - size.width, screen.height - size.height);
    Bounds::new(bounds.origin.clamp(&Point::default(), &end), size)
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    start: Point<Pixels>,
    area: Bounds<Pixels>,
    edge: Option<ResizeEdge>,
}

impl Drag {
    fn bounds(self, at: Point<Pixels>, screen: Size<Pixels>) -> Bounds<Pixels> {
        use ResizeEdge::*;
        let delta = at - self.start;
        let Some(edge) = self.edge else { return fit(self.area + delta, screen) };
        let min = minimum().min(&screen);
        let (mut a, mut b) = (self.area.origin, self.area.bottom_right());
        if matches!(edge, Left | TopLeft | BottomLeft) {
            a.x = (a.x + delta.x).clamp(px(0.), b.x - min.width);
        } else if matches!(edge, Right | TopRight | BottomRight) {
            b.x = (b.x + delta.x).clamp(a.x + min.width, screen.width);
        }
        if matches!(edge, Top | TopLeft | TopRight) {
            a.y = (a.y + delta.y).clamp(px(0.), b.y - min.height);
        } else if matches!(edge, Bottom | BottomLeft | BottomRight) {
            b.y = (b.y + delta.y).clamp(a.y + min.height, screen.height);
        }
        Bounds::from_corners(a, b)
    }
}

impl Overlay {
    pub(super) fn bounds_changed(&mut self, window: &Window) {
        if let Frame::Layer(area) = self.frame {
            let visible = fit(area, window.viewport_size());
            if area != visible {
                self.drag = None;
                self.set_area(visible, window);
            }
        } else if let WindowBounds::Windowed(bounds) = window.window_bounds() {
            self.remember_bounds(bounds);
        }
    }

    fn set_area(&mut self, area: Bounds<Pixels>, window: &Window) {
        self.frame = Frame::Layer(area);
        self.remember_bounds(area);
        if !self.through {
            window.set_input_region(Some(&[area]));
        }
    }

    pub(super) fn start_drag(
        &mut self,
        edge: Option<ResizeEdge>,
        event: &MouseDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Frame::Layer(area) = self.frame {
            self.drag = Some(Drag { start: event.position, area, edge });
            cx.notify();
        } else if let Some(edge) = edge {
            window.start_window_resize(edge);
        } else {
            window.start_window_move();
        }
    }

    /// Wayland grants the surface a pointer grab until release. Track it even outside the old board rectangle.
    pub(super) fn drag_layer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let drag = self.drag?;
        let finish = |this: &mut Self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
            this.drag = None;
            cx.notify();
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .cursor(drag.edge.map_or(CursorStyle::ClosedHand, cursor))
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        let area = drag.bounds(event.position, window.viewport_size());
                        if drag.edge.is_none()
                            && let Frame::Layer(previous) = this.frame
                        {
                            let delta = area.origin - previous.origin;
                            this.board.update(cx, |board, cx| board.window_moved(delta, cx));
                        }
                        this.set_area(area, window);
                    } else {
                        this.drag = None;
                    }
                    cx.notify();
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(finish))
                .on_mouse_up_out(MouseButton::Left, cx.listener(finish)),
        )
    }

    /// Windows hit-tests its own frame. With client decorations on Linux we supply the eight resize targets.
    pub(super) fn edges(&self, cx: &mut Context<Self>) -> [gpui::Div; 8] {
        use ResizeEdge::*;
        [Top, Bottom, Left, Right, TopLeft, TopRight, BottomLeft, BottomRight].map(|edge| {
            let hit = div().absolute().occlude().cursor(cursor(edge)).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| this.start_drag(Some(edge), event, window, cx)),
            );
            let e = px(5.);
            match edge {
                Top => hit.top_0().left_0().w_full().h(e),
                Bottom => hit.bottom_0().left_0().w_full().h(e),
                Left => hit.top_0().left_0().h_full().w(e),
                Right => hit.top_0().right_0().h_full().w(e),
                TopLeft => hit.top_0().left_0().size(e),
                TopRight => hit.top_0().right_0().size(e),
                BottomLeft => hit.bottom_0().left_0().size(e),
                BottomRight => hit.bottom_0().right_0().size(e),
            }
        })
    }
}

fn cursor(edge: ResizeEdge) -> CursorStyle {
    use ResizeEdge::*;
    match edge {
        Top | Bottom => CursorStyle::ResizeUpDown,
        Left | Right => CursorStyle::ResizeLeftRight,
        TopLeft | BottomRight => CursorStyle::ResizeUpLeftDownRight,
        TopRight | BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_drag_keeps_the_handle_on_screen_and_the_opposite_corner_fixed() {
        let screen = size(px(1200.), px(800.));
        let area = Bounds::new(point(px(300.), px(100.)), size(px(560.), px(420.)));
        let drag = Drag { start: area.origin, area, edge: None };
        let moved = drag.bounds(point(px(1000.), px(-100.)), screen);
        assert_eq!(moved.origin, point(px(640.), px(0.)));
        assert_eq!(moved.size, area.size);

        let resize = Drag { edge: Some(ResizeEdge::TopLeft), ..drag };
        let shrunk = resize.bounds(area.bottom_right(), screen);
        assert_eq!(shrunk.size, minimum());
        assert_eq!(shrunk.bottom_right(), area.bottom_right());
    }
}
