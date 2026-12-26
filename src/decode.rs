use std::{
    fs,
    io::{BufWriter, Cursor, Write},
    path::Path,
    time::Duration,
};

use anyhow::{Context, bail};
use image::{
    AnimationDecoder, DynamicImage, ImageBuffer, ImageDecoder, ImageFormat, ImageReader, Limits, Rgba,
    imageops::FilterType, metadata::Orientation,
};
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

/// All the frames of one animated GIF may take this much memory; the GPU keeps a copy of the same size.
const ANIMATION_BYTES: usize = 256 << 20;
/// A long GIF is made this small to fit, and then loses frames rather than more of its size.
const SMALLEST_ANIMATION: Fit = Fit::Edge(320);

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
    decode_read(path, &bytes, fit)
}

/// `bytes` are what `path` holds.
fn decode_read(path: &Path, bytes: &[u8], fit: Fit) -> anyhow::Result<Bgra> {
    match decode_bytes(bytes, fit) {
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

/// The picture the way up its EXIF orientation says, as cameras leave turning it to whoever shows it.
pub fn decode_bytes(bytes: &[u8], fit: Fit) -> anyhow::Result<Bgra> {
    let format = image::guess_format(bytes).context("unknown image format")?;
    if format == ImageFormat::Jpeg
        && let Ok((picture, orientation)) = read_jpeg(bytes)
    {
        // Turned once small, which costs far less. A fit treats width and height alike, so the order doesn't matter.
        return orient(shrink(&picture, fit), orientation);
    }
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let image = DynamicImage::from_decoder(decoder)?;
    let size = fit.size(image.width(), image.height());
    let mut image = resample(image, size);
    image.apply_orientation(orientation);
    Ok(to_bgra(image))
}

/// The fast path for this device's own thumbnails, which are always upright: straight to BGRA, no conversion
/// afterwards.
pub fn decode_jpeg(bytes: &[u8]) -> anyhow::Result<Bgra> {
    Ok(read_jpeg(bytes)?.0)
}

/// The pixels as stored, and how to turn them.
fn read_jpeg(bytes: &[u8]) -> anyhow::Result<(Bgra, Orientation)> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let pixels = decoder.decode().map_err(|err| anyhow::anyhow!("decoding a JPEG: {err:?}"))?;
    let (width, height) = decoder.dimensions().context("a JPEG without dimensions")?;
    let (width, height) = (width as u32, height as u32);
    if pixels.len() != width as usize * height as usize * 4 {
        bail!("a JPEG decoded to the wrong number of bytes");
    }
    let orientation =
        decoder.exif().and_then(|exif| Orientation::from_exif_chunk(exif)).unwrap_or(Orientation::NoTransforms);
    Ok((Bgra { width, height, pixels }, orientation))
}

fn orient(picture: Bgra, orientation: Orientation) -> anyhow::Result<Bgra> {
    if orientation == Orientation::NoTransforms {
        return Ok(picture);
    }
    // Only whole pixels move, so it doesn't matter that these are BGRA.
    let buffer = ImageBuffer::from_raw(picture.width, picture.height, picture.pixels)
        .context("a picture with the wrong number of bytes")?;
    let mut image = DynamicImage::ImageRgba8(buffer);
    image.apply_orientation(orientation);
    let (width, height) = (image.width(), image.height());
    Ok(Bgra { width, height, pixels: image.into_rgba8().into_raw() })
}

/// The width and height a picture is shown at, read from its header: a sideways photo's are swapped.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut decoder = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    Some(match decoder.orientation().unwrap_or(Orientation::NoTransforms) {
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH => {
            (height, width)
        }
        _ => (width, height),
    })
}

/// The frames of an animated GIF with how long each shows, fitted and within `ANIMATION_BYTES`. A still picture is
/// one frame. Fails soon after `cancelled` turns true.
pub fn decode_frames(path: &Path, fit: Fit, cancelled: impl Fn() -> bool) -> anyhow::Result<Vec<(Bgra, Duration)>> {
    if cancelled() {
        bail!("cancelled");
    }
    if is_video(path) {
        return Ok(vec![(system_thumbnail(path, fit)?, Duration::ZERO)]);
    }
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if cancelled() {
        bail!("cancelled");
    }
    if image::guess_format(&bytes).ok() != Some(ImageFormat::Gif) {
        return Ok(vec![(decode_read(path, &bytes, fit)?, Duration::ZERO)]);
    }
    decode_gif(&bytes, fit, ANIMATION_BYTES, cancelled)
}

