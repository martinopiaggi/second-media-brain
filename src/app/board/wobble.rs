//! Screen-space only: hit testing, snapping, undo and the saved layout use the original rectangles.
use std::{sync::Arc, time::Instant};

use gpui::{
    Bounds, Context, IntoElement, ObjectFit, Pixels, Point, RenderImage, Window, canvas, fill, outline, point,
    prelude::*, px,
};
use image::{ImageBuffer, Rgba, imageops::sample_bilinear};
use rayon::prelude::*;
use second_media_brain::decode::Bgra;

use super::{ACCENT, Board, RAISED, paint, read, to_image};

type Vector = Point<f32>;

#[derive(Clone, Copy, Default)]
struct Node {
    offset: Vector,
    velocity: Vector,
    pin: f32,
}

pub(super) struct Wobble {
    nodes: [[Node; 4]; 4],
    time: Instant,
    sheet: Bounds<Pixels>,
    grip: Vector,
    whole_window: bool,
}

impl Wobble {
    fn new(sheet: Bounds<Pixels>, grab: Option<Point<Pixels>>, now: Instant) -> Self {
        let grip = grab.map_or(point(0.5, 0.), |p| {
            let at = p - sheet.origin;
            point(at.x / sheet.size.width, at.y / sheet.size.height)
        });
        let mut nodes = [[Node::default(); 4]; 4];
        for (y, row) in nodes.iter_mut().enumerate() {
            for (x, node) in row.iter_mut().enumerate() {
                let d = point(x as f32 / 3., y as f32 / 3.) - grip;
                node.pin = (-10. * (d.x * d.x + d.y * d.y)).exp();
            }
        }
        Self { nodes, time: now, sheet, grip, whole_window: grab.is_none() }
    }

    fn drag(&mut self, delta: Vector) {
        for node in self.nodes.iter_mut().flatten() {
            node.offset -= delta * (1. - node.pin);
        }
    }

    fn advance(&mut self, now: Instant) {
        let elapsed = now.duration_since(self.time).as_secs_f32();
        self.time = now;
        if elapsed > 0.8 {
            for node in self.nodes.iter_mut().flatten() {
                node.offset = Vector::default();
                node.velocity = Vector::default();
            }
            return;
        }
        let steps = (elapsed * 300.).ceil() as usize;
        let dt = elapsed / steps.max(1) as f32;
        for _ in 0..steps {
            let prev = self.nodes;
            for (y, row) in self.nodes.iter_mut().enumerate() {
                for (x, node) in row.iter_mut().enumerate() {
                    let mut force = -node.offset * (245. + 2600. * node.pin) - node.velocity * 16.;
                    for other in [
                        prev[y][x.saturating_sub(1)],
                        prev[y][(x + 1).min(3)],
                        prev[y.saturating_sub(1)][x],
                        prev[(y + 1).min(3)][x],
                    ] {
                        force += (other.offset - node.offset) * 585. + (other.velocity - node.velocity) * 3.;
                    }
                    node.velocity += force * dt;
                    node.offset += node.velocity * dt;
                }
            }
        }
    }

    fn resting(&self) -> bool {
        self.nodes
            .iter()
            .flatten()
            .all(|n| n.offset.x.abs().max(n.offset.y.abs()) < 0.15 && n.velocity.x.abs().max(n.velocity.y.abs()) < 3.)
    }

    // One surface for the selection, not a separate wave repeated on every picture.
    pub(super) fn surface(&self) -> Surface {
        let mut surface = Surface {
            points: self.nodes.map(|row| row.map(|n| n.offset)),
            sheet: self.sheet,
            whole_window: self.whole_window,
            pad: 0.,
        };
        let anchor = surface.at(self.grip);
        let mut peak = 0_f32;
        for v in surface.points.iter_mut().flatten() {
            *v -= anchor;
            peak = peak.max(v.x.hypot(v.y));
        }
        let s = self.sheet.size;
        let limit = (s.width.min(s.height).as_f32() * 0.19).clamp(0.1, 64.);
        let scale = limit / limit.hypot(peak);
        for v in surface.points.iter_mut().flatten() {
            *v *= scale;
            surface.pad = surface.pad.max(v.x.abs()).max(v.y.abs());
        }
        surface
    }
}

pub(super) struct Surface {
    points: [[Vector; 4]; 4],
    sheet: Bounds<Pixels>,
    pub(super) whole_window: bool,
    pad: f32,
}

