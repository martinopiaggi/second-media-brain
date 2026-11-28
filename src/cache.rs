use std::path::{Path, PathBuf};

use crate::decode::{decode_path, downscale_bgra};

const EDGE: u32 = 256;

/// A 256 px JPEG beside this device, not in the synced library. The grid prefers it to the 720 px thumbnail.
pub fn cached_thumb(id: &str) -> PathBuf {
    cache_dir().join(format!("{id}.jpg"))
}

/// The grid thumbnail as BGRA: from this device's cache, or made from `source` (any file `decode_path` reads)
/// and cached for next time. Failing to cache only costs the next start some time, so it is not an error.
pub fn grid_thumb(id: &str, source: &Path) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let cached = cached_thumb(id);
    if let Ok(bytes) = std::fs::read(&cached)
        && let Ok(decoded) = downscale_bgra(&bytes, EDGE)
    {
        return Ok(decoded);
    }
    let (width, height, bgra) = decode_path(source, EDGE)?;
    let _ = write_jpeg(&cached, width, height, &bgra);
    Ok((width, height, bgra))
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);
    base.join("Abacus").join("thumbs").join("256")
}

/// Written beside its final name and renamed into place, so a crash never leaves half a JPEG to be read later.
fn write_jpeg(path: &Path, width: u32, height: u32, bgra: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for pixel in bgra.chunks_exact(4) {
        rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    let partial = path.with_extension(format!("{}.tmp", std::process::id()));
    let file = std::fs::File::create(&partial)?;
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(file, 80);
    encoder.encode(&rgb, width, height, image::ExtendedColorType::Rgb8)?;
    std::fs::rename(&partial, path)?;
    Ok(())
}
