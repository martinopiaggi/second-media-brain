use std::path::Path;

/// The thumbnail Windows Explorer would show for the file, as BGRA fitted inside `edge`. It covers what the
/// `image` crate can't read: videos, and AVIF or HEIC when their codecs are installed. Fails rather than
/// returning a generic file icon.
#[cfg(windows)]
pub fn thumbnail(path: &Path, edge: u32) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    use anyhow::{Context, bail};
    use windows::{
        Win32::{
            Foundation::SIZE,
            Graphics::Gdi::{
                BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
                DeleteObject, GetDIBits, GetObjectW, HGDIOBJ,
            },
            System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
            UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY},
        },
        core::HSTRING,
    };

    let edge = edge.clamp(16, 2560) as i32;
    // The shell's parser rejects forward slashes, which library paths contain (`files\<id>/<name>`).
    let path: std::path::PathBuf = path.components().collect();
    let path = path.as_path();
    // SAFETY: plain Win32 calls. Every handle made here is released before returning, and the pixel buffer
    // passed to GetDIBits holds exactly width * height 32-bit pixels, as the header describes.
    unsafe {
        // Joining COM a second time on the same thread is harmless; a thread already in another mode still works.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)
            .with_context(|| format!("asking Windows about {}", path.display()))?;
        let bitmap = factory
            .GetImage(SIZE { cx: edge, cy: edge }, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)
            .with_context(|| format!("Windows has no thumbnail for {}", path.display()))?;
        let object = HGDIOBJ(bitmap.0);
        let result = (|| {
            let mut info = BITMAP::default();
            if GetObjectW(object, size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _)) == 0 {
                bail!("reading the thumbnail's size");
            }
            let (width, height) = (info.bmWidth, info.bmHeight.abs());
            if width <= 0 || height <= 0 {
                bail!("Windows gave an empty thumbnail");
            }
            let mut header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = vec![0u8; width as usize * height as usize * 4];
            let dc = CreateCompatibleDC(None);
            let lines = GetDIBits(
                dc,
                bitmap,
                0,
                height as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut header,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            if lines != height {
                bail!("copying the thumbnail's pixels");
            }
            // Thumbnails of opaque media often come with every alpha byte at zero.
            if pixels.chunks_exact(4).all(|pixel| pixel[3] == 0) {
                pixels.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255);
            }
            Ok((width as u32, height as u32, pixels))
        })();
        let _ = DeleteObject(object);
        result
    }
}

#[cfg(not(windows))]
pub fn thumbnail(path: &Path, _edge: u32) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    anyhow::bail!("no thumbnailer for {} on this system", path.display())
}
