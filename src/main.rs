mod app;

use std::{path::PathBuf, time::Instant};

use anyhow::{Context as _, bail};
use gpui::{App, Bounds, SharedString, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

fn main() {
    if let Err(err) = run() {
        eprintln!("abacus: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let args = Args::parse()?;
    let started = Instant::now();
    let catalog = abacus_desktop::load(&args.library, args.thumbs.as_deref())?;
    let loaded = started.elapsed();
    let trashed = catalog.tiles.iter().filter(|tile| tile.trashed.is_some()).count();
    let with_thumb = catalog.tiles.iter().filter(|tile| tile.thumb.is_some()).count();
    println!(
        "catalog: {} items ({} in the trash, {} with a thumbnail) from {} in {} ms",
        catalog.tiles.len(),
        trashed,
        with_thumb,
        catalog.source,
        loaded.as_millis()
    );
    let folders = abacus_desktop::list_folders(&catalog.library)?;
    println!("folders: {}", folders.len());
    if args.check {
        return Ok(());
    }

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1400.0), px(900.0)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(SharedString::from("Abacus")),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| app::Gallery::new(catalog, folders, cx));
                let focus = view.read(cx).focus_handle();
                focus.focus(window, cx);
                view
            },
        );
        if let Err(err) = opened {
            eprintln!("abacus: opening the window: {err:#}");
            cx.quit();
            return;
        }
        cx.activate(true);
    });
    Ok(())
}

struct Args {
    library: PathBuf,
    thumbs: Option<PathBuf>,
    check: bool,
}

impl Args {
    fn parse() -> anyhow::Result<Self> {
        let mut library = None;
        let mut thumbs = None;
        let mut check = false;
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--check" => check = true,
                "--thumbs" => {
                    thumbs = Some(PathBuf::from(args.next().context("--thumbs needs a folder")?));
                }
                "--help" | "-h" => {
                    println!("abacus-desktop [library] [--thumbs folder] [--check]");
                    std::process::exit(0);
                }
                other if other.starts_with('-') => bail!("unknown argument {other}"),
                other => {
                    if library.is_some() {
                        bail!("only one library folder");
                    }
                    library = Some(PathBuf::from(other));
                }
            }
        }
        let library = library
            .or_else(|| std::env::var_os("ABACUS_LIBRARY").map(PathBuf::from))
            .or_else(app::remembered_library)
            .or_else(abacus_desktop::default_library)
            .context("pass the library folder, or set ABACUS_LIBRARY")?;
        Ok(Args { library, thumbs, check })
    }
}
