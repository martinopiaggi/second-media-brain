//! Elastic drag feedback. All distances here are in screen pixels: the camera, hit targets, snapping,
//! history and the saved board continue to use the exact, undeformed rectangles.
use std::{sync::Arc, time::Instant};

use gpui::{
    Bounds, ContentMask, Context, IntoElement, ObjectFit, Pixels, Point, RenderImage, Window, canvas, fill, outline,
    point, prelude::*, px, size,
};

use super::Board;
use crate::app::{read, theme::*};

#[derive(Default)]
struct Spring {
    offset: f32,
    speed: f32,
}

impl Spring {
    // Exact damped spring solution. Pointer events and display frames need not have the same frequency.
    fn advance(&mut self, seconds: f32) {
        let decay = 12.;
        let frequency = 21.;
        let (sin, cos) = (frequency * seconds).sin_cos();
        let damping = (-decay * seconds).exp();
        let x = self.offset;
        let v = self.speed;
        self.offset = damping * (x * cos + (v + decay * x) * sin / frequency);
        self.speed = damping * (v * cos - (decay * v + (frequency * frequency + decay * decay) * x) * sin / frequency);
    }

    fn pull(&mut self, delta: f32) {
        self.offset = (self.offset - 0.85 * delta).clamp(-56., 56.);
    }

    fn resting(&self) -> bool {
        self.offset.abs() < 0.2 && self.speed.abs() < 4.
    }
}

pub(super) struct Wobble {
    x: Spring,
    y: Spring,
    time: Instant,
    grip: (f32, f32),
    vertical: bool,
    whole_window: bool,
}

impl Wobble {
    fn advance(&mut self, now: Instant) {
        let seconds = now.duration_since(self.time).as_secs_f32();
        self.time = now;
        self.x.advance(seconds);
        self.y.advance(seconds);
    }
}

impl Board {
    pub(super) fn pull(&mut self, delta: (f32, f32), grip: (f32, f32), whole_window: bool, cx: &Context<Self>) {
        if delta == (0., 0.) || !read(&self.gallery, cx).is_some_and(|g| g.prefs.wobbly_windows) {
            return;
        }
        let now = Instant::now();
        let spring = self.wobble.get_or_insert_with(|| Wobble {
            x: Spring::default(),
            y: Spring::default(),
            time: now,
            grip,
            vertical: false,
            whole_window,
        });
        spring.advance(now);
        spring.x.pull(delta.0);
        spring.y.pull(delta.1);
        // Hysteresis keeps a diagonal drag from alternating between horizontal and vertical bends.
        let (x, y) = (spring.x.offset.abs(), spring.y.offset.abs());
        spring.vertical = if spring.vertical { x < y * 1.35 } else { y > x * 1.35 };
        spring.grip = grip;
        spring.whole_window = whole_window;
    }

    /// Wayland layer windows have an app-managed position. Native windows may also report position changes.
    pub(in crate::app) fn window_moved(&mut self, delta: Point<Pixels>, cx: &mut Context<Self>) {
        self.pull((delta.x.as_f32(), delta.y.as_f32()), (0.5, 0.), true, cx);
        if self.wobble.is_some() {
            cx.notify();
        }
    }

    pub(super) fn advance_wobble(&mut self, enabled: bool, window: &Window) {
        let Some(spring) = &mut self.wobble else { return };
        spring.advance(Instant::now());
        if !enabled || (spring.x.resting() && spring.y.resting()) {
            self.wobble = None;
        } else {
            window.request_animation_frame();
        }
    }
}

/// The dominant motion bends the sides of a card. Paint adjacent clipped bands of the same GPUI texture,
/// not a CPU copy of the image. Smaller groups get finer bands. The grabbed point never slips away.
#[derive(Clone, Copy)]
pub(super) struct Bend {
    vertical: bool,
    pull: f32,
    grip: f32,
    across: f32,
    stretch: f32,
    bands: usize,
}

