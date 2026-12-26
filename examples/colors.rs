use std::time::Instant;

use anyhow::Context;
use second_media_brain::{
    catalog,
    color::{self, RECOMMENDED},
    thumbs::Cache,
};

/// Measure colour indexing and count matches for each recommended swatch.
fn main() -> anyhow::Result<()> {
    let library = match std::env::args().nth(1) {
        Some(path) => path.into(),
        None => catalog::default_library().context("pass a library folder")?,
    };
    let catalog = catalog::load(&library, None)?;
    let pictures = color::Index::default().missing(&catalog.tiles);
    let started = Instant::now();
    let count = pictures.len();
    let made = color::index(pictures, &Cache::new(Cache::default_root()).for_library(&library))?;
    println!("read the colours of {} of {count} pictures in {} ms", made.len(), started.elapsed().as_millis());

    for code in RECOMMENDED {
        let lab = color::oklab(color::parse(code).context("a recommended colour")?);
        let matches = made.iter().filter(|(_, h)| h.score(lab) >= color::MIN_SCORE).count();
        println!("{code}: {matches} matches");
    }
    Ok(())
}
