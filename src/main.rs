// Release builds use the GUI subsystem, so Windows opens no console beside the window. Started from a terminal or
// by `cargo run`, which hand over their output, the app still prints to it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

use std::{io::Write, path::PathBuf, time::Instant};

use anyhow::{Context as _, bail};
use gpui::{
    App, Bounds, Pixels, SharedString, Size, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use second_media_brain::catalog;

fn main() {
    log_panics();
    if let Err(err) = run() {
        report(&format!("second-media-brain: {err:#}"));
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let args = Args::parse()?;
    let opened = args.library.as_deref().map(|library| {
        let started = Instant::now();
        let loaded = catalog::load(library, args.thumbs.as_deref());
        if let Ok(catalog) = &loaded {
            let trashed = catalog.tiles.iter().filter(|tile| tile.trashed.is_some()).count();
            println!(
                "catalog: {} items ({trashed} in the trash) and {} folders from {} in {} ms",
                catalog.tiles.len(),
                catalog.folders.len(),
                catalog.source,
                started.elapsed().as_millis()
            );
        }
        loaded
    });
    if args.check {
        opened.context("pass the library folder, or set SECOND_MEDIA_BRAIN_LIBRARY")??;
        return Ok(());
    }

    application().run(move |cx: &mut App| {
        cx.bind_keys(app::input_bindings());
        let (bounds, smallest) = window_size(cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(smallest),
                // The desktop entry's name, so Linux docks show the window under Second Media Brain's icon.
                app_id: Some("second-media-brain".into()),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("Second Media Brain")),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| app::Root::new(opened, window, cx)),
        );
        let main = match opened {
            Ok(main) => main,
            Err(err) => {
                report(&format!("second-media-brain: opening the window: {err:#}"));
                cx.quit();
                return;
            }
        };
        #[cfg(target_os = "macos")]
        app::mac_menu(cx, main.into());
        app::connect_extension(main, cx);
        let main = main.window_id();
        // Floating boards belong to the library in the main window: closing it closes them.
        cx.on_window_closed(move |cx, closed| {
            if closed == main {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}

/// The window the design wants, centred inside the screen with a margin round it, and the smallest it may be made.
/// GPUI keeps a window within the screen, but not its minimum size, which a small screen can't fit either.
fn window_size(cx: &App) -> (Bounds<Pixels>, Size<Pixels>) {
    let wanted = size(px(1440.), px(920.));
    let smallest = size(px(960.), px(560.));
    let room = cx
        .primary_display()
        .map(|display| display.visible_bounds().size)
        .map(|room| size(room.width * 0.94, room.height * 0.94))
        .unwrap_or(wanted);
    (Bounds::centered(None, wanted.min(&room), cx), smallest.min(&room))
}

struct Args {
    /// None when no library was named and none was opened before: the window then asks for one.
    library: Option<PathBuf>,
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
                    println!("second-media-brain [library] [--thumbs folder] [--check]");
                    std::process::exit(0);
                }
                other if other.starts_with('-') => bail!("unknown argument {other}"),
                other if library.is_some() => bail!("only one library folder, not also {other}"),
                other => library = Some(PathBuf::from(other)),
            }
        }
        let library = library
            .or_else(|| {
                std::env::var_os("SECOND_MEDIA_BRAIN_LIBRARY")
                    .or_else(|| std::env::var_os("ABACUS_LIBRARY"))
                    .map(PathBuf::from)
            })
            .or_else(app::remembered_library)
            .or_else(catalog::default_library);
        Ok(Args { library, thumbs, check })
    }
}

/// An error before the window could show it goes to the terminal; started from the Start menu the app has no
/// terminal, so a message box says it instead.
fn report(message: &str) {
    eprintln!("{message}");
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        if std::io::stderr().as_raw_handle().is_null() {
            app::alert(message);
        }
    }
}

/// A crash leaves nothing on screen, so it is also written to `crash.log` beside the preferences.
fn log_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        let path = app::data_dir().join("crash.log");
        let when = second_media_brain_core::Millis::now().to_iso().unwrap_or_default();
        let logged = std::fs::create_dir_all(app::data_dir()).and_then(|_| {
            let mut log = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
            writeln!(log, "{when} {info}")
        });
        if let Err(err) = logged {
            eprintln!("second-media-brain: couldn't write {}: {err}", path.display());
        }
    }));
}
