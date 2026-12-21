use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
    time::Duration,
};

use anyhow::{Context, bail};
use image::{AnimationDecoder, DynamicImage, ImageBuffer, ImageFormat, Rgba, imageops::FilterType};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

/// Pixels in the order GPUI uploads them: blue, green, red, alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bgra {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Bgra {
    pub fn bytes(&self) -> usize {
        self.pixels.len()
    }
}

/// How big a decoded picture may be. Pictures are never enlarged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Neither side longer than this.
    Edge(u32),
    /// No more pixels than this, whatever the shape: a tall picture keeps enough width to fill a tile.
    Area(u32),
}

impl Fit {
    pub fn size(self, width: u32, height: u32) -> (u32, u32) {
        let (w, h) = (width.max(1) as f64, height.max(1) as f64);
        let scale = match self {
            Fit::Edge(edge) => edge.max(1) as f64 / w.max(h),
            Fit::Area(area) => (area.max(1) as f64 / (w * h)).sqrt(),
        };
        if scale >= 1. {
            return (width.max(1), height.max(1));
        }
        (((w * scale).round() as u32).max(1), ((h * scale).round() as u32).max(1))
    }
}

pub(crate) fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| crate::store::kind_of(&ext.to_ascii_lowercase()) == "video")
}

/// A file this build can decode, or else the still the system makes of it: a frame of a video, an AVIF, a HEIC.
pub fn decode_file(path: &Path, fit: Fit) -> anyhow::Result<Bgra> {
    // Never read a whole movie into memory to decide it isn't a still image.
    if is_video(path) {
        return system_thumbnail(path, fit);
    }
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    match decode_bytes(&bytes, fit) {
        Ok(picture) => Ok(picture),
        Err(own) => system_thumbnail(path, fit).map_err(|system| anyhow::anyhow!("{own:#}; {system:#}")),
    }
}

fn system_thumbnail(path: &Path, fit: Fit) -> anyhow::Result<Bgra> {
    let edge = match fit {
        Fit::Edge(edge) => edge,
        Fit::Area(area) => ((area as f64).sqrt() * 2.) as u32,
    };
    Ok(shrink(&crate::shell::thumbnail(path, edge)?, fit))
}

pub fn decode_bytes(bytes: &[u8], fit: Fit) -> anyhow::Result<Bgra> {
    let format = image::guess_format(bytes).context("unknown image format")?;
    if format == ImageFormat::Jpeg
        && let Ok(picture) = decode_jpeg(bytes)
    {
        return Ok(shrink(&picture, fit));
    }
    let image = image::load_from_memory_with_format(bytes, format)?;
    Ok(to_bgra(resample(image, fit)))
}

/// The fast path for this device's own thumbnails: straight to BGRA, no conversion afterwards.
pub fn decode_jpeg(bytes: &[u8]) -> anyhow::Result<Bgra> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let pixels = decoder.decode().map_err(|err| anyhow::anyhow!("decoding a JPEG: {err:?}"))?;
    let (width, height) = decoder.dimensions().context("a JPEG without dimensions")?;
    let (width, height) = (width as u32, height as u32);
    if pixels.len() != width as usize * height as usize * 4 {
        bail!("a JPEG decoded to the wrong number of bytes");
    }
    Ok(Bgra { width, height, pixels })
}

/// Every frame of an animated GIF with how long it shows, fitted. A still picture is one frame.
pub fn decode_frames(path: &Path, fit: Fit) -> anyhow::Result<Vec<(Bgra, Duration)>> {
    if is_video(path) {
        return Ok(vec![(system_thumbnail(path, fit)?, Duration::ZERO)]);
    }
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if image::guess_format(&bytes).ok() != Some(ImageFormat::Gif) {
        return Ok(vec![(decode_file(path, fit)?, Duration::ZERO)]);
    }
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&bytes))?;
    let mut frames = Vec::new();
    for frame in decoder.into_frames() {
        let frame = frame?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let delay = Duration::from_millis((numerator / denominator.max(1)).max(20) as u64);
        frames.push((to_bgra(resample(DynamicImage::ImageRgba8(frame.into_buffer()), fit)), delay));
    }
    if frames.is_empty() {
        bail!("a GIF without frames");
    }
    Ok(frames)
}

/// Averages blocks of pixels into a smaller picture. Fast, and free of the shimmer of point sampling.
pub fn shrink(picture: &Bgra, fit: Fit) -> Bgra {
    let (width, height) = fit.size(picture.width, picture.height);
    if (width, height) == (picture.width, picture.height) {
        return picture.clone();
    }
    let Some(view) = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(picture.width, picture.height, &picture.pixels) else {
        return picture.clone();
    };
    let small = image::imageops::thumbnail(&view, width, height);
    Bgra { width, height, pixels: small.into_raw() }
}