impl Wobble {
    pub(super) fn bend(&self, selected: bool, count: usize) -> Option<Bend> {
        if !self.whole_window && !selected {
            return None;
        }
        let (x, y) = (self.x.offset, self.y.offset);
        let vertical = self.vertical;
        let (pull, side, grip, across) =
            if vertical { (y, x, self.grip.1, self.grip.0) } else { (x, y, self.grip.0, self.grip.1) };
        if pull.abs() < 0.25 {
            return None;
        }
        Some(Bend {
            vertical,
            pull,
            grip,
            across,
            stretch: side * (1. - 2. * across) * 0.55,
            bands: (1024 / count.max(1)).clamp(4, 144),
        })
    }

    pub(super) fn whole_window(&self) -> bool {
        self.whole_window
    }
}

impl Bend {
    /// A smooth falloff in both directions from the point held by the pointer.
    fn offset(&self, t: f32) -> f32 {
        let d = (t - self.across).abs() / self.across.max(1. - self.across);
        d * d * (3. - 2. * d)
    }

    pub(super) fn picture(self, image: Option<Arc<RenderImage>>, selected: bool) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                if w < 1. || h < 1. {
                    return;
                }
                let (along, cross) = if self.vertical { (h, w) } else { (w, h) };
                let pull = self.pull.clamp(-along * 0.22, along * 0.22);
                let stretch = self.stretch.clamp(-cross * 0.13, cross * 0.13);
                let length = pull * 0.45 * (1. - 2. * self.grip);
                let start = -stretch * self.across;
                let span = cross + stretch;
                let bands = self.bands.min((span / 1.5).ceil() as usize).max(1);
                let rect = |x, y, width, height| {
                    let (x, y, width, height) =
                        if self.vertical { (y, x, height, width) } else { (x, y, width, height) };
                    Bounds::new(bounds.origin + point(px(x), px(y)), size(px(width), px(height)))
                };
                for i in 0..bands {
                    let t = (i as f32 + 0.5) / bands as f32;
                    let shift = pull * self.offset(t) - length * self.grip;
                    let card = rect(shift, start, along + length, span);
                    let mask = rect(shift, start + span * i as f32 / bands as f32, along + length, span / bands as f32);
                    window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                        window.paint_quad(fill(card, paint(RAISED)));
                        if let Some(image) = &image {
                            let fitted = ObjectFit::Cover.get_bounds(card, image.size(0));
                            let _ = window.paint_image(card, fitted, Default::default(), image.clone(), 0, false);
                        }
                        if selected {
                            window.paint_quad(outline(card, paint(ACCENT), Default::default()).border_widths(px(2.)));
                        }
                    });
                }
            },
        )
        .absolute()
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_lags_then_overshoots_and_stops_independently_of_frame_rate() {
        let mut spring = Spring::default();
        spring.pull(300.);
        assert_eq!(spring.offset, -56.);
        spring.advance(0.15);
        assert!(spring.offset > 0.);
        let mut faster = Spring::default();
        faster.pull(300.);
        for _ in 0..18 {
            faster.advance(1. / 120.);
        }
        assert!((spring.offset - faster.offset).abs() < 0.001);
        spring.advance(0.6);
        assert!(spring.resting());
    }

    #[test]
    fn deformation_pins_the_grab_and_bends_both_edges() {
        let spring = Wobble {
            x: Spring { offset: 22., speed: 0. },
            y: Spring::default(),
            time: Instant::now(),
            grip: (0.5, 0.5),
            vertical: false,
            whole_window: false,
        };
        let bend = spring.bend(true, 1).unwrap();
        assert_eq!(bend.offset(0.5), 0.);
        assert_eq!(bend.offset(0.), 1.);
        assert_eq!(bend.offset(1.), 1.);
        assert!(spring.bend(false, 1).is_none());
    }
}
