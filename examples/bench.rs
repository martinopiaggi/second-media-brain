use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use anyhow::Context;
use second_media_brain::{
    catalog,
    thumbs::{Cache, Job, Level, Loader},
};

/// How long the library takes to open, and how fast thumbnails come: `cargo run --release --example bench [library]`.
/// Run it twice: the first run may be making the cache, the second reads it.
fn main() -> anyhow::Result<()> {
    let library = match std::env::args().nth(1) {
        Some(path) => PathBuf::from(path),
        None => catalog::default_library().context("pass a library folder")?,
    };
    let started = Instant::now();
    let catalog = catalog::load(&library, None)?;
    println!(
        "catalog: {} items, {} folders in {} ms",
        catalog.tiles.len(),
        catalog.folders.len(),
        started.elapsed().as_millis()
    );

    let cache = Arc::new(Cache::new(Cache::default_root()).for_library(&library));
    let jobs: Vec<Job> = catalog
        .tiles
        .iter()
        .filter(|tile| tile.trashed.is_none())
        .filter_map(|tile| {
            let source = tile.thumb.clone().or_else(|| tile.file.clone())?;
            Some(Job { id: tile.id.clone(), source, level: Level::Small, cache: cache.clone(), epoch: 0 })
        })
        .collect();
    let total = jobs.len();
    let (sender, receiver) = mpsc::channel();
    let sender = Mutex::new(sender);
    let loader = Loader::start(move |loaded| {
        if let Ok(sender) = sender.lock() {
            let _ = sender.send(loaded);
        }
    })?;
    let started = Instant::now();
    loader.enqueue(jobs);
    let (mut ok, mut failed, mut bytes) = (0usize, 0usize, 0usize);
    for done in 1..=total {
        let loaded = receiver.recv_timeout(Duration::from_secs(120)).context("the loader stopped answering")?;
        match loaded.result {
            Ok(pictures) => {
                ok += 1;
                bytes += pictures.sharp.bytes();
            }
            Err(_) => failed += 1,
        }
        if done == 100 || done == total {
            let seconds = started.elapsed().as_secs_f64();
            println!("{done} thumbnails in {:.0} ms: {:.0} per second", seconds * 1000., done as f64 / seconds);
        }
    }
    println!("{ok} made, {failed} failed, {} MB decoded", bytes / (1 << 20));
    Ok(())
}
