use std::{collections::HashSet, time::Instant};

use anyhow::Context;
use second_media_brain::{
    catalog,
    color::{self, Histogram, RECOMMENDED},
    thumbs::Cache,
};

/// How long reading every picture's colours takes, and, for a library in the old format whose server indexed its
/// colours, how well the matches agree with the web app's: `cargo run --release --example colors [library]`.
fn main() -> anyhow::Result<()> {
    let library = match std::env::args().nth(1) {
        Some(path) => path.into(),
        None => catalog::default_library().context("pass a library folder")?,
    };
    let catalog = catalog::load(&library, None)?;
    let pictures = color::Index::default().missing(&catalog.tiles);
    let started = Instant::now();
    let count = pictures.len();
    let made = color::index(pictures, &Cache::new(Cache::default_root()))?;
    println!("read the colours of {} of {count} pictures in {} ms", made.len(), started.elapsed().as_millis());

    let server = match server_histograms(&library) {
        Ok(server) => server,
        Err(err) => {
            println!("no colour index from a server to compare with: {err:#}");
            return Ok(());
        }
    };
    for code in RECOMMENDED {
        let lab = color::oklab(color::parse(code).context("a recommended colour")?);
        let matches = |histograms: &[(String, Histogram)]| -> HashSet<String> {
            histograms.iter().filter(|(_, h)| h.score(lab) >= color::MIN_SCORE).map(|(id, _)| id.clone()).collect()
        };
        let ours = matches(&made);
        let theirs = matches(&server);
        let both = ours.intersection(&theirs).count();
        let either = ours.union(&theirs).count().max(1);
        println!(
            "{code}: {} here, {} on the server, {both} in both ({:.0}% agreement)",
            ours.len(),
            theirs.len(),
            both as f32 * 100. / either as f32
        );
    }
    Ok(())
}

/// The server's histograms, from the `color_hist` column of an old library: `[{l, a, b, w}]` in JSON.
fn server_histograms(library: &std::path::Path) -> anyhow::Result<Vec<(String, Histogram)>> {
    let conn =
        rusqlite::Connection::open_with_flags(library.join("library.db"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut statement = conn.prepare("SELECT id, color_hist FROM items WHERE color_hist LIKE '[%'")?;
    let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, json) = row?;
        let cells: Vec<serde_json::Value> = serde_json::from_str(&json)?;
        let cells =
            cells.iter().map(|cell| ["l", "a", "b", "w"].map(|key| cell[key].as_f64().unwrap_or(0.) as f32)).collect();
        out.push((id, Histogram::from_cells(cells)));
    }
    Ok(out)
}
