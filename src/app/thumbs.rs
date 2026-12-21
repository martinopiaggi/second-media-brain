use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures::{StreamExt, channel::mpsc};
use gpui::{App, Context, EventEmitter, RenderImage, Task, Window};
use image::{Delay, Frame, RgbaImage};
use second_media_brain::{
    catalog::Tile,
    decode::Bgra,
    thumbs::{self, Cache, Job, Level, Loaded, Loader},
};
use smallvec::SmallVec;

/// Every item's thumbnail, as the GPU wants it. Each item keeps a tiny preview so no tile is ever blank; sharp
/// thumbnails fill a memory budget, those on screen and about to be first, the least recently seen leaving first.
pub struct Thumbs {
    cache: Cache,
    loader: Option<Loader>,
    pack: PathBuf,
    sharp: HashMap<String, Sharp>,
    micro: HashMap<String, Arc<RenderImage>>,
    failed: HashSet<String>,
    queued: HashSet<(String, Level)>,
    wanted: HashMap<String, Request>,
    bytes: usize,
    budget: usize,
    frame: u64,
    /// Bumped whenever thumbnails arrive, so a view can tell its plan is out of date.
    pub generation: u64,
    /// Bumped on switching libraries, so late answers for the old one are dropped.
    library: u64,
    doomed: Vec<Arc<RenderImage>>,
    unsaved: bool,
    saving: bool,
    _receive: Task<()>,
}

#[derive(PartialEq, Eq)]
struct Request {
    level: Level,
    priority: usize,
}

struct Sharp {
    image: Arc<RenderImage>,
    level: Level,
    used: u64,
    bytes: usize,
}

pub enum ThumbsEvent {
    Failed(String),
}

impl EventEmitter<ThumbsEvent> for Thumbs {}

impl Thumbs {
    pub fn new(library: &Path, cx: &mut Context<Self>) -> Self {
        let root = if cfg!(test) { super::data_dir().join("thumbs") } else { Cache::default_root() };
        let cache = Cache::new(root);
        let (sender, mut receiver) = mpsc::unbounded::<Loaded>();
        // Even dropping the last sender on a worker thread wakes GPUI's single-threaded test scheduler.
        let loader = if cfg!(test) {
            None
        } else {
            Loader::start(cache.clone(), move |loaded| {
                let _ = sender.unbounded_send(loaded);
            })
            .map_err(|err| cx.emit(ThumbsEvent::Failed(format!("Thumbnails can't be made: {err}"))))
            .ok()
        };
        let receive = cx.spawn(async move |this, cx| {
            while let Some(first) = receiver.next().await {
                let mut batch = vec![first];
                while let Ok(more) = receiver.try_recv() {
                    batch.push(more);
                }
                if this.update(cx, |this, cx| this.absorb(batch, cx)).is_err() {
                    break;
                }
            }
        });
        let mut thumbs = Thumbs {
            pack: cache.pack_path(library),
            cache,
            loader,
            sharp: HashMap::new(),
            micro: HashMap::new(),
            failed: HashSet::new(),
            queued: HashSet::new(),
            wanted: HashMap::new(),
            bytes: 0,
            budget: memory_budget(),
            frame: 0,
            generation: 0,
            library: 0,
            doomed: Vec::new(),
            unsaved: false,
            saving: false,
            _receive: receive,
        };
        thumbs.read_pack(cx);
        thumbs
    }

    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// The sharp thumbnail, else the preview.
    pub fn picture(&self, id: &str) -> Option<&Arc<RenderImage>> {
        self.sharp(id).or_else(|| self.micro.get(id))
    }

    pub fn sharp(&self, id: &str) -> Option<&Arc<RenderImage>> {
        self.sharp.get(id).map(|sharp| &sharp.image)
    }

    /// Sharp thumbnails held, their bytes, and the budget for them.
    pub fn usage(&self) -> (usize, usize, usize) {
        (self.sharp.len(), self.bytes, self.budget)
    }

    pub fn has_failed(&self, id: &str) -> bool {
        self.failed.contains(id)
    }

    /// Starts a frame: what is drawn in it is marked as seen, and what was let go is freed on the GPU.
    /// Every window keeps its own copy of what it drew, a floating board's too: let go of them all.
    pub fn begin_frame(&mut self, window: &mut Window, cx: &mut App) {
        self.frame += 1;
        for image in self.doomed.drain(..) {
            cx.drop_image(image, Some(&mut *window));
        }
    }

    pub fn touch(&mut self, id: &str) {
        if let Some(sharp) = self.sharp.get_mut(id) {
            sharp.used = self.frame;
        }
    }

