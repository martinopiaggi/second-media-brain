use std::{
    collections::{HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::UNIX_EPOCH,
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
const PACK_MAGIC: &[u8; 8] = b"ABMICRO2";
/// The folder of everything cached. Rename it when originals decode differently, so every picture is made again:
/// v1 had no folder of its own, mixed up libraries and ignored EXIF orientation.
const VERSION: &str = "v2";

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

/// Which file a cached picture was made from, and which state of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    path: u64,
    size: u64,
    /// Nanoseconds since 1970.
    modified: u64,
}

impl Stamp {
    const LEN: usize = 24;

    fn to_bytes(self) -> [u8; Stamp::LEN] {
        let mut bytes = [0; Stamp::LEN];
        for (into, value) in bytes.as_chunks_mut::<8>().0.iter_mut().zip([self.path, self.size, self.modified]) {
            *into = value.to_le_bytes();
        }
        bytes
    }

    fn from_bytes(bytes: &[u8; Stamp::LEN]) -> Stamp {
        let value = |at: usize| u64::from_le_bytes(std::array::from_fn(|byte| bytes[at * 8 + byte]));
        Stamp { path: value(0), size: value(1), modified: value(2) }
    }
}

fn hash(path: &Path) -> u64 {
    path.as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3))
}

/// This device's thumbnails of one library, kept outside it so a sync tool never sees them. Each is a JPEG with its
/// `Stamp` after it.
#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
    library: PathBuf,
    folder: PathBuf,
}