fn decode_gif(
    bytes: &[u8],
    fit: Fit,
    budget: usize,
    cancelled: impl Fn() -> bool,
) -> anyhow::Result<Vec<(Bgra, Duration)>> {
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?;
    // Bounds the full-size canvases the decoder composes frames on, which `budget` doesn't count.
    decoder.set_limits(Limits::default())?;
    let plan = AnimationPlan::new(decoder.dimensions(), gif_frame_count(bytes), fit, budget);
    let mut frames: Vec<(Bgra, Duration)> = Vec::new();
    for (index, frame) in decoder.into_frames().enumerate() {
        if cancelled() {
            bail!("cancelled");
        }
        let frame = frame?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let delay = Duration::from_millis((numerator / denominator.max(1)).max(20) as u64);
        if index % plan.stride != 0
            && let Some((_, shown)) = frames.last_mut()
        {
            // The frame before stays up for longer, so the animation keeps its pace.
            *shown += delay;
            continue;
        }
        if frames.len() == plan.capacity {
            break;
        }
        frames.push((to_bgra(resample(DynamicImage::ImageRgba8(frame.into_buffer()), plan.size)), delay));
    }
    if frames.is_empty() {
        bail!("a GIF without frames");
    }
    Ok(frames)
}

/// How to keep a whole animation within a number of bytes: smaller frames first, then fewer.
#[derive(Debug, PartialEq, Eq)]
struct AnimationPlan {
    size: (u32, u32),
    /// One frame in this many is kept.
    stride: usize,
    /// Never more frames than this, whatever the file turns out to hold.
    capacity: usize,
}

impl AnimationPlan {
    fn new(canvas: (u32, u32), count: usize, fit: Fit, budget: usize) -> Self {
        let (mut width, mut height) = fit.size(canvas.0, canvas.1);
        let share = (budget / 4 / count.max(1)) as f64;
        let scale = (share / (width as f64 * height as f64)).sqrt();
        if scale < 1. {
            let least = SMALLEST_ANIMATION.size(width, height);
            // Rounded down, or the frames would come out just over the budget.
            width = ((width as f64 * scale) as u32).max(least.0);
            height = ((height as f64 * scale) as u32).max(least.1);
        }
        let capacity = (budget / (width as usize * height as usize * 4)).max(1);
        AnimationPlan { size: (width, height), stride: count.div_ceil(capacity).max(1), capacity }
    }
}

