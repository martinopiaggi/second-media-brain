//! Shared by the docked board and the floating board's hover chrome.
use gpui::{Context, Div, IntoElement, canvas, div, fill, point, prelude::*, px, size};

use super::{Action, Board, Tool, interaction::GRID};
use crate::app::theme::*;

impl Board {
    /// A world-space grid, not a texture stuck to the screen. Skip subdivisions as the camera pulls back.
    pub(super) fn grid(&self, x: f64, y: f64, scale: f64) -> impl IntoElement + use<> {
        let mut step = GRID * scale;
        while step < 12. {
            step *= 2.;
        }
        let snap = self.snap;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                for (offset, vertical) in [(x, true), (y, false)] {
                    let extent = if vertical { bounds.size.width } else { bounds.size.height };
                    // Only the phase within a four-line repeat matters, even very far from the origin.
                    let offset = offset.rem_euclid(4. * step);
                    let first = (-offset / step).ceil() as i64;
                    for i in 0..=(extent.as_f32() as f64 / step).ceil() as i64 {
                        let n = first + i;
                        let at = px((offset + n as f64 * step).round() as f32);
                        if at >= extent {
                            break;
                        }
                        let line = if vertical {
                            gpui::Bounds::new(bounds.origin + point(at, px(0.)), size(px(1.), bounds.size.height))
                        } else {
                            gpui::Bounds::new(bounds.origin + point(px(0.), at), size(bounds.size.width, px(1.)))
                        };
                        let alpha = if n % 4 == 0 { 0.06 } else { 0.026 };
                        window.paint_quad(fill(line, fade(TEXT, if snap { alpha * 1.8 } else { alpha })));
                    }
                }
            },
        )
        .absolute()
        .size_full()
    }

    pub(super) fn palette(&self, width: f32, scale: f64, cx: &Context<Self>) -> Div {
        let available = |redo| {
            super::read(&self.gallery, cx).is_some_and(|g| g.history.available(redo, cx.entity_id(), self.version))
        };
        let action = |id: &'static str, icon, help: &'static str, on, action| {
            tool(id, icon, help, on, cx.listener(move |board, _, _, cx| board.act(action, cx)))
                .debug_selector(move || id.into())
        };
        let divider = || div().mx(px(4.)).h(px(18.)).w(px(1.)).bg(paint(EDGE));
        let choices = [
            ("board-select", Icon::Pointer, "Select & move   V   ·   Drag empty space to select", Tool::Select),
            ("board-box", Icon::Marquee, "Marquee   M   ·   Shift adds, Ctrl subtracts", Tool::Marquee),
            ("board-hand", Icon::Hand, "Hand   H   ·   Right-drag with any tool", Tool::Hand),
            ("board-zoom", Icon::Zoom, "Zoom   Z   ·   Click, Alt-click out or drag a region", Tool::Zoom),
        ];
        let strip = div()
            .id("board-tools")
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(5.))
            .corner(14.)
            .border_1()
            .border_color(paint(EDGE))
            .bg(paint(FLOAT))
            .shadow_lg()
            .occlude()
            .on_any_mouse_down(cx.listener(|board, _, window, cx| {
                board.take_focus(window, cx);
                cx.stop_propagation();
            }))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(
                choices
                    .into_iter()
                    .map(|(id, icon, label, tool)| action(id, icon, label, self.tool == tool, Action::Pick(tool))),
            )
            .child(divider())
            .child(action(
                "board-snap",
                Icon::Magnet,
                "Snap to grid   G   ·   Alt-drag to bypass",
                self.snap,
                Action::Snap,
            ))
            .child(action("board-frame", Icon::Frame, "Frame selection   F   ·   Fit all   Home", false, Action::Frame))
            .when(width >= 330., |bar| {
                bar.child(divider())
                    .child(
                        action("board-undo", Icon::Undo, "Undo   Ctrl+Z", false, Action::Undo)
                            .when(!available(false), |b| b.opacity(0.35).cursor_default()),
                    )
                    .child(
                        action("board-redo", Icon::Redo, "Redo   Ctrl+Shift+Z", false, Action::Redo)
                            .when(!available(true), |b| b.opacity(0.35).cursor_default()),
                    )
            })
            .when(width >= 470., |bar| {
                bar.child(divider())
                    .child(action("board-out", Icon::Minus, "Zoom out   −", false, Action::Zoom(1. / 1.2)))
                    .child(
                        div()
                            .id("board-scale")
                            .h(px(32.))
                            .w(px(47.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .corner(8.)
                            .text_xs()
                            .text_color(paint(ROW))
                            .cursor_pointer()
                            .hover(|s| s.bg(paint(HOVER)))
                            .child(format!("{:.0}%", scale * 100.))
                            .tooltip(hint("Actual size   Ctrl+0"))
                            .on_click(cx.listener(|this, _, _, cx| this.act(Action::ActualSize, cx))),
                    )
                    .child(action("board-in", Icon::Plus, "Zoom in   +", false, Action::Zoom(1.2)))
            });
        div().absolute().bottom(px(12.)).left_0().right_0().flex().justify_center().child(strip)
    }
}
