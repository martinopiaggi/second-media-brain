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
    thumbs::{self, Cache, Job, Level, Loaded, Loader, Stamp},
};
use smallvec::SmallVec;

/// Every item's thumbnail, as the GPU wants it. Each item keeps a tiny preview so no tile is ever blank; sharp
/// thumbnails fill a memory budget, those on screen and about to be first, the least recently seen leaving first.
pub struct Thumbs {
    /// The open library's.
    cache: Arc<Cache>,
    loader: Option<Loader>,
    sharp: HashMap<String, Sharp>,
    micro: HashMap<String, Micro>,
    failed: HashSet<String>,
    queued: HashSet<(String, Level)>,
    /// What each item's picture was last asked from, to ask again.
    sources: HashMap<String, (PathBuf, Level)>,
    wanted: HashMap<String, Request>,
    bytes: usize,
    budget: usize,
    frame: u64,
    /// Bumped whenever thumbnails arrive, so a view can tell its plan is out of date.
    pub generation: u64,
    /// Bumped whenever answers under way may have become wrong. Each job carries the epoch it was asked in.
    epoch: u64,
    /// The epoch the library was opened in: nothing older is about it.
    opened: u64,
    /// The epoch of the last retry, or of opening the library: older answers say nothing about the files now.
    retried: u64,
    /// The epoch each item that went or got another picture did so in.
    changed: HashMap<String, u64>,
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

struct Micro {
    image: Arc<RenderImage>,
    stamp: Stamp,
}

struct Sharp {
    image: Arc<RenderImage>,
    stamp: Stamp,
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
        let cache = Arc::new(Cache::new(root).for_library(library));
        let (sender, mut receiver) = mpsc::unbounded::<Loaded>();
        // Even dropping the last sender on a worker thread wakes GPUI's single-threaded test scheduler.
        let loader = if cfg!(test) {
            None
        } else {
            Loader::start(move |loaded| {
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
            cache,
            loader,
            sharp: HashMap::new(),
            micro: HashMap::new(),
            failed: HashSet::new(),
            queued: HashSet::new(),
            sources: HashMap::new(),
            wanted: HashMap::new(),
            bytes: 0,
            budget: memory_budget(),
            frame: 0,
            generation: 0,
            epoch: 0,
            opened: 0,
            retried: 0,
            changed: HashMap::new(),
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
        self.sharp(id).or_else(|| self.micro.get(id).map(|micro| &micro.image))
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
            self.sources.insert(tile.id.clone(), (source.to_owned(), level));
            jobs.push(self.job(tile.id.clone(), source.to_owned(), level));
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
                self.sources.insert(tile.id.clone(), (source.to_owned(), level));
                jobs.push(self.job(tile.id.clone(), source.to_owned(), level));
            }
        }
        if let Some(loader) = &self.loader {
            loader.enqueue(jobs);
        }
    }

    fn job(&self, id: String, source: PathBuf, level: Level) -> Job {
        Job { id, source, level, cache: self.cache.clone(), epoch: self.epoch }
    }

    /// Looks at every original again, as one may have arrived or been replaced: those on screen first, once the grid
    /// plans again. What is shown stays until there is something else to show.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.retried = self.epoch;
        self.failed.clear();
        self.wanted.clear();
        self.queued = self.sources.iter().map(|(id, (_, level))| (id.clone(), *level)).collect();
        if let Some(loader) = &self.loader {
            loader.clear();
            loader.enqueue(
                self.sources.iter().map(|(id, (source, level))| self.job(id.clone(), source.clone(), *level)).collect(),
            );
        }
        self.generation += 1;
        cx.notify();
    }

