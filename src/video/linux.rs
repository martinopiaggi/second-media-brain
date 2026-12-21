use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr,
};

use crate::decode::Bgra;
use anyhow::{Result, bail, ensure};

type Handle = *mut c_void;
unsafe extern "C" {
    fn smb_open(out: *mut Handle, path: *const c_char, muted: c_int) -> c_int;
    fn smb_close(p: Handle);
    fn smb_error(p: Handle) -> c_int;
    fn smb_number(p: Handle, name: *const c_char) -> f64;
    fn smb_flag(p: Handle, name: *const c_char) -> c_int;
    fn smb_set_flag(p: Handle, name: *const c_char, value: c_int) -> c_int;
    fn smb_seek(p: Handle, seconds: f64) -> c_int;
    fn smb_ready(p: Handle) -> c_int;
    fn smb_render(p: Handle, width: c_int, height: c_int, pixels: *mut u8) -> c_int;
    fn mpv_error_string(code: c_int) -> *const c_char;
}

fn check(code: c_int) -> Result<()> {
    if code < 0 {
        // SAFETY: libmpv returns a static nul-terminated error string.
        let reason = unsafe { CStr::from_ptr(mpv_error_string(code)) };
        bail!("mpv: {}", reason.to_string_lossy());
    }
    Ok(())
}

/// The handle and its software renderer stay on the viewer thread, owned until Drop.
pub struct Player(Handle);

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: sole owner, released once, after the last render.
        unsafe { smb_close(self.0) };
    }
}

impl Player {
    pub fn open(path: &Path, muted: bool) -> Result<Self> {
        let path = CString::new(path.canonicalize()?.as_os_str().as_bytes())?;
        let mut handle = ptr::null_mut();
        // SAFETY: mpv copies the path before returning and sets the handle only on success.
        check(unsafe { smb_open(&mut handle, path.as_ptr(), muted.into()) })?;
        Ok(Self(handle))
    }

    fn number(&self, name: &CStr) -> f64 {
        // SAFETY: the player and property name live for the call.
        unsafe { smb_number(self.0, name.as_ptr()) }
    }

    pub fn paused(&self) -> bool {
        unsafe { smb_flag(self.0, c"pause".as_ptr()) != 0 }
    }

    pub fn toggle(&self) -> Result<()> {
        check(unsafe { smb_set_flag(self.0, c"pause".as_ptr(), (!self.paused()).into()) })
    }

    pub fn muted(&self) -> bool {
        unsafe { smb_flag(self.0, c"mute".as_ptr()) != 0 }
    }

    pub fn set_muted(&self, muted: bool) -> Result<()> {
        check(unsafe { smb_set_flag(self.0, c"mute".as_ptr(), muted.into()) })
    }

    pub fn position(&self) -> f64 {
        self.number(c"time-pos")
    }

    pub fn duration(&self) -> Option<f64> {
        let duration = self.number(c"duration");
        (duration.is_finite() && duration > 0.).then_some(duration)
    }

    pub fn seek(&self, seconds: f64) -> Result<()> {
        check(unsafe { smb_seek(self.0, seconds.max(0.)) })
    }

    pub fn size(&self) -> Option<(u32, u32)> {
        let (w, h) = (self.number(c"dwidth") as u32, self.number(c"dheight") as u32);
        (w > 0 && h > 0).then_some((w, h))
    }

    pub fn failure(&self) -> Option<String> {
        check(unsafe { smb_error(self.0) }).err().map(|err| err.to_string())
    }

    pub fn frame(&mut self, bounds: (u32, u32)) -> Result<Option<Bgra>> {
        let Some((w, h)) = self.size() else { return Ok(None) };
        if unsafe { smb_ready(self.0) } == 0 {
            return Ok(None);
        }
        let scale = (bounds.0.min(4096) as f64 / w as f64).min(bounds.1.min(4096) as f64 / h as f64).min(1.);
        let width = ((w as f64 * scale).round() as u32).max(1);
        let height = ((h as f64 * scale).round() as u32).max(1);
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        ensure!(pixels.as_ptr().cast::<u32>().is_aligned(), "misaligned video buffer");
        // SAFETY: the renderer writes exactly height rows of width * 4 bytes, retains no pointer.
        check(unsafe { smb_render(self.0, width as i32, height as i32, pixels.as_mut_ptr()) })?;
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(Some(Bgra { width, height, pixels }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    #[test]
    fn movie_has_a_thumbnail_and_moving_frames() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test clip.mp4");
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=15", "-t", "2", "-c:v", "mpeg4"])
            .arg(&path)
            .status()?;
        assert!(status.success());
        let thumb = crate::decode::decode_file(&path, crate::decode::Fit::Edge(64))?;
        assert_eq!((thumb.width, thumb.height), (64, 48));
        let mut player = Player::open(&path, true)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut first = None;
        loop {
            assert_eq!(player.failure(), None);
            if let Some(frame) = player.frame((64, 64))? {
                assert_eq!((frame.width, frame.height), (64, 48));
                if let Some(old) = &first {
                    if old != &frame && player.position() > 0. {
                        break;
                    }
                } else {
                    first = Some(frame);
                }
            }
            assert!(Instant::now() < deadline, "no moving frames");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(player.duration().unwrap() > 1.);
        assert!(player.muted());
        player.set_muted(false)?;
        assert!(!player.muted());
        player.toggle()?;
        assert!(player.paused());
        player.seek(1.)?;
        player.toggle()?;
        assert!(!player.paused());
        Ok(())
    }
}
