use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use abacus_desktop::{Catalog, downscale_bgra};
use anyhow::{Context as _, bail};
use gpui::{
    App, Bounds, Context, ObjectFit, RenderImage, SharedString, Window, WindowBounds,
    WindowOptions, div, img, prelude::*, px, rgb, size, uniform_list,
};
use gpui_platform::application;
use smallvec::smallvec;

const TILE: f32 = 168.0;
const GAP: f32 = 8.0;
const PAD: f32 = 12.0;
const MAX_IN_FLIGHT: usize = 6;
const ADMIT_PER_FRAME: usize = 6;
const CACHE_LIMIT: usize = 480;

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
    let with_thumb = catalog
        .tiles
        .iter()
        .filter(|tile| tile.thumb.is_some())
        .count();
    println!(
        "catalog: {} items ({} with a thumbnail) from {} in {} ms",
        catalog.tiles.len(),
        with_thumb,
        catalog.source,
        loaded.as_millis()
    );
    if args.check {
        return Ok(());
    }

    let library = catalog.library.clone();
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.0), px(860.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(SharedString::from("Abacus")),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| cx.new(|_| Gallery::new(catalog, library)),
        )
        .expect("open window");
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
                    thumbs = Some(PathBuf::from(
                        args.next().context("--thumbs needs a folder")?,
                    ));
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
            .or_else(abacus_desktop::default_library)
            .context("pass the library folder, or set ABACUS_LIBRARY")?;
        Ok(Args {
            library,
            thumbs,
            check,
        })
    }
}

struct Gallery {
    catalog: Catalog,
    library: PathBuf,
    columns: usize,
    decode_edge: u32,
    visible: std::ops::Range<usize>,
    selected: Option<usize>,
    ready: HashMap<String, Arc<RenderImage>>,
    pending: VecDeque<(String, Arc<RenderImage>)>,
    in_flight: HashSet<String>,
    queued: VecDeque<String>,
    queued_set: HashSet<String>,
    failed: HashSet<String>,
    paths: HashMap<String, PathBuf>,
}

impl Gallery {
    fn new(catalog: Catalog, library: PathBuf) -> Self {
        let paths = catalog
            .tiles
            .iter()
            .filter_map(|tile| tile.thumb.clone().map(|path| (tile.id.clone(), path)))
            .collect();
        Self {
            catalog,
            library,
            columns: 1,
            decode_edge: 168,
            visible: 0..0,
            selected: None,
            ready: HashMap::new(),
            pending: VecDeque::new(),
            in_flight: HashSet::new(),
            queued: VecDeque::new(),
            queued_set: HashSet::new(),
            failed: HashSet::new(),
            paths,
        }
    }

    fn rows(&self) -> usize {
        self.catalog.tiles.len().div_ceil(self.columns.max(1))
    }

    fn admit(&mut self, window: &mut Window) {
        for _ in 0..ADMIT_PER_FRAME {
            let Some((id, image)) = self.pending.pop_front() else {
                break;
            };
            if let Some(old) = self.ready.insert(id, image) {
                let _ = window.drop_image(old);
            }
        }
        self.evict(window);
    }

    fn evict(&mut self, window: &mut Window) {
        if self.ready.len() <= CACHE_LIMIT {
            return;
        }
        let keep = self.kept_ids();
        let drop_ids: Vec<String> = self
            .ready
            .keys()
            .filter(|id| !keep.contains(*id))
            .cloned()
            .collect();
        for id in drop_ids {
            if self.ready.len() <= CACHE_LIMIT - 80 {
                break;
            }
            if let Some(image) = self.ready.remove(&id) {
                let _ = window.drop_image(image);
            }
        }
    }

    fn kept_ids(&self) -> HashSet<String> {
        let columns = self.columns.max(1);
        let start = self.visible.start.saturating_sub(8) * columns;
        let end = (self.visible.end + 8) * columns;
        self.catalog
            .tiles
            .iter()
            .skip(start)
            .take(end.saturating_sub(start))
            .map(|tile| tile.id.clone())
            .collect()
    }

