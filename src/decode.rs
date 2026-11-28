use std::path::Path;

use anyhow::Context;
use image::{Delay, Frame, ImageFormat, RgbaImage};

/// Any file as BGRA fitted inside `edge`: decoded here when it is an image this build reads, otherwise the
/// thumbnail the system makes of it (a frame of a video, an AVIF, ...).
pub fn decode_path(path: &Path, edge: u32) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let decoded = match downscale_bgra(&bytes, edge) {
        Ok(decoded) => return Ok(decoded),
        Err(err) => err,
    };
    crate::shell::thumbnail(path, edge).map_err(|shell| anyhow::anyhow!("{decoded:#}; {shell:#}"))
}

/// Decode an image and fit it inside a square of `edge` pixels. Bytes are BGRA, which is what GPUI uploads.
pub fn downscale_bgra(bytes: &[u8], edge: u32) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let format = image::guess_format(bytes).context("unknown image format")?;
    decode_format(bytes, format, edge)
}

pub fn frame_from_bgra(width: u32, height: u32, bgra: Vec<u8>) -> anyhow::Result<Frame> {
    let buffer = RgbaImage::from_raw(width, height, bgra)
        .context("thumbnail buffer has the wrong length")?;
    Ok(Frame::from_parts(
        buffer,
        0,
        0,
        Delay::from_numer_denom_ms(100, 1),
    ))
}

fn decode_format(
    bytes: &[u8],
    format: ImageFormat,
    edge: u32,
) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let image = image::load_from_memory_with_format(bytes, format)?;
    let edge = edge.max(1);
    let fitted = if image.width().max(image.height()) > edge {
        image.resize(edge, edge, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let mut rgba = fitted.to_rgba8();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let (width, height) = rgba.dimensions();
    Ok((width, height, rgba.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_image_is_fitted_and_stored_as_bgra() {
        let mut png = Vec::new();
        let red = image::RgbaImage::from_pixel(8, 4, image::Rgba([10, 20, 30, 255]));
        red.write_with_encoder(image::codecs::png::PngEncoder::new(&mut png))
            .unwrap();
        let (width, height, bgra) = downscale_bgra(&png, 4).unwrap();
        assert_eq!((width, height), (4, 2));
        assert_eq!(&bgra[..4], &[30, 20, 10, 255]);
    }
}