impl Cache {
    /// Not of any library yet: see `for_library`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Cache { folder: root.join(VERSION), root, library: PathBuf::new() }
    }

    /// The same device's thumbnails of `library`, named after where it is: item ids repeat in copies of a library.
    /// The resolved path also gives a library one spelling where the system ignores case, and two libraries that
    /// differ only in case two names where it doesn't.
    pub fn for_library(&self, library: &Path) -> Cache {
        let place =
            library.canonicalize().or_else(|_| std::path::absolute(library)).unwrap_or_else(|_| library.to_path_buf());
        Cache {
            root: self.root.clone(),
            library: library.to_path_buf(),
            folder: self.root.join(VERSION).join(format!("{:016x}", hash(&place))),
        }
    }

    pub fn default_root() -> PathBuf {
        dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join(crate::APP_NAME).join("thumbs")
    }

    pub fn path(&self, id: &str, level: Level) -> PathBuf {
        self.folder.join(level.folder()).join(format!("{id}.jpg"))
    }

    /// The library's pack of previews.
    pub fn pack_path(&self) -> PathBuf {
        self.folder.join("previews.bin")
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
        Ok(self.stamped(id, source, level)?.0)
    }

    /// A cached thumbnail counts only if made from `source` as it is now. While `source` can't be reached, because
    /// it is still syncing or its drive is away, the last one made from it does.
    fn stamped(&self, id: &str, source: &Path, level: Level) -> anyhow::Result<(Bgra, Stamp)> {
        let path = self.source_key(source);
        let now = fs::metadata(source).map(|file| Stamp {
            path,
            size: file.len(),
            modified: file
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos() as u64),
        });
        let valid = |stamp: Stamp| now.as_ref().map_or(stamp.path == path, |now| *now == stamp);
        if let Some(cached) = self.read(id, level, valid) {
            return Ok(cached);
        }
        let bigger = Level::ALL
            .into_iter()
            .filter(|other| other.side() > level.side())
            .find_map(|other| self.read(id, other, valid));
        let (picture, stamp) = match bigger {
            Some((bigger, stamp)) => (decode::shrink(&bigger, level.fit()), stamp),
            None => {
                // Taken before decoding: if the file changes meanwhile, the thumbnail won't count next time.
                let stamp = now.with_context(|| format!("reading {}", source.display()))?;
                let mut picture = decode::decode_file(source, level.fit())?;
                decode::flatten(&mut picture, BACKDROP);
                (picture, stamp)
            }
        };
        let _ = decode::write_cache_file(&self.path(id, level), |file| {
            decode::encode_jpeg(&mut *file, &picture.pixels, picture.width, picture.height, QUALITY)?;
            Ok(file.write_all(&stamp.to_bytes())?)
        });
        Ok((picture, stamp))
    }

    /// Originals are named by their place in the library, so it can be opened by another spelling of its path.
    fn source_key(&self, source: &Path) -> u64 {
        match source.strip_prefix(&self.library) {
            Ok(inside) => hash(inside),
            Err(_) => hash(&std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf())),
        }
    }

    fn read(&self, id: &str, level: Level, valid: impl Fn(Stamp) -> bool) -> Option<(Bgra, Stamp)> {
        let path = self.path(id, level);
        let bytes = fs::read(&path).ok()?;
        let (jpeg, stamp) = bytes.split_last_chunk::<{ Stamp::LEN }>()?;
        let stamp = Stamp::from_bytes(stamp);
        if !valid(stamp) {
            return None;
        }
        match decode::decode_jpeg(jpeg) {
            Ok(picture) => Some((picture, stamp)),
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
    pub cache: Arc<Cache>,
    /// Comes back in `Loaded`, so whoever asked can tell an answer that is out of date.
    pub epoch: u64,
}

impl Job {
    fn key(&self) -> (String, Level, u64) {
        (self.id.clone(), self.level, self.epoch)
    }

    pub fn run(&self) -> Loaded {
        let result = self
            .cache
            .stamped(&self.id, &self.source, self.level)
            .map(|(sharp, stamp)| Pictures { micro: decode::shrink(&sharp, MICRO), sharp, stamp })
            .map_err(|err| format!("{err:#}"));
        Loaded { id: self.id.clone(), level: self.level, epoch: self.epoch, result }
    }
}

pub struct Loaded {
    pub id: String,
    pub level: Level,
    pub epoch: u64,
    pub result: Result<Pictures, String>,
}

pub struct Pictures {
    pub sharp: Bgra,
    pub micro: Bgra,
    pub stamp: Stamp,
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
    /// With the epoch, or a job would be dropped for one whose answer is no longer wanted.
    running: HashSet<(String, Level, u64)>,
    closed: bool,
}

impl Loader {
    /// `deliver` runs on the worker threads, once per finished job.
    pub fn start(deliver: impl Fn(Loaded) + Send + Sync + 'static) -> io::Result<Loader> {
        let shared = Arc::new(Shared::default());
        let deliver = Arc::new(deliver);
        // Opening a file the first time can wait on a virus scanner for milliseconds, so more threads than cores
        // would help reading; decoding is what keeps them to the cores there are.
        let workers = thread::available_parallelism().map_or(4, |count| count.get()).saturating_sub(2).clamp(2, 24);
        let mut started = 0;
        let mut failure = None;
        for index in 0..workers {
            let (shared, deliver) = (shared.clone(), deliver.clone());
            let spawned = thread::Builder::new().name(format!("thumbs-{index}")).spawn(move || {
                lower_priority();
                while let Some(job) = shared.next() {
                    let loaded = job.run();
                    shared.finish(&job);
                    deliver(loaded);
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
                if queue.running.insert(job.key()) {
                    return Some(job);
                }
            }
            queue = self.wake.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn finish(&self, job: &Job) {
        self.lock().running.remove(&job.key());
    }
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
/// The format is the magic, then for each preview: id length (u8), id, stamp, JPEG length (u32 LE), JPEG.
pub fn read_pack(path: &Path) -> anyhow::Result<Vec<(String, Stamp, Bgra)>> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mut rest = bytes.strip_prefix(PACK_MAGIC.as_slice()).context("not a preview pack")?;
    let mut records = Vec::new();
    while !rest.is_empty() {
        let (&id_len, tail) = rest.split_first().context("a cut-off preview pack")?;
        let (id, tail) = tail.split_at_checked(id_len as usize).context("a cut-off preview pack")?;
        let (stamp, tail) = tail.split_first_chunk().context("a cut-off preview pack")?;
        let (&len, tail) = tail.split_first_chunk().context("a cut-off preview pack")?;
        let len = u32::from_le_bytes(len) as usize;
        let (jpeg, tail) = tail.split_at_checked(len).context("a cut-off preview pack")?;
        records.push((std::str::from_utf8(id)?.to_string(), Stamp::from_bytes(stamp), jpeg));
        rest = tail;
    }
    records.into_par_iter().map(|(id, stamp, jpeg)| Ok((id, stamp, decode::decode_jpeg(jpeg)?))).collect()
}

pub fn write_pack(path: &Path, previews: &[(&str, Stamp, u32, u32, &[u8])]) -> anyhow::Result<()> {
    let encoded = previews
        .par_iter()
        .map(|&(id, stamp, width, height, pixels)| {
            if id.len() > u8::MAX as usize {
                bail!("the id {id:?} is too long for a preview pack");
            }
            let mut jpeg = Vec::new();
            decode::encode_jpeg(&mut jpeg, pixels, width, height, MICRO_QUALITY)?;
            Ok((id, stamp, jpeg))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    decode::write_cache_file(path, |file| {
        file.write_all(PACK_MAGIC)?;
        for (id, stamp, jpeg) in encoded {
            file.write_all(&[id.len() as u8])?;
            file.write_all(id.as_bytes())?;
            file.write_all(&stamp.to_bytes())?;
            file.write_all(&u32::try_from(jpeg.len())?.to_le_bytes())?;
            file.write_all(&jpeg)?;
        }
        Ok(())
    })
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
        let loader = Loader::start(move |loaded| {
            let _ = sender.lock().unwrap().send(loaded);
        })
        .unwrap();
        let cache = Arc::new(Cache::new(dir.path().join("cache")));
        let job = |id: &str, source: PathBuf| Job {
            id: id.into(),
            source,
            level: Level::Small,
            cache: cache.clone(),
            epoch: 7,
        };
        loader.prioritize(vec![job("c", original), job("missing", dir.path().join("nope.png"))]);
        let mut results: Vec<Loaded> =
            (0..2).map(|_| receiver.recv_timeout(Duration::from_secs(10)).unwrap()).collect();
        results.sort_by(|a, b| a.id.cmp(&b.id));
        let pictures = results[0].result.as_ref().unwrap();
        assert!(pictures.micro.width * pictures.micro.height <= 48 * 48);
        assert!(results[1].result.is_err());
        assert!(results.iter().all(|loaded| loaded.epoch == 7));
    }

    #[test]
    fn a_job_is_not_dropped_for_an_outdated_one_still_running() {
        let cache = Arc::new(Cache::new("unused"));
        let job =
            |epoch| Job { id: "a".into(), source: "a.png".into(), level: Level::Small, cache: cache.clone(), epoch };
        let shared = Shared::default();
        shared.lock().background.extend([job(1), job(1), job(2)]);
        assert_eq!(shared.next().unwrap().epoch, 1);
        assert_eq!(shared.next().unwrap().epoch, 2, "the twin of the running job is dropped, the newer one isn't");
        shared.finish(&job(1));
        assert_eq!(shared.lock().running.len(), 1);
    }

    fn is_red(picture: &Bgra) -> bool {
        picture.pixels[2] > 200 && picture.pixels[1] < 60
    }

    fn paint(path: &Path, rgb: [u8; 3], side: u32) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(side, side, image::Rgb(rgb)).save(path).unwrap();
    }

    #[test]
    fn libraries_that_share_an_id_do_not_share_its_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let device = Cache::new(dir.path().join("cache"));
        let (red, yellow) = (dir.path().join("a"), dir.path().join("b"));
        paint(&red.join("files/frame.png"), [230, 20, 20], 60);
        paint(&yellow.join("files/frame.png"), [230, 220, 20], 60);
        let (a, b) = (device.for_library(&red), device.for_library(&yellow));
        for level in Level::ALL {
            assert!(is_red(&a.picture("frame_01", &red.join("files/frame.png"), level).unwrap()));
            assert!(!is_red(&b.picture("frame_01", &yellow.join("files/frame.png"), level).unwrap()));
        }
        assert_ne!(a.pack_path(), b.pack_path());
        fs::remove_file(yellow.join("files/frame.png")).unwrap();
        a.remove("frame_01").unwrap();
        assert!(b.picture("frame_01", &yellow.join("files/frame.png"), Level::Small).is_ok(), "only A's was removed");
    }

    #[test]
    fn a_library_has_one_cache_however_its_path_is_spelled() {
        let dir = tempfile::tempdir().unwrap();
        let device = Cache::new(dir.path().join("cache"));
        let (upper, lower) = (dir.path().join("Media"), dir.path().join("media"));
        fs::create_dir_all(upper.join("files")).unwrap();
        let ignores_case = lower.exists();
        fs::create_dir_all(&lower).unwrap();
        let same = device.for_library(&upper).pack_path() == device.for_library(&lower).pack_path();
        assert_eq!(same, ignores_case);
        let detour = upper.join("files/..");
        assert_eq!(device.for_library(&upper).pack_path(), device.for_library(&detour).pack_path());
        paint(&upper.join("files/a.png"), [230, 20, 20], 60);
        device.for_library(&upper).picture("a", &upper.join("files/a.png"), Level::Small).unwrap();
        fs::remove_file(upper.join("files/a.png")).unwrap();
        assert!(device.for_library(&detour).picture("a", &detour.join("files/a.png"), Level::Small).is_ok());
    }

    #[test]
    fn a_thumbnail_of_another_source_does_not_count() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("cache")).for_library(dir.path());
        let (one, two) = (dir.path().join("one.png"), dir.path().join("two.png"));
        paint(&one, [230, 20, 20], 60);
        assert!(is_red(&cache.picture("a", &one, Level::Large).unwrap()));
        assert!(cache.picture("a", &two, Level::Small).is_err(), "the other file is missing, not red");
        paint(&two, [20, 220, 20], 60);
        assert!(!is_red(&cache.picture("a", &two, Level::Small).unwrap()));
        // Replaced in place: another size, so it doesn't depend on how fine the file system's clock is.
        paint(&two, [230, 20, 20], 90);
        assert!(is_red(&cache.picture("a", &two, Level::Small).unwrap()));
        fs::remove_file(&two).unwrap();
        assert!(is_red(&cache.picture("a", &two, Level::Small).unwrap()), "an original that is away keeps its picture");
    }

    #[test]
    fn thumbnails_of_older_versions_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let sideways = Bgra { width: 8, height: 4, pixels: [20, 20, 230, 255].repeat(32) };
        decode::write_jpeg(&dir.path().join("a224/a.jpg"), &sideways, QUALITY).unwrap();
        assert!(cache.picture("a", &dir.path().join("gone.png"), Level::Small).is_err());
        // Even in the right place, a picture without a stamp says nothing about where it is from.
        decode::write_jpeg(&cache.path("a", Level::Small), &sideways, QUALITY).unwrap();
        assert!(cache.picture("a", &dir.path().join("gone.png"), Level::Small).is_err());
        let pack = dir.path().join("previews.bin");
        fs::write(&pack, b"ABMICRO1").unwrap();
        assert!(read_pack(&pack).is_err());
    }

    #[test]
    fn previews_round_trip_through_a_pack() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.bin");
        let pixels = [10u8, 20, 30, 255].repeat(6 * 4);
        let stamp = |size| Stamp { path: 1, size, modified: 3 };
        write_pack(&path, &[("one", stamp(1), 6, 4, &pixels), ("two", stamp(2), 6, 4, &pixels)]).unwrap();
        let read = read_pack(&path).unwrap();
        assert_eq!(read.iter().map(|(id, _, _)| id.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!((read[0].1, read[1].1), (stamp(1), stamp(2)));
        assert_eq!((read[1].2.width, read[1].2.height), (6, 4));
        assert!(read[1].2.pixels[..3].iter().zip([10u8, 20, 30]).all(|(got, want)| got.abs_diff(want) < 6));
        write_pack(&path, &[("new", stamp(1), 6, 4, &pixels)]).unwrap();
        assert_eq!(read_pack(&path).unwrap()[0].0, "new");
        fs::write(&path, &fs::read(&path).unwrap()[..20]).unwrap();
        assert!(read_pack(&path).is_err());
    }
}
