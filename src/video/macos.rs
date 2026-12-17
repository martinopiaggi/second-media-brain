use std::{
    ffi::{CString, c_char, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
};

use anyhow::{Result, ensure};

use crate::decode::Bgra;

type Movie = *mut c_void;
unsafe extern "C" {
    fn smb_thumbnail(path: *const c_char, edge: u32, video: bool, image: *mut c_void) -> bool;
    fn smb_movie_open(path: *const c_char, muted: bool) -> Movie;
    fn smb_movie_close(movie: Movie);
    fn smb_paused(movie: Movie) -> bool;
    fn smb_muted(movie: Movie) -> bool;
    fn smb_toggle(movie: Movie);
    fn smb_mute(movie: Movie, muted: bool);
    fn smb_position(movie: Movie) -> f64;
    fn smb_duration(movie: Movie) -> f64;
    fn smb_seek_movie(movie: Movie, seconds: f64);
    fn smb_size(movie: Movie, width: *mut u32, height: *mut u32);
    fn smb_failed(movie: Movie) -> bool;
    fn smb_frame(movie: Movie, width: u32, height: u32, image: *mut c_void) -> bool;
}

fn empty() -> Bgra {
    Bgra { width: 0, height: 0, pixels: Vec::new() }
}

// The native renderer calls back synchronously, with the opaque image pointer we lent it.
#[unsafe(no_mangle)]
unsafe extern "C" fn smb_pixels(image: *mut Bgra, width: u32, height: u32) -> *mut u8 {
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return std::ptr::null_mut();
    }
    let image = unsafe { &mut *image };
    image.width = width;
    image.height = height;
    image.pixels.resize((width * height * 4) as usize, 0);
    image.pixels.as_mut_ptr()
}

pub(crate) fn thumbnail(path: &Path, edge: u32) -> Result<Bgra> {
    let file = CString::new(path.canonicalize()?.as_os_str().as_bytes())?;
    let mut image = empty();
    let video = crate::decode::is_video(path);
    ensure!(
        unsafe { smb_thumbnail(file.as_ptr(), edge.clamp(1, 4096), video, (&raw mut image).cast()) },
        "macOS couldn't make a thumbnail for {}",
        path.display()
    );
    Ok(image)
}

// The viewer thread owns one retained SMBMovie until Drop. No native call retains a Rust buffer.
pub struct Player(Movie);

impl Drop for Player {
    fn drop(&mut self) {
        unsafe { smb_movie_close(self.0) };
    }
}

impl Player {
    pub fn open(path: &Path, muted: bool) -> Result<Self> {
        let file = CString::new(path.canonicalize()?.as_os_str().as_bytes())?;
        let movie = unsafe { smb_movie_open(file.as_ptr(), muted) };
        ensure!(!movie.is_null(), "Couldn't open {}", path.display());
        Ok(Self(movie))
    }

    pub fn paused(&self) -> bool {
        unsafe { smb_paused(self.0) }
    }

    pub fn toggle(&self) -> Result<()> {
        unsafe { smb_toggle(self.0) };
        Ok(())
    }

    pub fn muted(&self) -> bool {
        unsafe { smb_muted(self.0) }
    }

    pub fn set_muted(&self, muted: bool) -> Result<()> {
        unsafe { smb_mute(self.0, muted) };
        Ok(())
    }

    pub fn position(&self) -> f64 {
        unsafe { smb_position(self.0) }.max(0.)
    }

    pub fn duration(&self) -> Option<f64> {
        let seconds = unsafe { smb_duration(self.0) };
        (seconds.is_finite() && seconds > 0.).then_some(seconds)
    }

    pub fn seek(&self, seconds: f64) -> Result<()> {
        unsafe { smb_seek_movie(self.0, seconds.max(0.)) };
        Ok(())
    }

    pub fn size(&self) -> Option<(u32, u32)> {
        let (mut width, mut height) = (0, 0);
        unsafe { smb_size(self.0, &mut width, &mut height) };
        (width > 0 && height > 0).then_some((width, height))
    }

    pub fn failure(&self) -> Option<String> {
        unsafe { smb_failed(self.0) }.then(|| "AVFoundation couldn't play this video".into())
    }

    pub fn frame(&mut self, bounds: (u32, u32)) -> Result<Option<Bgra>> {
        let mut image = empty();
        ensure!(
            unsafe { smb_frame(self.0, bounds.0.clamp(1, 4096), bounds.1.clamp(1, 4096), (&raw mut image).cast()) },
            "Couldn't read a video frame"
        );
        Ok((image.width != 0).then_some(image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_thumbnail_uses_avfoundation_even_when_imageio_accepts_the_url() -> Result<()> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/red.mp4");
        let frame = thumbnail(&file, 32)?;
        assert_eq!((frame.width, frame.height), (32, 16));
        let [blue, green, red, alpha] = frame.pixels.as_chunks::<4>().0[0];
        assert!(blue < 20 && green < 20 && red > 230 && alpha == 255);
        Ok(())
    }
}