    fn want(&mut self, row_range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        self.visible = row_range.clone();
        let columns = self.columns.max(1);
        let start = row_range.start.saturating_sub(2) * columns;
        let end = (row_range.end + 2) * columns;
        for tile in self
            .catalog
            .tiles
            .iter()
            .skip(start)
            .take(end.saturating_sub(start))
        {
            if self.ready.contains_key(&tile.id)
                || self.failed.contains(&tile.id)
                || self.in_flight.contains(&tile.id)
                || self.queued_set.contains(&tile.id)
                || self.pending.iter().any(|(id, _)| id == &tile.id)
            {
                continue;
            }
            if self.paths.contains_key(&tile.id) && self.queued.len() < 80 {
                self.queued_set.insert(tile.id.clone());
                self.queued.push_back(tile.id.clone());
            }
        }
        self.pump(cx);
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.in_flight.len() < MAX_IN_FLIGHT {
            let Some(id) = self.queued.pop_front() else {
                break;
            };
            self.queued_set.remove(&id);
            let Some(path) = self.paths.get(&id).cloned() else {
                continue;
            };
            self.in_flight.insert(id.clone());
            let edge = self.decode_edge;
            let task = cx
                .background_executor()
                .spawn(async move { decode_file(&path, edge) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                this.update(cx, |this, cx| {
                    this.in_flight.remove(&id);
                    match result {
                        Ok(image) => this.pending.push_back((id, image)),
                        Err(_) => {
                            this.failed.insert(id);
                        }
                    }
                    this.pump(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn tile(&self, index: usize, view: gpui::Entity<Self>) -> impl IntoElement {
        let tile = &self.catalog.tiles[index];
        let selected = self.selected == Some(index);
        let image = self.ready.get(&tile.id).cloned();
        let name = tile.name.clone();
        div()
            .id(SharedString::from(tile.id.clone()))
            .w(px(TILE))
            .h(px(TILE))
            .flex_shrink_0()
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgb(0x1c1c1c))
            .when(selected, |tile| tile.border_1().border_color(rgb(0x3b82f6)))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                view.update(cx, |this, cx| {
                    this.selected = Some(index);
                    cx.notify();
                });
            })
            .child(match image {
                Some(image) => img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0x6b6b6b))
                    .text_sm()
                    .child(initial(&name))
                    .into_any_element(),
            })
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width.as_f32().max(TILE + PAD * 2.);
        self.columns = ((width - PAD * 2. + GAP) / (TILE + GAP)).floor().max(1.) as usize;
        let scale = window.scale_factor();
        self.decode_edge = (TILE * scale).round().clamp(64., 512.) as u32;
        self.admit(window);
        if !self.pending.is_empty() {
            window.request_animation_frame();
        }

        let rows = self.rows();
        let count = self.catalog.tiles.len();
        let ready = self.ready.len();
        let waiting = self.in_flight.len() + self.queued.len() + self.pending.len();
        let selected = self
            .selected
            .and_then(|index| self.catalog.tiles.get(index));
        let title = match selected {
            Some(tile) => format!("{}  ·  {}", tile.name, tile.kind),
            None => format!(
                "{} items  ·  {}  ·  {} shown  ·  {} decoding",
                count,
                self.library.display(),
                ready,
                waiting
            ),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0c0c0c))
            .text_color(rgb(0xe8e8e8))
            .child(
                div()
                    .h(px(44.))
                    .px(px(PAD))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(rgb(0x242424))
                    .text_sm()
                    .child(title),
            )
            .child(
                div().size_full().child(
                    uniform_list(
                        "grid",
                        rows,
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            this.want(range.clone(), cx);
                            let columns = this.columns.max(1);
                            let view = cx.entity();
                            let mut rows = Vec::with_capacity(range.end - range.start);
                            for row in range {
                                let start = row * columns;
                                let mut line = Vec::new();
                                for index in start..(start + columns).min(this.catalog.tiles.len())
                                {
                                    line.push(this.tile(index, view.clone()));
                                }
                                rows.push(
                                    div()
                                        .h(px(TILE + GAP))
                                        .px(px(PAD))
                                        .pt(px(GAP))
                                        .flex()
                                        .flex_row()
                                        .gap(px(GAP))
                                        .children(line),
                                );
                            }
                            rows
                        }),
                    )
                    .size_full(),
                ),
            )
    }
}

fn decode_file(path: &Path, edge: u32) -> anyhow::Result<Arc<RenderImage>> {
    let bytes = std::fs::read(path)?;
    let (width, height, bgra) = downscale_bgra(&bytes, edge)?;
    let frame = abacus_desktop::frame_from_bgra(width, height, bgra)?;
    Ok(Arc::new(RenderImage::new(smallvec![frame])))
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_default()
}
