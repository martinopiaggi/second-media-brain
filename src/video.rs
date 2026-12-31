//! The platform player handles timing and audio. The viewer draws the current frame.

pub use imp::Player;

/// One decoded frame for an export, not a file icon or a cached Explorer thumbnail.
pub fn preview(path: &std::path::Path, edge: u32) -> anyhow::Result<crate::decode::Bgra> {
    use std::io::Read;

    // In particular, ffmpeg would accept a still or a playlist renamed to .mp4.
    let mut head = [0; 192];
    let len = std::fs::File::open(path)?.read(&mut head)?;
    anyhow::ensure!(crate::links::is_video(&head[..len]), "not a video");
    #[cfg(windows)]
    {
        imp::preview(path, edge.clamp(1, 4096))
    }
    #[cfg(not(windows))]
    {
        crate::shell::thumbnail(path, edge)
    }
}

#[cfg(windows)]
mod imp {
    use std::{
        path::{Path, PathBuf},
        sync::{Arc, Mutex, OnceLock, PoisonError, mpsc},
        time::Duration,
    };

    use anyhow::{Context, anyhow};
    use windows::{
        Win32::{
            Foundation::{RECT, S_OK},
            Graphics::{
                Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                Imaging::{
                    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmap, IWICImagingFactory,
                    WICBitmapCacheOnLoad, WICBitmapLockRead, WICRect,
                },
            },
            Media::MediaFoundation::{
                CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFMediaEngine, IMFMediaEngineClassFactory,
                IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_EVENT_ERROR,
                MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY, MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC,
                MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFARGB, MFCreateAttributes, MFSTARTUP_FULL, MFStartup,
            },
            System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
        },
        core::{BSTR, Interface, implement},
    };

    use crate::decode::Bgra;

    /// A video playing. Dropping it stops it.
    pub struct Player {
        engine: IMFMediaEngine,
        imaging: IWICImagingFactory,
        /// Where frames are copied to, at the size last asked for.
        canvas: Option<(IWICBitmap, u32, u32)>,
        failure: Arc<Mutex<Option<String>>>,
    }

    /// Wait for a decoded frame without starting playback, even for clips with audio.
    pub(super) fn preview(path: &Path, edge: u32) -> anyhow::Result<Bgra> {
        let (ready, frame) = mpsc::sync_channel(1);
        let mut player = Player::load(path, true, Some(ready))?;
        frame.recv_timeout(Duration::from_secs(2)).context("no video frame available")?;
        if let Some(error) = player.failure() {
            return Err(anyhow!(error));
        }
        let size = player.size().context("missing video dimensions")?;
        player.transfer_frame(size, (edge, edge))
    }

    #[implement(IMFMediaEngineNotify)]
    struct Events {
        failure: Arc<Mutex<Option<String>>>,
        first_frame: Option<mpsc::SyncSender<()>>,
    }

