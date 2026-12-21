use std::time::Instant;

use anyhow::Context;
use second_media_brain::{
    catalog,
    decode::{Fit, decode_file},
};

/// Decodes what the library's images can't show by themselves (videos, AVIF, SVG) and reports what fails.
fn main() -> anyhow::Result<()> {
    let library = catalog::default_library().context("set SECOND_MEDIA_BRAIN_LIBRARY to a library folder")?;
    let catalog = catalog::load(&library, None)?;
    let (mut ok, mut failed) = (0, 0);
    for tile in catalog.tiles.iter().filter(|tile| tile.trashed.is_none()) {
        let Some(file) = &tile.file else { continue };
        if !(tile.kind == "video" || matches!(tile.ext.as_str(), "avif" | "svg")) {
            continue;
        }
        let started = Instant::now();
        match decode_file(file, Fit::Edge(256)) {
            Ok(picture) => {
                ok += 1;
                if ok <= 3 {
                    println!(
                        "ok {} {}x{} in {} ms",
                        tile.ext,
                        picture.width,
                        picture.height,
                        started.elapsed().as_millis()
                    );
                }
            }
            Err(err) => {
                failed += 1;
                println!("FAIL {} {} {err:#}", tile.id, tile.ext);
            }
        }
    }
    println!("ok {ok}, failed {failed}");
    Ok(())
}
