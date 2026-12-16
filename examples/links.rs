use std::{collections::HashSet, path::PathBuf, sync::mpsc};

use anyhow::Context;
use second_media_brain::{catalog, links};

/// Imports the media of the X posts and web addresses in the arguments into a library, as pasting them does, and says
/// what each became: `cargo run --release --example links -- <library> <links…>`. Try it on a copy, or a new library.
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let library = PathBuf::from(args.next().context("pass a library folder, then links")?);
    let text = args.collect::<Vec<_>>().join(" ");
    let known: HashSet<String> =
        catalog::load(&library, None)?.tiles.into_iter().filter_map(|tile| tile.media_url).collect();
    let targets = links::targets(&text);
    let count = targets.len();
    let (sender, receiver) = mpsc::channel();
    links::start(targets, links::Import { root: library, known, ..links::Import::default() }, move |done| {
        let _ = sender.send(done);
    })?;
    for done in receiver.iter().take(count) {
        println!("{}: {} added, {} skipped", done.label, done.added.len(), done.skipped);
        for tile in &done.added {
            println!(
                "  {} {:?} {}x{} {} bytes, by {:?}, from {:?}",
                tile.kind,
                tile.name,
                tile.width.unwrap_or(0),
                tile.height.unwrap_or(0),
                tile.size,
                tile.author,
                tile.media_url.as_deref().unwrap_or("")
            );
        }
        if let Some(error) = done.error {
            println!("  error: {error}");
        }
    }
    Ok(())
}