    impl IMFMediaEngineNotify_Impl for Events_Impl {
        fn EventNotify(&self, event: u32, code: usize, result: u32) -> windows::core::Result<()> {
            if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
                let message = format!("Windows can't play it (error {code}, 0x{result:08x})");
                *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(message);
            } else if event != MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY.0 as u32 {
                return Ok(());
            }
            if let Some(ready) = &self.first_frame {
                let _ = ready.try_send(());
            }
            Ok(())
        }
    }

    impl Player {
        /// Starts playing the file from the start, looping; `muted` for a clip that stands in for a GIF.
        pub fn open(path: &Path, muted: bool) -> anyhow::Result<Player> {
            Self::load(path, muted, None)
        }

        fn load(path: &Path, muted: bool, first_frame: Option<mpsc::SyncSender<()>>) -> anyhow::Result<Player> {
            start_media_foundation()?;
            // Library paths mix separators (`files\<id>/<name>`), which the engine's resolver rejects.
            let path: PathBuf = path.components().collect();
            let failure = Arc::new(Mutex::new(None));
            // SAFETY: COM calls on interfaces this function holds; the events object lives as long as the engine
            // keeps the reference the attribute store gives it.
            unsafe {
                // Joining COM again is harmless; a thread already in another mode keeps it, and the engine works there.
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let play = first_frame.is_none();
                let events: IMFMediaEngineNotify = Events { failure: failure.clone(), first_frame }.into();
                let mut attributes: Option<IMFAttributes> = None;
                MFCreateAttributes(&mut attributes, 2)?;
                let attributes = attributes.context("Media Foundation made no attribute store")?;
                attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &events)?;
                attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
                let factory: IMFMediaEngineClassFactory =
                    CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
                let engine = factory.CreateInstance(0, &attributes)?;
                if play {
                    engine.SetLoop(true)?;
                } else {
                    engine.SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
                }
                engine.SetMuted(muted)?;
                engine.SetSource(&BSTR::from(path.to_string_lossy().as_ref()))?;
                if play {
                    engine.Play()?;
                } else {
                    engine.Load()?;
                }
                let imaging = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
                Ok(Player { engine, imaging, canvas: None, failure })
            }
        }

        pub fn paused(&self) -> bool {
            // SAFETY: a COM call on the engine this player owns.
            unsafe { self.engine.IsPaused().as_bool() }
        }

        pub fn toggle(&self) -> anyhow::Result<()> {
            // SAFETY: COM calls on the engine this player owns.
            unsafe { if self.paused() { self.engine.Play()? } else { self.engine.Pause()? } }
            Ok(())
        }

        pub fn muted(&self) -> bool {
            // SAFETY: a COM call on the engine this player owns.
            unsafe { self.engine.GetMuted().as_bool() }
        }

        pub fn set_muted(&self, muted: bool) -> anyhow::Result<()> {
            // SAFETY: a COM call on the engine this player owns.
            unsafe { self.engine.SetMuted(muted)? };
            Ok(())
        }

        /// Seconds from the start.
        pub fn position(&self) -> f64 {
            // SAFETY: a COM call on the engine this player owns.
            unsafe { self.engine.GetCurrentTime() }
        }

        /// Seconds, once the engine knows.
        pub fn duration(&self) -> Option<f64> {
            // SAFETY: a COM call on the engine this player owns.
            let duration = unsafe { self.engine.GetDuration() };
            (duration.is_finite() && duration > 0.).then_some(duration)
        }

        pub fn seek(&self, seconds: f64) -> anyhow::Result<()> {
            // SAFETY: a COM call on the engine this player owns.
            unsafe { self.engine.SetCurrentTime(seconds.max(0.))? };
            Ok(())
        }

        /// The video's own size, once the engine knows it.
        pub fn size(&self) -> Option<(u32, u32)> {
            let (mut width, mut height) = (0, 0);
            // SAFETY: a COM call on the engine this player owns, writing into the two locals.
            unsafe { self.engine.GetNativeVideoSize(Some(&raw mut width), Some(&raw mut height)).ok()? };
            (width > 0 && height > 0).then_some((width, height))
        }

        /// Why it stopped, if it failed.
        pub fn failure(&self) -> Option<String> {
            self.failure.lock().unwrap_or_else(PoisonError::into_inner).clone()
        }

        /// The frame due now, when it is another than the last one asked for, fitted inside `bounds` pixels.
        pub fn frame(&mut self, bounds: (u32, u32)) -> anyhow::Result<Option<Bgra>> {
            let Some((width, height)) = self.size() else { return Ok(None) };
            let mut timestamp = 0i64;
            // SAFETY: the engine's own vtable entry, called on it with a local to write into. The generated wrapper
            // can't be used: it turns "no new frame" (S_FALSE) into success, like a new one.
            let due = unsafe {
                (Interface::vtable(&self.engine).OnVideoStreamTick)(Interface::as_raw(&self.engine), &mut timestamp)
            };
            if due != S_OK {
                return Ok(None);
            }
            self.transfer_frame((width, height), bounds).map(Some)
        }

        fn transfer_frame(&mut self, (width, height): (u32, u32), bounds: (u32, u32)) -> anyhow::Result<Bgra> {
            let scale = (bounds.0 as f64 / width as f64).min(bounds.1 as f64 / height as f64).min(1.);
            let size =
                (((width as f64 * scale).round() as u32).max(1), ((height as f64 * scale).round() as u32).max(1));
            let canvas = match &self.canvas {
                Some((canvas, w, h)) if (*w, *h) == size => canvas.clone(),
                _ => {
                    // SAFETY: a COM call on the imaging factory this player owns.
                    let canvas = unsafe {
                        self.imaging.CreateBitmap(
                            size.0,
                            size.1,
                            &GUID_WICPixelFormat32bppBGRA,
                            WICBitmapCacheOnLoad,
                        )?
                    };
                    self.canvas = Some((canvas.clone(), size.0, size.1));
                    canvas
                }
            };
            let target = RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
            let black = MFARGB { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbAlpha: 255 };
            // SAFETY: COM calls on interfaces this player owns. The lock's pointer is read only while the lock is
            // held, within the buffer size it reports, row by row at the stride it reports.
            unsafe {
                self.engine.TransferVideoFrame(&canvas, None, &target, Some(&raw const black))?;
                let area = WICRect { X: 0, Y: 0, Width: size.0 as i32, Height: size.1 as i32 };
                let lock = canvas.Lock(&area, WICBitmapLockRead.0 as u32)?;
                let stride = lock.GetStride()? as usize;
                let (mut length, mut data) = (0u32, std::ptr::null_mut());
                lock.GetDataPointer(&mut length, &mut data)?;
                let row = size.0 as usize * 4;
                if data.is_null() || (length as usize) < stride * (size.1 as usize - 1) + row {
                    return Err(anyhow!("the frame came back smaller than asked"));
                }
                let bytes = std::slice::from_raw_parts(data, length as usize);
                let mut pixels = Vec::with_capacity(row * size.1 as usize);
                for line in 0..size.1 as usize {
                    pixels.extend_from_slice(&bytes[line * stride..line * stride + row]);
                }
                // Video has no transparency, whatever the fourth byte says.
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
                Ok(Bgra { width: size.0, height: size.1, pixels })
            }
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            // SAFETY: a COM call on the engine this player owns, the last one made on it.
            let _ = unsafe { self.engine.Shutdown() };
        }
    }

    /// Media Foundation is started once for the whole process and left running.
    fn start_media_foundation() -> anyhow::Result<()> {
        static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
        STARTED
            // SAFETY: MFStartup takes plain values; Media Foundation counts the calls and stays up until the process ends.
            .get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.map_err(|err| err.to_string()))
            .clone()
            .map_err(|err| anyhow!("Media Foundation didn't start: {err}"))
    }
}