    /// What should be sharp next, most wanted first: it replaces the previous plan, so tiles that scrolled away
    /// stop costing anything.
    pub fn plan<'a>(&mut self, order: impl IntoIterator<Item = (&'a Tile, Level)>) {
        let mut wanted = HashMap::new();
        let mut jobs = Vec::new();
        for (tile, level) in order {
            if self.failed.contains(&tile.id) || self.sharp.get(&tile.id).is_some_and(|sharp| sharp.level == level) {
                continue;
            }
            let Some(source) = tile.picture_source() else { continue };
            // A tile can straddle two screens or also serve as a folder cover. Its first request wins.
            let Entry::Vacant(request) = wanted.entry(tile.id.clone()) else { continue };
            request.insert(Request { level, priority: jobs.len() });
            jobs.push(Job { id: tile.id.clone(), source: source.to_owned(), level });
        }
        if wanted != self.wanted {
            self.wanted = wanted;
            if let Some(loader) = &self.loader {
                loader.prioritize(jobs);
            }
        }
    }

    /// Queues every item once, behind whatever is urgent: previews for all, sharp thumbnails while they fit.
    pub fn warm<'a>(&mut self, tiles: impl IntoIterator<Item = (&'a Tile, Level)>) {
        let mut jobs = Vec::new();
        for (tile, level) in tiles {
            if self.failed.contains(&tile.id) || self.sharp.contains_key(&tile.id) {
                continue;
            }
            let Some(source) = tile.picture_source() else { continue };
            if self.queued.insert((tile.id.clone(), level)) {
                jobs.push(Job { id: tile.id.clone(), source: source.to_owned(), level });
            }
        }
        if let Some(loader) = &self.loader {
            loader.enqueue(jobs);
        }
    }

    /// An image another view decoded, to be freed on the GPU with the next frame.
    pub fn discard(&mut self, image: Arc<RenderImage>) {
        self.doomed.push(image);
    }

    pub fn forget(&mut self, ids: &[String]) {
        for id in ids {
            if let Some(sharp) = self.sharp.remove(id) {
                self.bytes -= sharp.bytes;
                self.doomed.push(sharp.image);
            }
            if let Some(micro) = self.micro.remove(id) {
                self.doomed.push(micro);
                self.unsaved = true;
            }
        }
    }

    /// Lets go of everything for another library.
    pub fn switch(&mut self, library: &Path, cx: &mut Context<Self>) {
        if let Some(loader) = &self.loader {
            loader.clear();
        }
        self.doomed.extend(self.sharp.drain().map(|(_, sharp)| sharp.image));
        self.doomed.extend(self.micro.drain().map(|(_, micro)| micro));
        self.failed.clear();
        self.queued.clear();
        self.wanted.clear();
        self.bytes = 0;
        self.unsaved = false;
        self.library += 1;
        self.pack = self.cache.pack_path(library);
        self.read_pack(cx);
        cx.notify();
    }

    fn absorb(&mut self, batch: Vec<Loaded>, cx: &mut Context<Self>) {
        for loaded in batch {
            match loaded.result {
                Ok(pictures) => {
                    self.failed.remove(&loaded.id);
                    if !self.micro.contains_key(&loaded.id)
                        && let Some(micro) = to_image(pictures.micro)
                    {
                        self.micro.insert(loaded.id.clone(), micro);
                        self.unsaved = true;
                    }
                    let current = self.sharp.get(&loaded.id).map(|sharp| sharp.level);
                    let wanted = self.wanted.get(&loaded.id).map(|request| request.level);
                    let better = current.is_none() || (wanted == Some(loaded.level) && current != wanted);
                    let fits = wanted.is_some() || self.bytes + pictures.sharp.bytes() <= self.budget;
                    if better && fits {
                        self.insert_sharp(loaded.id, pictures.sharp, loaded.level);
                    }
                }
                // Not tried again this session, or a missing file would be read again whenever it scrolls by; a
                // preview from the pack still shows.
                Err(_) => {
                    self.failed.insert(loaded.id);
                }
            }
        }
        self.evict();
        self.generation += 1;
        self.save_pack(cx);
        cx.notify();
    }

    fn insert_sharp(&mut self, id: String, picture: Bgra, level: Level) {
        let bytes = picture.bytes();
        let Some(image) = to_image(picture) else { return };
        let fresh = Sharp { image, level, used: self.frame, bytes };
        self.bytes += bytes;
        if let Some(old) = self.sharp.insert(id, fresh) {
            self.bytes -= old.bytes;
            self.doomed.push(old.image);
        }
    }

    /// Over the budget, the least recently seen go, down to nine tenths of it so this doesn't run every frame.
    /// Nothing drawn in the last two frames goes: the GPU may still be showing it.
    fn evict(&mut self) {
        if self.bytes <= self.budget {
            return;
        }
        let recent = self.frame.saturating_sub(1);
        let mut candidates: Vec<(u64, String)> = self
            .sharp
            .iter()
            .filter(|(id, sharp)| sharp.used < recent && !self.wanted.contains_key(*id))
            .map(|(id, sharp)| (sharp.used, id.clone()))
            .collect();
        candidates.sort_unstable();
        let goal = self.budget / 10 * 9;
        for (_, id) in candidates {
            if self.bytes <= goal {
                break;
            }
            if let Some(sharp) = self.sharp.remove(&id) {
                self.bytes -= sharp.bytes;
                self.doomed.push(sharp.image);
            }
        }
    }

    fn read_pack(&mut self, cx: &mut Context<Self>) {
        let path = self.pack.clone();
        let library = self.library;
        let task = cx.background_executor().spawn(async move {
            let previews = thumbs::read_pack(&path)?;
            anyhow::Ok(
                previews.into_iter().filter_map(|(id, picture)| Some((id, to_image(picture)?))).collect::<Vec<_>>(),
            )
        });
        cx.spawn(async move |this, cx| {
            // No pack yet, or a damaged one: previews come with the thumbnails and the pack is written again.
            let Ok(previews) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.library != library {
                    return;
                }
                for (id, image) in previews {
                    this.micro.entry(id).or_insert(image);
                }
                this.generation += 1;
                cx.notify();
            });
        })
        .detach();
    }

    /// Writes the previews once the loader has nothing left to do, so the next start shows them at once.
    fn save_pack(&mut self, cx: &mut Context<Self>) {
        let idle = self.loader.as_ref().is_some_and(Loader::is_idle);
        if !self.unsaved || self.saving || !idle {
            return;
        }
        self.unsaved = false;
        self.saving = true;
        let previews: Vec<(String, Arc<RenderImage>)> =
            self.micro.iter().map(|(id, image)| (id.clone(), image.clone())).collect();
        let path = self.pack.clone();
        let task = cx.background_executor().spawn(async move {
            let entries: Vec<(&str, u32, u32, &[u8])> = previews
                .iter()
                .filter_map(|(id, image)| {
                    let size = image.size(0);
                    Some((id.as_str(), size.width.0 as u32, size.height.0 as u32, image.as_bytes(0)?))
                })
                .collect();
            thumbs::write_pack(&path, &entries)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                if let Err(err) = result {
                    cx.emit(ThumbsEvent::Failed(format!("Couldn't save the previews: {err:#}")));
                }
            });
        })
        .detach();
    }
}