impl Surface {
    fn row(&self, y: f32) -> [Vector; 4] {
        std::array::from_fn(|i| cubic(self.points.map(|row| row[i]), y))
    }

    fn at(&self, p: Vector) -> Vector {
        cubic(self.row(p.y), p.x)
    }

    pub(super) fn picture(
        &self,
        rect: Bounds<Pixels>,
        image: &Arc<RenderImage>,
        selected: bool,
        count: usize,
        window: &Window,
        keep: &mut Vec<Arc<RenderImage>>,
    ) -> Option<impl IntoElement + use<>> {
        let sheet = self.sheet;
        let local = rect.origin - sheet.origin;
        let (w, h) = (rect.size.width.as_f32(), rect.size.height.as_f32());
        let (sw, sh) = (sheet.size.width.as_f32(), sheet.size.height.as_f32());
        if self.pad < 0.18 || w < 1. || h < 1. || sw < 1. || sh < 1. {
            return None;
        }
        let pos = |x, y| point((local.x.as_f32() + x) / sw, (local.y.as_f32() + y) / sh);

        // GPUI only draws rectangular sprites. Bound the total texture work during a drag.
        let margin = self.pad.ceil() + 1.;
        let (pw, ph) = (w + 2. * margin, h + 2. * margin);
        let scale = window.scale_factor().min((1_200_000. / (pw * ph * count.max(1) as f32)).sqrt());
        let warp = count <= 12 && scale >= 0.5 && pw.max(ph) * scale <= 4096.;
        let (sprite, shift, padding) = if warp {
            let (width, height) = ((pw * scale).ceil() as u32, (ph * scale).ceil() as u32);
            let size = image.size(0);
            let src =
                ImageBuffer::<Rgba<u8>, _>::from_raw(size.width.0 as u32, size.height.0 as u32, image.as_bytes(0)?)?;
            let fit = ObjectFit::Cover.get_bounds(rect, size);
            let crop = rect.origin - fit.origin;
            let accent = paint(ACCENT).to_rgb();
            let rim = [(accent.b * 255.) as u8, (accent.g * 255.) as u8, (accent.r * 255.) as u8, 255];
            let mut pixels = vec![0; (width * height * 4) as usize];
            pixels.par_chunks_mut(width as usize * 4).with_min_len(16).enumerate().for_each(|(j, row)| {
                let y = (j as f32 + 0.5) * ph / height as f32 - margin;
                let curve = self.row(pos(0., y).y);
                for (i, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let x = (i as f32 + 0.5) * pw / width as f32 - margin;
                    let shift = cubic(curve, pos(x, y).x);
                    let (u, v) = (x - shift.x, y - shift.y);
                    let edge = u.min(w - u).min(v.min(h - v));
                    let alpha = (edge * scale + 0.5).clamp(0., 1.);
                    if alpha <= 0. {
                        continue;
                    }
                    let color = if selected && edge < 2. - 0.5 / scale {
                        rim
                    } else {
                        let tx = (u.clamp(0., w) + crop.x.as_f32()) / fit.size.width.as_f32();
                        let ty = (v.clamp(0., h) + crop.y.as_f32()) / fit.size.height.as_f32();
                        let mut color = sample_bilinear(&src, tx, ty).unwrap_or(Rgba([0; 4])).0;
                        if selected && edge < 2. + 0.5 / scale {
                            let weight = ((2. - edge) * scale + 0.5).clamp(0., 1.);
                            for (c, border) in color.iter_mut().zip(rim) {
                                *c = (border as f32 * weight + *c as f32 * (1. - weight)) as u8;
                            }
                        }
                        color
                    };
                    pixel.copy_from_slice(&color);
                    pixel[3] = (color[3] as f32 * alpha) as u8;
                }
            });
            let sprite = to_image(Bgra { width, height, pixels })?;
            keep.push(sprite.clone());
            (sprite, Point::default(), px(margin))
        } else {
            let shift = self.at(pos(w * 0.5, h * 0.5));
            (image.clone(), shift.map(px), px(0.))
        };
        Some(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let card = bounds.dilate(padding) + shift;
                    let fit = if warp {
                        card
                    } else {
                        window.paint_quad(fill(card, paint(RAISED)));
                        ObjectFit::Cover.get_bounds(card, sprite.size(0))
                    };
                    let _ = window.paint_image(card, fit, Default::default(), sprite, 0, false);
                    if selected && !warp {
                        window.paint_quad(outline(card, paint(ACCENT), Default::default()).border_widths(px(2.)));
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

fn cubic([a, b, c, d]: [Vector; 4], t: f32) -> Vector {
    let t = t.clamp(0., 1.);
    let s = 1. - t;
    a * (s * s * s) + b * (3. * s * s * t) + c * (3. * s * t * t) + d * (t * t * t)
}

impl Board {
    pub(super) fn pull(&mut self, delta: Point<Pixels>, grab: Option<Point<Pixels>>, cx: &Context<Self>) {
        if delta == Point::default() || !read(&self.gallery, cx).is_some_and(|g| g.prefs.wobbly_windows) {
            return;
        }
        let now = Instant::now();
        if let Some(spring) = &mut self.wobble
            && spring.whole_window == grab.is_none()
        {
            spring.advance(now);
            if grab.is_some() {
                spring.sheet.origin += delta;
            }
        } else {
            let sheet = if grab.is_some() {
                let (Some(view), Some(selection)) = (self.view, self.preview_selection()) else { return };
                let Some(rect) = self
                    .ids
                    .iter()
                    .zip(self.display_boxes())
                    .filter(|(id, _)| selection.contains(*id))
                    .map(|(_, spot)| super::screen_bounds(spot, view))
                    .reduce(|a, b| a.union(&b))
                else {
                    return;
                };
                rect
            } else {
                Bounds::new(Point::default(), self.stage.size)
            };
            self.wobble = Some(Wobble::new(sheet, grab, now));
        }
        if let Some(spring) = &mut self.wobble {
            spring.drag(delta.map(|d| d.as_f32()));
        }
    }

    pub(in crate::app) fn window_moved(&mut self, delta: Point<Pixels>, cx: &mut Context<Self>) {
        self.pull(delta, None, cx);
        if self.wobble.is_some() {
            cx.notify();
        }
    }

    pub(super) fn advance_wobble(&mut self, enabled: bool, window: &mut Window) {
        // Keep the preceding frame alive until the compositor has consumed it.
        self.warped.swap(0, 1);
        for sprite in self.warped[0].drain(..) {
            let _ = window.drop_image(sprite);
        }
        let Some(spring) = &mut self.wobble else { return };
        spring.advance(Instant::now());
        if !enabled || spring.resting() {
            self.wobble = None;
        } else {
            window.request_animation_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn cloth() -> Wobble {
        let sheet = Bounds::new(Point::default(), gpui::size(px(300.), px(200.)));
        Wobble::new(sheet, Some(point(px(64.), px(40.))), Instant::now())
    }

    #[test]
    fn drag_pins_the_grab_and_bends_both_axes_without_switching_direction() {
        let mut w = cloth();
        w.drag(point(32., -30.));
        let surface = w.surface();
        let anchor = surface.at(w.grip);
        assert!(anchor.x.abs().max(anchor.y.abs()) < 0.001);
        let corner = surface.at(point(1., 1.));
        assert!(corner.x < -5. && corner.y > 5.);
        w.drag(point(-4., -5.));
        let next = w.surface().at(point(1., 1.));
        assert!(next.x > corner.x && next.y > corner.y);
    }

    #[test]
    fn motion_travels_through_the_sheet_overshoots_and_stops() {
        let mut w = cloth();
        let start = w.time;
        w.drag(point(45., 0.));
        w.advance(start + Duration::from_millis(50));
        assert!(w.nodes[3][3].offset.x < w.nodes[1][1].offset.x);
        w.advance(start + Duration::from_millis(175));
        assert!(w.surface().at(point(1., 1.)).x > 0.);
        w.advance(start + Duration::from_millis(760));
        assert!(w.resting());
    }

    #[test]
    fn frames_can_be_skipped_and_large_jumps_stay_bounded() {
        let mut w = cloth();
        let mut fast = cloth();
        w.drag(point(3000., -2200.));
        fast.drag(point(3000., -2200.));
        let start = fast.time;
        for i in 1..=12 {
            fast.advance(start + Duration::from_millis(i * 10));
        }
        w.advance(w.time + Duration::from_millis(120));
        let p = w.surface().at(point(1., 1.));
        assert!(p.x.hypot(p.y) <= 38.01);
        let diff = fast.surface().at(point(1., 1.)) - p;
        assert!(diff.x.hypot(diff.y) < 0.5);
    }
}
