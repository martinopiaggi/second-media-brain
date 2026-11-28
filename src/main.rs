mod app;

use std::{path::PathBuf, time::Instant};

use abacus_desktop::catalog;
use anyhow::{Context as _, bail};
use gpui::{App, Bounds, Focusable, SharedString, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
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
    let catalog = catalog::load(&args.library, args.thumbs.as_deref())?;
    let trashed = catalog.tiles.iter().filter(|tile| tile.trashed.is_some()).count();
    println!(
        "catalog: {} items ({trashed} in the trash) and {} folders from {} in {} ms",
        catalog.tiles.len(),
        catalog.folders.len(),
        catalog.source,
        started.elapsed().as_millis()
    );
    if args.check {
        return Ok(());
    }

    application().run(move |cx: &mut App| {
        cx.bind_keys(app::input_bindings());
        let bounds = Bounds::centered(None, size(px(1440.), px(920.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.), px(560.))),
                titlebar: Some(TitlebarOptions { title: Some(SharedString::from("Abacus")), ..Default::default() }),
                ..Default::default()
            },
            |window, cx| {
                let gallery = cx.new(|cx| app::Gallery::new(catalog, window, cx));
                gallery.read(cx).focus_handle(cx).focus(window, cx);
                gallery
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
                "--thumbs" => thumbs = Some(PathBuf::from(args.next().context("--thumbs needs a folder")?)),
                "--help" | "-h" => {
                    println!("abacus-desktop [library] [--thumbs folder] [--check]");
                    std::process::exit(0);
                }
                other if other.starts_with('-') => bail!("unknown argument {other}"),
                other if library.is_some() => bail!("only one library folder, not also {other}"),
                other => library = Some(PathBuf::from(other)),
            }
        }
        let library = library
            .or_else(|| std::env::var_os("ABACUS_LIBRARY").map(PathBuf::from))
            .or_else(app::remembered_library)
            .or_else(catalog::default_library)
            .context("pass the library folder, or set ABACUS_LIBRARY")?;
        Ok(Args { library, thumbs, check })
    }
}