pub fn to_image(picture: Bgra) -> Option<Arc<RenderImage>> {
    to_animation(vec![(picture, Duration::ZERO)])
}

pub fn to_animation(frames: Vec<(Bgra, Duration)>) -> Option<Arc<RenderImage>> {
    let frames: SmallVec<[Frame; 1]> = frames
        .into_iter()
        .map(|(picture, delay)| {
            let buffer = RgbaImage::from_raw(picture.width, picture.height, picture.pixels)?;
            Some(Frame::from_parts(buffer, 0, 0, Delay::from_saturating_duration(delay)))
        })
        .collect::<Option<_>>()?;
    (!frames.is_empty()).then(|| Arc::new(RenderImage::new(frames)))
}

/// An eighth of the memory, between half a gigabyte and four: room for ten thousand thumbnails on a machine
/// with 32 GB. The GPU keeps a copy of the same size.
fn memory_budget() -> usize {
    const FLOOR: usize = 512 << 20;
    const CEILING: usize = 4 << 30;
    #[cfg(windows)]
    // SAFETY: GlobalMemoryStatusEx only writes the struct it is given, whose length field is set as it requires.
    let total = unsafe {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        GlobalMemoryStatusEx(&mut status).ok().map(|_| status.ullTotalPhys as usize)
    };
    // Linux: the MemTotal line of /proc/meminfo, in kB. Other systems keep the 1 GB guess.
    #[cfg(not(windows))]
    let total: Option<usize> = std::fs::read_to_string("/proc/meminfo").ok().and_then(|info| {
        let line = info.lines().find(|line| line.starts_with("MemTotal:"))?;
        let kb: usize = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb << 10)
    });
    total.map_or(1 << 30, |total| (total / 8).clamp(FLOOR, CEILING))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use second_media_brain::catalog;

    #[gpui::test]
    fn overlapping_thumbnail_requests_keep_the_first_priority(cx: &mut TestAppContext) {
        let dir = crate::app::tests::color_pictures(&[("One", [0; 3]), ("Two", [255; 3])]);
        let tiles = catalog::load(dir.path(), None).unwrap().tiles;
        let (a, b) = (&tiles[0], &tiles[1]);
        let thumbs = cx.new(|cx| Thumbs::new(dir.path(), cx));
        thumbs.update(cx, |thumbs, _| {
            thumbs.plan([(a, Level::Large), (a, Level::Large), (b, Level::Small)]);
            assert_eq!(thumbs.wanted[&a.id].priority, 0);
            assert_eq!(thumbs.wanted[&b.id].priority, 1);
            thumbs.plan([(b, Level::Small), (a, Level::Large)]);
            assert_eq!(thumbs.wanted[&b.id].priority, 0);
            thumbs.plan([(b, Level::Medium)]);
            assert_eq!(thumbs.wanted[&b.id].level, Level::Medium);
            assert!(!thumbs.wanted.contains_key(&a.id));
        });
        cx.run_until_parked();
    }
}
