use std::{
    collections::{HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
};

use anyhow::{Context, bail};
use rayon::prelude::*;

use crate::decode::{self, Bgra, Fit};

/// What shows through a thumbnail's transparent parts: the colour of an empty tile.
pub const BACKDROP: [u8; 3] = [0x1f, 0x20, 0x25];
/// The preview every tile keeps in memory, so none is ever blank, however far the grid jumps.
pub const MICRO: Fit = Fit::Area(48 * 48);
const QUALITY: u8 = 82;
const MICRO_QUALITY: u8 = 75;
const PACK_MAGIC: &[u8; 8] = b"ABMICRO1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Level {
    Small,
    Medium,
    Large,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Small, Level::Medium, Level::Large];

    /// The side of a square with as many pixels as a thumbnail of this level.
    fn side(self) -> u32 {
        match self {
            Level::Small => 224,
            Level::Medium => 320,
            Level::Large => 448,
        }
    }

    pub fn fit(self) -> Fit {
        Fit::Area(self.side() * self.side())
    }

    /// The smallest level that fills tiles `pixels` device pixels wide, stretching them a tenth at most: every
    /// pixel more is memory that holds fewer thumbnails.
    pub fn for_width(pixels: f32) -> Level {
        Level::ALL.into_iter().find(|level| level.side() as f32 * 1.1 >= pixels).unwrap_or(Level::Large)
    }

    fn folder(self) -> &'static str {
        match self {
            Level::Small => "a224",
            Level::Medium => "a320",
            Level::Large => "a448",
        }
    }
}