/// Lays a picture with transparency over a solid colour, given as red, green, blue.
pub fn flatten(picture: &mut Bgra, [red, green, blue]: [u8; 3]) {
    let blend =
        |value: u8, under: u8, alpha: u16| ((value as u16 * alpha + under as u16 * (255 - alpha) + 127) / 255) as u8;
    for pixel in picture.pixels.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u16;
        if alpha == 255 {
            continue;
        }
        pixel[0] = blend(pixel[0], blue, alpha);
        pixel[1] = blend(pixel[1], green, alpha);
        pixel[2] = blend(pixel[2], red, alpha);
        pixel[3] = 255;
    }
}

pub(crate) fn encode_jpeg(
    output: impl Write,
    pixels: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> anyhow::Result<()> {
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for &[b, g, r, _] in pixels.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[r, g, b]);
    }
    image::codecs::jpeg::JpegEncoder::new_with_quality(output, quality).encode(
        &rgb,
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(())
}

/// Stage beside the destination so readers never see a partial thumbnail or preview pack.
pub(crate) fn write_cache_file(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let parent = path.parent().context("missing cache directory")?;
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        write(&mut writer)?;
        writer.flush()?;
    }
    temporary.persist(path).map_err(|err| err.error)?;
    Ok(())
}

pub fn write_jpeg(path: &Path, picture: &Bgra, quality: u8) -> anyhow::Result<()> {
    write_cache_file(path, |file| encode_jpeg(file, &picture.pixels, picture.width, picture.height, quality))
}

/// Box averaging when shrinking a lot, which is fast and alias-free; a bilinear filter for small steps.
fn resample(image: DynamicImage, fit: Fit) -> DynamicImage {
    let (width, height) = fit.size(image.width(), image.height());
    if (width, height) == (image.width(), image.height()) {
        return image;
    }
    if image.width() >= width * 2 {
        image.thumbnail_exact(width, height)
    } else {
        image.resize_exact(width, height, FilterType::Triangle)
    }
}

fn to_bgra(image: DynamicImage) -> Bgra {
    let mut rgba = image.into_rgba8();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let (width, height) = rgba.dimensions();
    Bgra { width, height, pixels: rgba.into_raw() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(width, height, Rgba(rgba))
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes))
            .unwrap();
        bytes
    }

    #[test]
    fn fitting_never_enlarges_and_keeps_the_shape() {
        assert_eq!(Fit::Edge(4).size(8, 4), (4, 2));
        assert_eq!(Fit::Edge(100).size(8, 4), (8, 4));
        assert_eq!(Fit::Area(100).size(40, 10), (20, 5));
        assert_eq!(Fit::Area(10_000).size(40, 10), (40, 10));
        assert_eq!(Fit::Area(100).size(10, 40), (5, 20));
    }

    #[test]
    fn a_wide_image_is_fitted_and_stored_as_bgra() {
        let picture = decode_bytes(&png(8, 4, [10, 20, 30, 255]), Fit::Edge(4)).unwrap();
        assert_eq!((picture.width, picture.height), (4, 2));
        assert_eq!(&picture.pixels[..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn transparency_is_laid_over_the_background() {
        let mut picture = decode_bytes(&png(2, 2, [255, 0, 0, 0]), Fit::Edge(2)).unwrap();
        flatten(&mut picture, [1, 2, 3]);
        assert_eq!(&picture.pixels[..4], &[3, 2, 1, 255]);
    }

    #[test]
    fn jpegs_round_trip_through_the_cache_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/a.jpg");
        let picture = Bgra { width: 16, height: 8, pixels: [40, 80, 120, 255].repeat(16 * 8) };
        write_jpeg(&path, &picture, 90).unwrap();
        let back = decode_jpeg(&fs::read(&path).unwrap()).unwrap();
        assert_eq!((back.width, back.height), (16, 8));
        assert!(back.pixels[..3].iter().zip([40u8, 80, 120]).all(|(got, want)| got.abs_diff(want) < 6));
        let leftovers = fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[test]
    fn a_failed_cache_write_leaves_the_previous_file_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache");
        fs::write(&path, b"old").unwrap();
        let result = write_cache_file(&path, |writer| {
            writer.write_all(b"partial")?;
            bail!("interrupted")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(path).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn shrinking_averages_down_to_the_area() {
        let picture = Bgra { width: 64, height: 32, pixels: [9, 9, 9, 255].repeat(64 * 32) };
        let small = shrink(&picture, Fit::Area(128));
        assert_eq!((small.width, small.height), (16, 8));
        assert_eq!(&small.pixels[..4], &[9, 9, 9, 255]);
    }
}
