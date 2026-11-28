use std::time::Instant;

/// Decodes what the library's images can't show by themselves (videos, AVIF, SVG) and reports what fails.
fn main() -> anyhow::Result<()> {
    let library = abacus_desktop::default_library().expect("library");
    let catalog = abacus_desktop::load(&library, None)?;
    let (mut ok, mut failed) = (0, 0);
    for tile in catalog.tiles.iter().filter(|tile| tile.trashed.is_none()) {
        let Some(file) = &tile.file else { continue };
        if !(tile.kind == "video" || matches!(tile.ext.as_str(), "avif" | "svg")) {
            continue;
        }
        let started = Instant::now();
        match abacus_desktop::decode_path(file, 256) {
            Ok((w, h, _)) => {
                ok += 1;
                if ok <= 3 {
                    println!("ok {} {}x{} in {} ms", tile.ext, w, h, started.elapsed().as_millis());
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