/// This device's thumbnails, JPEGs kept outside the library so a sync tool never sees them.
#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Cache { root: root.into() }
    }

    pub fn default_root() -> PathBuf {
        // Windows: %LOCALAPPDATA%. Elsewhere: $XDG_CACHE_HOME, else ~/.cache, never a hidden folder straight in home.
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("XDG_CACHE_HOME").filter(|dir| !dir.is_empty()).map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .unwrap_or_else(std::env::temp_dir);
        crate::app_dir(&base).join("thumbs")
    }

    pub fn path(&self, id: &str, level: Level) -> PathBuf {
        self.root.join(level.folder()).join(format!("{id}.jpg"))
    }

    /// One pack of previews per library, named after where the library is.
    pub fn pack_path(&self, library: &Path) -> PathBuf {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in library.to_string_lossy().to_lowercase().bytes() {
            hash = (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
        }
        self.root.join(format!("previews-{hash:016x}.bin"))
    }

    pub fn remove(&self, id: &str) -> io::Result<()> {
        for level in Level::ALL {
            match fs::remove_file(self.path(id, level)) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
        Ok(())
    }

    /// The thumbnail at `level`: cached, else shrunk from a bigger cached one, else made from `source` and cached.
    /// Failing to cache only costs the next start some time, so it is not an error.
    pub fn picture(&self, id: &str, source: &Path, level: Level) -> anyhow::Result<Bgra> {
        if let Some(picture) = self.read(id, level) {
            return Ok(picture);
        }
        let bigger =
            Level::ALL.into_iter().filter(|other| other.side() > level.side()).find_map(|other| self.read(id, other));
        let picture = match bigger {
            Some(bigger) => decode::shrink(&bigger, level.fit()),
            None => {
                let mut picture = decode::decode_file(source, level.fit())?;
                decode::flatten(&mut picture, BACKDROP);
                picture
            }
        };
        let _ = decode::write_jpeg(&self.path(id, level), &picture, QUALITY);
        Ok(picture)
    }

    fn read(&self, id: &str, level: Level) -> Option<Bgra> {
        let path = self.path(id, level);
        let bytes = fs::read(&path).ok()?;
        match decode::decode_jpeg(&bytes) {
            Ok(picture) => Some(picture),
            Err(_) => {
                let _ = fs::remove_file(&path);
                None
            }
        }
    }
}

pub struct Job {
    pub id: String,
    pub source: PathBuf,
    pub level: Level,
}

pub struct Loaded {
    pub id: String,
    pub level: Level,
    pub result: Result<Pictures, String>,
}

pub struct Pictures {
    pub sharp: Bgra,
    pub micro: Bgra,
}

/// Threads that make thumbnails. The urgent queue is replaced wholesale as the grid scrolls, so work for tiles
/// that scrolled away is dropped; the background queue only grows, and runs when nothing is urgent.
pub struct Loader {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

#[derive(Default)]
struct Queue {
    urgent: VecDeque<Job>,
    background: VecDeque<Job>,
    running: HashSet<(String, Level)>,
    closed: bool,
}

impl Loader {
    /// `deliver` runs on the worker threads, once per finished job.
    pub fn start(cache: Cache, deliver: impl Fn(Loaded) + Send + Sync + 'static) -> io::Result<Loader> {
        let shared = Arc::new(Shared::default());
        let deliver = Arc::new(deliver);
        // Opening a file the first time can wait on a virus scanner for milliseconds, so more threads than cores
        // would help reading; decoding is what keeps them to the cores there are.
        let workers = thread::available_parallelism().map_or(4, |count| count.get()).saturating_sub(2).clamp(2, 24);
        let mut started = 0;
        let mut failure = None;
        for index in 0..workers {
            let (shared, deliver, cache) = (shared.clone(), deliver.clone(), cache.clone());
            let spawned = thread::Builder::new().name(format!("thumbs-{index}")).spawn(move || {
                lower_priority();
                while let Some(job) = shared.next() {
                    let result = make(&cache, &job).map_err(|err| format!("{err:#}"));
                    shared.finish(&job);
                    deliver(Loaded { id: job.id, level: job.level, result });
                }
            });
            match spawned {
                Ok(_) => started += 1,
                Err(err) => failure = Some(err),
            }
        }
        match (started, failure) {
            (0, Some(err)) => Err(err),
            _ => Ok(Loader { shared }),
        }
    }

    pub fn prioritize(&self, jobs: Vec<Job>) {
        self.shared.lock().urgent = jobs.into();
        self.shared.wake.notify_all();
    }

    pub fn enqueue(&self, jobs: Vec<Job>) {
        if jobs.is_empty() {
            return;
        }
        self.shared.lock().background.extend(jobs);
        self.shared.wake.notify_all();
    }

    pub fn is_idle(&self) -> bool {
        let queue = self.shared.lock();
        queue.urgent.is_empty() && queue.background.is_empty() && queue.running.is_empty()
    }

    pub fn clear(&self) {
        let mut queue = self.shared.lock();
        queue.urgent.clear();
        queue.background.clear();
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        let mut queue = self.shared.lock();
        queue.closed = true;
        queue.urgent.clear();
        queue.background.clear();
        drop(queue);
        self.shared.wake.notify_all();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> Option<Job> {
        let mut queue = self.lock();
        loop {
            if queue.closed {
                return None;
            }
            while let Some(job) = queue.urgent.pop_front().or_else(|| queue.background.pop_front()) {
                if queue.running.insert((job.id.clone(), job.level)) {
                    return Some(job);
                }
            }
            queue = self.wake.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn finish(&self, job: &Job) {
        self.lock().running.remove(&(job.id.clone(), job.level));
    }
}

fn make(cache: &Cache, job: &Job) -> anyhow::Result<Pictures> {
    let sharp = cache.picture(&job.id, &job.source, job.level)?;
    let micro = decode::shrink(&sharp, MICRO);
    Ok(Pictures { sharp, micro })
}

/// The grid must win every contest for the processor, or scrolling would stutter while thumbnails are made.
pub(crate) fn lower_priority() {
    #[cfg(windows)]
    // SAFETY: changes only the calling thread's scheduling priority, through its pseudo-handle.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Every preview of a library in one file: reading one file at startup is far faster than thousands.
/// The format is the magic, then for each preview: id length (u8), id, JPEG length (u32 LE), JPEG.
pub fn read_pack(path: &Path) -> anyhow::Result<Vec<(String, Bgra)>> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mut rest = bytes.strip_prefix(PACK_MAGIC.as_slice()).context("not a preview pack")?;
    let mut records = Vec::new();
    while !rest.is_empty() {
        let (&id_len, tail) = rest.split_first().context("a cut-off preview pack")?;
        let (id, tail) = tail.split_at_checked(id_len as usize).context("a cut-off preview pack")?;
        let (len, tail) = tail.split_at_checked(4).context("a cut-off preview pack")?;
        let len = u32::from_le_bytes(len.try_into()?) as usize;
        let (jpeg, tail) = tail.split_at_checked(len).context("a cut-off preview pack")?;
        records.push((std::str::from_utf8(id)?.to_string(), jpeg));
        rest = tail;
    }
    records.into_par_iter().map(|(id, jpeg)| Ok((id, decode::decode_jpeg(jpeg)?))).collect()
}

pub fn write_pack<'a>(path: &Path, previews: &[(&'a str, u32, u32, &'a [u8])]) -> anyhow::Result<()> {
    let encoded: Vec<Vec<u8>> = previews
        .par_iter()
        .map(|&(id, width, height, pixels)| {
            if id.len() > u8::MAX as usize {
                bail!("the id {id:?} is too long for a preview pack");
            }
            let mut record = vec![id.len() as u8];
            record.extend_from_slice(id.as_bytes());
            let jpeg = encode_jpeg(&Bgra { width, height, pixels: pixels.to_vec() }, MICRO_QUALITY)?;
            record.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
            record.extend_from_slice(&jpeg);
            Ok(record)
        })
        .collect::<anyhow::Result<_>>()?;
    let mut bytes = PACK_MAGIC.to_vec();
    encoded.iter().for_each(|record| bytes.extend_from_slice(record));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let partial = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&partial, &bytes)?;
    fs::rename(&partial, path).inspect_err(|_| {
        let _ = fs::remove_file(&partial);
    })?;
    Ok(())
}

fn encode_jpeg(picture: &Bgra, quality: u8) -> anyhow::Result<Vec<u8>> {
    let rgb: Vec<u8> =
        picture.pixels.as_chunks::<4>().0.iter().flat_map(|pixel| [pixel[2], pixel[1], pixel[0]]).collect();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode(
        &rgb,
        picture.width,
        picture.height,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    fn source(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        let path = dir.join(name);
        image::RgbaImage::from_pixel(width, height, image::Rgba([200, 100, 50, 255])).save(&path).unwrap();
        path
    }

    #[test]
    fn a_thumbnail_is_made_once_then_read_from_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("cache"));
        let original = source(dir.path(), "a.png", 800, 400);
        let made = cache.picture("a", &original, Level::Small).unwrap();
        assert!(made.width * made.height <= 224 * 224);
        assert!(made.width.abs_diff(made.height * 2) <= 1);
        fs::remove_file(&original).unwrap();
        let again = cache.picture("a", &original, Level::Small).unwrap();
        assert_eq!((again.width, again.height), (made.width, made.height));
        cache.remove("a").unwrap();
        assert!(cache.picture("a", &original, Level::Small).is_err());
    }

    #[test]
    fn a_small_thumbnail_comes_from_a_large_one_when_there_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let original = source(dir.path(), "b.png", 1000, 1000);
        cache.picture("b", &original, Level::Large).unwrap();
        fs::remove_file(&original).unwrap();
        let small = cache.picture("b", &original, Level::Small).unwrap();
        assert_eq!((small.width, small.height), (224, 224));
    }

    #[test]
    fn the_level_is_the_smallest_that_fills_the_tile() {
        assert_eq!(Level::for_width(168.), Level::Small);
        assert_eq!(Level::for_width(246.), Level::Small);
        assert_eq!(Level::for_width(252.), Level::Medium);
        assert_eq!(Level::for_width(400.), Level::Large);
        assert_eq!(Level::for_width(2000.), Level::Large);
    }

    #[test]
    fn the_loader_delivers_urgent_work_and_reports_failures() {
        let dir = tempfile::tempdir().unwrap();
        let original = source(dir.path(), "c.png", 300, 300);
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        let loader = Loader::start(Cache::new(dir.path().join("cache")), move |loaded| {
            let _ = sender.lock().unwrap().send(loaded);
        })
        .unwrap();
        loader.prioritize(vec![
            Job { id: "c".into(), source: original, level: Level::Small },
            Job { id: "missing".into(), source: dir.path().join("nope.png"), level: Level::Small },
        ]);
        let mut results: Vec<Loaded> =
            (0..2).map(|_| receiver.recv_timeout(Duration::from_secs(10)).unwrap()).collect();
        results.sort_by(|a, b| a.id.cmp(&b.id));
        let pictures = results[0].result.as_ref().unwrap();
        assert!(pictures.micro.width * pictures.micro.height <= 48 * 48);
        assert!(results[1].result.is_err());
    }

    #[test]
    fn previews_round_trip_through_a_pack() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.bin");
        let pixels = [10u8, 20, 30, 255].repeat(6 * 4);
        write_pack(&path, &[("one", 6, 4, &pixels), ("two", 6, 4, &pixels)]).unwrap();
        let read = read_pack(&path).unwrap();
        assert_eq!(read.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!((read[1].1.width, read[1].1.height), (6, 4));
        fs::write(&path, &fs::read(&path).unwrap()[..20]).unwrap();
        assert!(read_pack(&path).is_err());
    }
}