/// How many frames a GIF holds, from its block structure alone: nothing is decompressed.
fn gif_frame_count(bytes: &[u8]) -> usize {
    let color_table = |flags: u8| if flags & 0x80 != 0 { 3 << ((flags & 7) + 1) } else { 0 };
    let skip_sub_blocks = |mut at: usize| {
        while let Some(&length) = bytes.get(at) {
            at += 1 + length as usize;
            if length == 0 {
                break;
            }
        }
        at
    };
    let Some(&flags) = bytes.get(10) else { return 0 };
    let mut at = 13 + color_table(flags);
    let mut count = 0;
    loop {
        match bytes.get(at) {
            // An image: its descriptor, colours, the LZW code size and the data.
            Some(0x2c) => {
                let Some(&flags) = bytes.get(at + 9) else { return count };
                count += 1;
                at = skip_sub_blocks(at + 10 + color_table(flags) + 1);
            }
            // An extension: a label and its data.
            Some(0x21) => at = skip_sub_blocks(at + 2),
            _ => return count,
        }
    }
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
fn resample(image: DynamicImage, (width, height): (u32, u32)) -> DynamicImage {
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

    const PHONE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/orientation-6.jpg");
    const MOVING: &[u8] = include_bytes!("../tests/fixtures/moving.gif");

    /// The four quarters as they are stored: top left, top right, bottom left, bottom right.
    const QUARTERS: [[u8; 3]; 4] = [[230, 40, 40], [40, 200, 40], [40, 40, 230], [240, 240, 240]];

    /// Which stored quarter shows in each corner.
    fn corners(picture: &Bgra) -> [usize; 4] {
        let (w, h) = (picture.width, picture.height);
        [(w / 4, h / 4), (3 * w / 4, h / 4), (w / 4, 3 * h / 4), (3 * w / 4, 3 * h / 4)].map(|(x, y)| {
            let at = (y * w + x) as usize * 4;
            let [b, g, r] = [0, 1, 2].map(|channel| picture.pixels[at + channel]);
            let near = |want: &[u8; 3]| want.iter().zip([r, g, b]).all(|(want, got)| want.abs_diff(got) < 25);
            QUARTERS.iter().position(near).expect("one of the four colours")
        })
    }

    fn encode_oriented(mut encoder: impl image::ImageEncoder, orientation: u8) {
        // A little-endian TIFF header and one directory entry: tag 0x112, one short.
        let exif = [73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0, 0, 0, 0, 0];
        encoder.set_exif_metadata(exif.to_vec()).unwrap();
        let picture = image::RgbImage::from_fn(48, 32, |x, y| image::Rgb(QUARTERS[(y / 16 * 2 + x / 24) as usize]));
        encoder.write_image(picture.as_raw(), 48, 32, image::ExtendedColorType::Rgb8).unwrap();
    }

    #[test]
    fn every_exif_orientation_is_applied_to_pixels_and_dimensions() {
        let dir = tempfile::tempdir().unwrap();
        let shown = [
            (1, [0, 1, 2, 3]),
            (2, [1, 0, 3, 2]),
            (3, [3, 2, 1, 0]),
            (4, [2, 3, 0, 1]),
            (5, [0, 2, 1, 3]),
            (6, [2, 0, 3, 1]),
            (7, [3, 1, 2, 0]),
            (8, [1, 3, 0, 2]),
        ];
        for (orientation, want) in shown {
            let (mut jpeg, mut png, mut webp) = (Vec::new(), Vec::new(), Vec::new());
            encode_oriented(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95), orientation);
            encode_oriented(image::codecs::png::PngEncoder::new(&mut png), orientation);
            encode_oriented(image::codecs::webp::WebPEncoder::new_lossless(&mut webp), orientation);
            let size = if orientation < 5 { (48, 32) } else { (32, 48) };
            for (format, bytes) in [("jpeg", jpeg), ("png", png), ("webp", webp)] {
                let full = decode_bytes(&bytes, Fit::Edge(100)).unwrap();
                assert_eq!((full.width, full.height), size, "{format} {orientation}");
                assert_eq!(corners(&full), want, "{format} {orientation}");
                let small = decode_bytes(&bytes, Fit::Edge(24)).unwrap();
                assert_eq!((small.width, small.height), (size.0 / 2, size.1 / 2), "{format} {orientation}");
                assert_eq!(corners(&small), want, "{format} {orientation}");
                // The content decides, not the name.
                let path = dir.path().join("picture");
                fs::write(&path, &bytes).unwrap();
                assert_eq!(dimensions(&path), Some(size), "{format} {orientation}");
            }
        }
    }

    #[test]
    fn a_sideways_phone_photo_is_upright_wherever_it_is_decoded() {
        let path = Path::new(PHONE);
        let picture = decode_file(path, Fit::Edge(100)).unwrap();
        assert_eq!((picture.width, picture.height), (32, 48));
        assert_eq!(corners(&picture), [2, 0, 3, 1]);
        assert_eq!(dimensions(path), Some((32, 48)));
        let frames = decode_frames(path, Fit::Edge(100), || false).unwrap();
        assert_eq!(frames, [(picture, Duration::ZERO)]);
    }

    #[test]
    fn gif_frames_are_counted_without_decoding() {
        assert_eq!(gif_frame_count(MOVING), 24);
        assert!((1..24).contains(&gif_frame_count(&MOVING[..MOVING.len() / 2])), "a cut-off file");
        assert_eq!(gif_frame_count(b"GIF89a"), 0);
    }

    #[test]
    fn a_gif_within_the_budget_keeps_every_frame() {
        let frames = decode_gif(MOVING, Fit::Edge(100), ANIMATION_BYTES, || false).unwrap();
        assert_eq!(frames.len(), 24);
        assert!(
            frames.iter().all(|(frame, delay)| {
                (frame.width, frame.height) == (64, 48) && *delay == Duration::from_millis(50)
            })
        );
    }

    #[test]
    fn a_gif_over_the_budget_loses_frames_but_not_time() {
        let budget = 5 * 64 * 48 * 4;
        let frames = decode_gif(MOVING, Fit::Edge(100), budget, || false).unwrap();
        assert!(frames.iter().map(|(frame, _)| frame.bytes()).sum::<usize>() <= budget);
        assert_eq!(frames.len(), 5);
        assert_eq!(frames.iter().map(|(_, delay)| *delay).sum::<Duration>(), Duration::from_millis(24 * 50));
    }

    #[test]
    fn a_big_animation_shrinks_before_it_loses_frames() {
        let bytes = |plan: &AnimationPlan, count: usize| {
            plan.size.0 as usize * plan.size.1 as usize * 4 * count.div_ceil(plan.stride)
        };
        let full = AnimationPlan::new((1280, 720), 60, Fit::Edge(1920), ANIMATION_BYTES);
        assert_eq!((full.size, full.stride), ((1280, 720), 1));
        let long = AnimationPlan::new((1280, 720), 300, Fit::Edge(1920), ANIMATION_BYTES);
        assert_eq!(long.stride, 1);
        assert!(long.size.0 > 600 && long.size.0.abs_diff(long.size.1 * 16 / 9) <= 2, "{long:?}");
        assert!(bytes(&long, 300) <= ANIMATION_BYTES);
        let endless = AnimationPlan::new((1280, 720), 20_000, Fit::Edge(1920), ANIMATION_BYTES);
        assert_eq!(endless.size, (320, 180));
        assert!(endless.stride > 1 && bytes(&endless, 20_000) <= ANIMATION_BYTES);
    }

    #[test]
    fn cancelling_stops_a_gif_between_frames() {
        let asked = std::cell::Cell::new(0);
        let cancelled = || {
            asked.set(asked.get() + 1);
            asked.get() > 3
        };
        assert!(decode_gif(MOVING, Fit::Edge(100), ANIMATION_BYTES, cancelled).is_err());
        assert_eq!(asked.get(), 4, "no frame is decoded once cancelled");
        let missing = Path::new("missing.gif");
        assert_eq!(decode_frames(missing, Fit::Edge(1), || true).unwrap_err().to_string(), "cancelled");
    }
}
