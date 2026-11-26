/// The same fit, zoom and pan rules as the web viewer. Scale 1 means fitted, not actual pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub scale: f32,
    pub x: f32,
    pub y: f32,
}

pub const FIT: Transform = Transform {
    scale: 1.0,
    x: 0.0,
    y: 0.0,
};
const MIN_VIEW_SCALE: f32 = 0.05;

pub fn fitted_box(bounds: Size, natural: Size) -> Option<Size> {
    if bounds.w <= 0. || bounds.h <= 0. || natural.w <= 0. || natural.h <= 0. {
        return None;
    }
    let scale = (bounds.w / natural.w).min(bounds.h / natural.h).min(1.);
    Some(Size {
        w: natural.w * scale,
        h: natural.h * scale,
    })
}

pub fn clamp_scale(scale: f32, actual: f32) -> f32 {
    let max = (actual * 8.).max(16.);
    scale.clamp(MIN_VIEW_SCALE, max)
}

pub fn clamp_pan(point: (f32, f32), scale: f32, fitted: Size, bounds: Size) -> (f32, f32) {
    let max_x = ((fitted.w * scale - bounds.w) / 2.).max(0.);
    let max_y = ((fitted.h * scale - bounds.h) / 2.).max(0.);
    (
        if max_x > 0. {
            point.0.clamp(-max_x, max_x)
        } else {
            0.
        },
        if max_y > 0. {
            point.1.clamp(-max_y, max_y)
        } else {
            0.
        },
    )
}

/// Keep the image point under `cursor` (relative to the viewport center) when the scale changes.
pub fn zoom_at_point(previous: Transform, cursor: (f32, f32), scale: f32) -> Transform {
    let ratio = scale / previous.scale;
    Transform {
        scale,
        x: cursor.0 - (cursor.0 - previous.x) * ratio,
        y: cursor.1 - (cursor.1 - previous.y) * ratio,
    }
}

pub fn is_at_fit(transform: Transform) -> bool {
    (transform.scale - 1.).abs() < 0.001 && (transform.x.hypot(transform.y) < 0.5)
}

pub fn pixel_ratio(scale: f32, fitted: Size, natural: Size) -> f32 {
    scale * fitted.w / natural.w
}

pub fn format_zoom(ratio: f32) -> String {
    let percent = ratio * 100.;
    if percent < 10. {
        format!("{percent:.1}%")
    } else {
        format!("{}%", percent.round() as i32)
    }
}

/// Where to put the image inside the stage, origin at the stage's top left.
pub fn place(bounds: Size, natural: Size, transform: Transform) -> Option<(f32, f32, f32, f32)> {
    let fitted = fitted_box(bounds, natural)?;
    let w = fitted.w * transform.scale;
    let h = fitted.h * transform.scale;
    let x = (bounds.w - w) / 2. + transform.x;
    let y = (bounds.h - h) / 2. + transform.y;
    Some((x, y, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_preserves_aspect_and_does_not_enlarge() {
        assert_eq!(
            fitted_box(Size { w: 1000., h: 600. }, Size { w: 2000., h: 1000. }),
            Some(Size { w: 1000., h: 500. })
        );
        assert_eq!(
            fitted_box(Size { w: 1000., h: 600. }, Size { w: 1000., h: 2000. }),
            Some(Size { w: 300., h: 600. })
        );
        assert_eq!(
            fitted_box(Size { w: 1000., h: 600. }, Size { w: 200., h: 100. }),
            Some(Size { w: 200., h: 100. })
        );
        assert_eq!(
            fitted_box(Size { w: 0., h: 600. }, Size { w: 200., h: 100. }),
            None
        );
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let previous = Transform {
            scale: 2.,
            x: 80.,
            y: -50.,
        };
        let cursor = (-170., 130.);
        let next = zoom_at_point(previous, cursor, 3.5);
        assert_eq!(
            (cursor.0 - previous.x) / previous.scale,
            (cursor.0 - next.x) / next.scale
        );
        assert_eq!(
            (cursor.1 - previous.y) / previous.scale,
            (cursor.1 - next.y) / next.scale
        );
    }

    #[test]
    fn zooming_in_and_out_restores_the_transform() {
        let previous = Transform {
            scale: 1.,
            x: 40.,
            y: 20.,
        };
        let point = (100., 80.);
        assert_eq!(
            zoom_at_point(zoom_at_point(previous, point, 4.), point, 1.),
            previous
        );
    }

    #[test]
    fn scale_limits() {
        assert_eq!(clamp_scale(0., 100.), 0.05);
        assert_eq!(clamp_scale(f32::INFINITY, 100.), 800.);
        assert_eq!(clamp_scale(100., 100.), 100.);
        assert_eq!(clamp_scale(1000., 1.), 16.);
    }

    #[test]
    fn panning_stops_at_the_edges() {
        let bounds = Size { w: 1000., h: 600. };
        assert_eq!(
            clamp_pan((5000., -5000.), 2., Size { w: 1000., h: 500. }, bounds),
            (500., -200.)
        );
        assert_eq!(
            clamp_pan((5000., -5000.), 0.05, Size { w: 100., h: 100. }, bounds),
            (0., 0.)
        );
        assert_eq!(clamp_pan((100., 100.), 1., bounds, bounds), (0., 0.));
        assert_eq!(
            clamp_pan((100., 100.), 1., Size { w: 400., h: 1000. }, bounds),
            (0., 100.)
        );
        assert_eq!(
            clamp_pan((100., 100.), 1., Size { w: 1400., h: 300. }, bounds),
            (100., 0.)
        );
    }

    #[test]
    fn zoom_label_is_actual_pixels() {
        let natural = Size { w: 2000., h: 1000. };
        let fitted = fitted_box(Size { w: 1000., h: 600. }, natural).unwrap();
        assert_eq!(format_zoom(pixel_ratio(1., fitted, natural)), "50%");
        assert_eq!(format_zoom(pixel_ratio(2., fitted, natural)), "100%");
        assert_eq!(format_zoom(pixel_ratio(0.05, fitted, natural)), "2.5%");
    }
}