#[cfg(has_mpv)]
#[path = "video/linux.rs"]
mod imp;

#[cfg(target_os = "macos")]
#[path = "video/macos.rs"]
pub(crate) mod imp;

#[cfg(not(any(windows, has_mpv, target_os = "macos")))]
mod imp {
    use std::path::Path;

    use crate::decode::Bgra;

    /// No video backend was available at build time.
    pub struct Player;

    impl Player {
        pub fn open(path: &Path, _muted: bool) -> anyhow::Result<Player> {
            anyhow::bail!("no video backend for {} in this build", path.display())
        }
        pub fn paused(&self) -> bool {
            true
        }
        pub fn toggle(&self) -> anyhow::Result<()> {
            Ok(())
        }
        pub fn muted(&self) -> bool {
            true
        }
        pub fn set_muted(&self, _muted: bool) -> anyhow::Result<()> {
            Ok(())
        }
        pub fn position(&self) -> f64 {
            0.
        }
        pub fn duration(&self) -> Option<f64> {
            None
        }
        pub fn seek(&self, _seconds: f64) -> anyhow::Result<()> {
            Ok(())
        }
        pub fn size(&self) -> Option<(u32, u32)> {
            None
        }
        pub fn failure(&self) -> Option<String> {
            None
        }
        pub fn frame(&mut self, _bounds: (u32, u32)) -> anyhow::Result<Option<Bgra>> {
            Ok(None)
        }
    }
}