    /// Makes the thumbnails of items that have another picture now, as big as they were.
    pub fn replace<'a>(&mut self, tiles: impl IntoIterator<Item = &'a Tile>) {
        let tiles: Vec<_> = tiles
            .into_iter()
            .map(|tile| (tile, self.sources.get(&tile.id).map_or(Level::Small, |&(_, level)| level)))
            .collect();
        let ids: Vec<String> = tiles.iter().map(|(tile, _)| tile.id.clone()).collect();
        self.forget(&ids);
        self.warm(tiles);
    }

    /// An image another view decoded, to be freed on the GPU with the next frame.
    pub fn discard(&mut self, image: Arc<RenderImage>) {
        self.doomed.push(image);
    }

    /// Lets go of items that are gone, and of what is still being made for them.
    pub fn forget(&mut self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        self.epoch += 1;
        self.generation += 1;
        let gone: HashSet<&String> = ids.iter().collect();
        self.queued.retain(|(id, _)| !gone.contains(id));
        for id in ids {
            self.changed.insert(id.clone(), self.epoch);
            self.failed.remove(id);
            self.wanted.remove(id);
            self.sources.remove(id);
            if let Some(sharp) = self.sharp.remove(id) {
                self.bytes -= sharp.bytes;
                self.doomed.push(sharp.image);
            }
            if let Some(micro) = self.micro.remove(id) {
                self.doomed.push(micro.image);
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
        self.doomed.extend(self.micro.drain().map(|(_, micro)| micro.image));
        self.failed.clear();
        self.queued.clear();
        self.sources.clear();
        self.wanted.clear();
        self.changed.clear();
        self.bytes = 0;
        self.unsaved = false;
        self.epoch += 1;
        self.opened = self.epoch;
        self.retried = self.epoch;
        self.generation += 1;
        self.cache = Arc::new(self.cache.for_library(library));
        self.read_pack(cx);
        cx.notify();
    }

    /// Whether an answer asked for in `epoch` is still about the item's picture.
    fn is_current(&self, id: &str, epoch: u64) -> bool {
        epoch >= self.opened && self.changed.get(id).is_none_or(|&changed| epoch >= changed)
    }

    fn absorb(&mut self, batch: Vec<Loaded>, cx: &mut Context<Self>) {
        for loaded in batch {
            if loaded.epoch < self.retried || !self.is_current(&loaded.id, loaded.epoch) {
                continue;
            }
            match loaded.result {
                Ok(pictures) => {
                    self.failed.remove(&loaded.id);
                    let stamp = pictures.stamp;
                    if self.micro.get(&loaded.id).is_none_or(|micro| micro.stamp != stamp)
                        && let Some(image) = to_image(pictures.micro)
                    {
                        let old = self.micro.insert(loaded.id.clone(), Micro { image, stamp });
                        self.doomed.extend(old.map(|micro| micro.image));
                        self.unsaved = true;
                    }
                    // The original was replaced: whatever its size, what is shown is of the one before.
                    let outdated = self.sharp.get(&loaded.id).is_some_and(|sharp| sharp.stamp != stamp);
                    let current = self.sharp.get(&loaded.id).map(|sharp| sharp.level);
                    let wanted = self.wanted.get(&loaded.id).map(|request| request.level);
                    let better = current.is_none() || (wanted == Some(loaded.level) && current != wanted);
                    let fits = wanted.is_some() || self.bytes + pictures.sharp.bytes() <= self.budget;
                    if outdated || (better && fits) {
                        self.insert_sharp(loaded.id, pictures.sharp, loaded.level, stamp);
                    }
                }
                // Not tried again until a retry, or a missing file would be read again whenever it scrolls by; a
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

    fn insert_sharp(&mut self, id: String, picture: Bgra, level: Level, stamp: Stamp) {
        let bytes = picture.bytes();
        let Some(image) = to_image(picture) else { return };
        let fresh = Sharp { image, stamp, level, used: self.frame, bytes };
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
        let path = self.cache.pack_path();
        let epoch = self.epoch;
        let task = cx.background_executor().spawn(async move {
            let previews = thumbs::read_pack(&path)?;
            anyhow::Ok(
                previews
                    .into_iter()
                    .filter_map(|(id, stamp, picture)| Some((id, Micro { image: to_image(picture)?, stamp })))
                    .collect::<Vec<_>>(),
            )
        });
        cx.spawn(async move |this, cx| {
            // No pack yet, or a damaged one: previews come with the thumbnails and the pack is written again.
            let Ok(previews) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                for (id, micro) in previews {
                    if this.is_current(&id, epoch) {
                        this.micro.entry(id).or_insert(micro);
                    }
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
        let previews: Vec<(String, Stamp, Arc<RenderImage>)> =
            self.micro.iter().map(|(id, micro)| (id.clone(), micro.stamp, micro.image.clone())).collect();
        let path = self.cache.pack_path();
        let task = cx.background_executor().spawn(async move {
            let entries: Vec<(&str, Stamp, u32, u32, &[u8])> = previews
                .iter()
                .filter_map(|(id, stamp, image)| {
                    let size = image.size(0);
                    Some((id.as_str(), *stamp, size.width.0 as u32, size.height.0 as u32, image.as_bytes(0)?))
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
                // Previews that came meanwhile, maybe another library's, still have to be saved.
                this.save_pack(cx);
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

    const RED: [u8; 3] = [230, 20, 20];
    const YELLOW: [u8; 3] = [230, 220, 20];

    /// The thumbnail's green, which tells the two colours apart.
    fn green(image: Option<&Arc<RenderImage>>) -> Option<u8> {
        Some(image?.as_bytes(0)?[1])
    }

    fn ask(thumbs: &Thumbs, tile: &Tile) -> Job {
        thumbs.job(tile.id.clone(), tile.picture_source().unwrap().to_owned(), Level::Small)
    }

    #[gpui::test]
    fn a_late_thumbnail_of_another_library_is_dropped(cx: &mut TestAppContext) {
        let (red, yellow) =
            (crate::app::tests::color_pictures(&[("A", RED)]), crate::app::tests::color_pictures(&[("B", YELLOW)]));
        let tile = |dir: &tempfile::TempDir| catalog::load(dir.path(), None).unwrap().tiles.remove(0);
        let (a, b) = (tile(&red), tile(&yellow));
        assert_eq!(a.id, b.id);
        let thumbs = cx.new(|cx| Thumbs::new(red.path(), cx));
        thumbs.update(cx, |thumbs, cx| {
            let first = ask(thumbs, &a);
            thumbs.absorb(vec![first.run()], cx);
            assert!(green(thumbs.sharp(&a.id)).unwrap() < 60);
            thumbs.switch(yellow.path(), cx);
            assert!(thumbs.picture(&b.id).is_none());
            thumbs.absorb(vec![first.run()], cx);
            assert!(thumbs.picture(&b.id).is_none(), "the first library's picture came late");
            let second = ask(thumbs, &b);
            thumbs.absorb(vec![second.run(), first.run()], cx);
            assert!(green(thumbs.sharp(&b.id)).unwrap() > 180);
            assert!(green(thumbs.micro.get(&b.id).map(|micro| &micro.image)).unwrap() > 180);
            // Back in the first one, answers from the first time it was open are still late.
            thumbs.switch(red.path(), cx);
            thumbs.absorb(vec![first.run(), second.run()], cx);
            assert!(thumbs.picture(&a.id).is_none());
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_late_thumbnail_of_a_forgotten_item_is_dropped(cx: &mut TestAppContext) {
        let dir = crate::app::tests::color_pictures(&[("One", RED), ("Two", YELLOW)]);
        let tiles = catalog::load(dir.path(), None).unwrap().tiles;
        let thumbs = cx.new(|cx| Thumbs::new(dir.path(), cx));
        thumbs.update(cx, |thumbs, cx| {
            thumbs.warm(tiles.iter().map(|tile| (tile, Level::Small)));
            let jobs = [ask(thumbs, &tiles[0]), ask(thumbs, &tiles[1])];
            thumbs.forget(&[tiles[0].id.clone()]);
            thumbs.absorb(jobs.iter().map(Job::run).collect(), cx);
            assert!(thumbs.picture(&tiles[0].id).is_none());
            assert!(thumbs.picture(&tiles[1].id).is_some(), "the other item's is as good as before");
            thumbs.replace([&tiles[0]]);
            assert!(thumbs.queued.contains(&(tiles[0].id.clone(), Level::Small)));
            let again = ask(thumbs, &tiles[0]);
            thumbs.absorb(vec![again.run()], cx);
            assert!(thumbs.picture(&tiles[0].id).is_some());
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_retry_finds_originals_that_arrived_or_were_replaced(cx: &mut TestAppContext) {
        let dir = crate::app::tests::color_pictures(&[("One", RED), ("Two", RED)]);
        let tiles = catalog::load(dir.path(), None).unwrap().tiles;
        let (late, replaced) = (&tiles[0], &tiles[1]);
        let original = late.file.clone().unwrap();
        let bytes = std::fs::read(&original).unwrap();
        std::fs::remove_file(&original).unwrap();
        let thumbs = cx.new(|cx| Thumbs::new(dir.path(), cx));
        thumbs.update(cx, |thumbs, cx| {
            thumbs.warm(tiles.iter().map(|tile| (tile, Level::Small)));
            let before = ask(thumbs, late).run();
            thumbs.absorb(vec![ask(thumbs, late).run(), ask(thumbs, replaced).run()], cx);
            assert!(thumbs.has_failed(&late.id));
            thumbs.plan([(late, Level::Small)]);
            assert!(thumbs.wanted.is_empty(), "not read again whenever it scrolls by");

            std::fs::write(&original, bytes).unwrap();
            image::RgbImage::from_pixel(70, 50, image::Rgb(YELLOW)).save(replaced.file.as_ref().unwrap()).unwrap();
            let generation = thumbs.generation;
            thumbs.retry(cx);
            assert_ne!(thumbs.generation, generation, "so the grid plans again");
            assert_eq!(thumbs.queued.len(), 2);
            assert!(thumbs.picture(&replaced.id).is_some(), "shown until there is another");
            thumbs.absorb(vec![before], cx);
            assert!(!thumbs.has_failed(&late.id), "that it was missing before says nothing now");
            thumbs.plan([(late, Level::Small)]);
            assert!(thumbs.wanted.contains_key(&late.id));

            thumbs.absorb(vec![ask(thumbs, late).run(), ask(thumbs, replaced).run()], cx);
            assert!(thumbs.sharp(&late.id).is_some());
            assert!(green(thumbs.sharp(&replaced.id)).unwrap() > 180);
            assert!(green(thumbs.micro.get(&replaced.id).map(|micro| &micro.image)).unwrap() > 180);
            assert_eq!(thumbs.bytes, thumbs.sharp.values().map(|sharp| sharp.bytes).sum::<usize>());
        });
        cx.run_until_parked();
    }
}
