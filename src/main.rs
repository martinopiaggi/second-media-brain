use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use abacus_desktop::{
    Catalog, FIT, Size, Transform, clamp_pan, clamp_scale, downscale_bgra, fitted_box, format_zoom,
    is_at_fit, pixel_ratio, place, zoom_at_point,
};
use anyhow::{Context as _, bail};
use gpui::{
    App, Bounds, Context, FocusHandle, KeyDownEvent, MouseButton, MouseMoveEvent, ObjectFit,
    RenderImage, ScrollDelta, SharedString, Window, WindowBounds, WindowOptions, div, img,
    prelude::*, px, rgb, size, uniform_list,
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
            |window, cx| {
                let view = cx.new(|cx| Gallery::new(catalog, library, cx));
                let focus = view.read(cx).focus.clone();
                focus.focus(window, cx);
                view
            },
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
    focus: FocusHandle,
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
    viewer: Option<usize>,
    transform: Transform,
    drag: Option<(f32, f32)>,
    dragged: bool,
    viewer_image: Option<Arc<RenderImage>>,
    viewer_for: Option<String>,
    viewer_edge: u32,
    viewer_gen: u64,
    stale: Vec<Arc<RenderImage>>,
}

impl Gallery {
    fn new(catalog: Catalog, library: PathBuf, cx: &mut Context<Self>) -> Self {
        let paths = catalog
            .tiles
            .iter()
            .filter_map(|tile| tile.thumb.clone().map(|path| (tile.id.clone(), path)))
            .collect();
        Self {
            catalog,
            library,
            focus: cx.focus_handle(),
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
            viewer: None,
            transform: FIT,
            drag: None,
            dragged: false,
            viewer_image: None,
            viewer_for: None,
            viewer_edge: 0,
            viewer_gen: 0,
            stale: Vec::new(),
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

    fn open_viewer(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.catalog.tiles.len() {
            return;
        }
        self.selected = Some(index);
        self.viewer = Some(index);
        self.transform = FIT;
        self.drag = None;
        self.viewer_gen += 1;
        if let Some(image) = self.viewer_image.take() {
            self.stale.push(image);
        }
        self.viewer_for = None;
        self.viewer_edge = 0;
        self.request_viewer(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer = None;
        if let Some(image) = self.viewer_image.take() {
            let _ = window.drop_image(image);
        }
        self.viewer_for = None;
        cx.notify();
    }

    fn step_viewer(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.viewer else { return };
        let next = index as isize + delta;
        if next < 0 || next as usize >= self.catalog.tiles.len() {
            return;
        }
        self.open_viewer(next as usize, window, cx);
    }

    fn request_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.viewer else { return };
        let tile = &self.catalog.tiles[index];
        if !showable(tile) {
            return;
        }
        let Some(path) = tile.file.clone() else {
            return;
        };
        let edge = viewer_edge(window, tile);
        if self.viewer_for.as_deref() == Some(&tile.id) && self.viewer_edge >= edge {
            return;
        }
        let id = tile.id.clone();
        let generation = self.viewer_gen;
        let task = cx
            .background_executor()
            .spawn(async move { decode_file(&path, edge) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(image) if this.viewer_gen == generation => {
                    if let Some(old) = this.viewer_image.replace(image) {
                        this.stale.push(old);
                    }
                    this.viewer_for = Some(id);
                    this.viewer_edge = edge;
                    cx.notify();
                }
                Ok(image) => this.stale.push(image),
                Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => self.close_viewer(window, cx),
            "space" => match self.viewer {
                Some(_) => self.close_viewer(window, cx),
                None => self.open_viewer(self.selected.unwrap_or(0), window, cx),
            },
            "right" | "down" => self.step_viewer(1, window, cx),
            "left" | "up" => self.step_viewer(-1, window, cx),
            "enter" => {
                if let Some(path) = self.current_file() {
                    open_with_system(&path);
                }
            }
            _ => {}
        }
    }

    fn current_file(&self) -> Option<PathBuf> {
        let index = self.viewer.or(self.selected)?;
        self.catalog.tiles.get(index)?.file.clone()
    }

    fn zoom_wheel(
        &mut self,
        delta_y: f32,
        cursor: (f32, f32),
        bounds: Size,
        natural: Size,
        cx: &mut Context<Self>,
    ) {
        let Some(fitted) = fitted_box(bounds, natural) else {
            return;
        };
        let actual = natural.w / fitted.w;
        let factor = if delta_y > 0. { 1.1 } else { 1. / 1.1 };
        let scale = clamp_scale(self.transform.scale * factor, actual);
        self.transform = zoom_at_point(self.transform, cursor, scale);
        let pan = clamp_pan((self.transform.x, self.transform.y), scale, fitted, bounds);
        self.transform.x = pan.0;
        self.transform.y = pan.1;
        cx.notify();
    }

    fn toggle_zoom(&mut self, bounds: Size, natural: Size, cx: &mut Context<Self>) {
        let Some(fitted) = fitted_box(bounds, natural) else {
            return;
        };
        if is_at_fit(self.transform) {
            let actual = natural.w / fitted.w;
            self.transform = Transform {
                scale: clamp_scale(actual, actual),
                x: 0.,
                y: 0.,
            };
        } else {
            self.transform = FIT;
        }
        cx.notify();
    }

    fn drop_stale(&mut self, window: &mut Window) {
        for image in self.stale.drain(..) {
            let _ = window.drop_image(image);
        }
    }

    fn viewer_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let index = self.viewer?;
        let tile = self.catalog.tiles.get(index)?.clone();
        let viewport = window.viewport_size();
        let bounds = Size {
            w: viewport.width.as_f32(),
            h: (viewport.height.as_f32() - 44.).max(1.),
        };
        let natural = Size {
            w: tile.width.unwrap_or(1) as f32,
            h: tile.height.unwrap_or(1) as f32,
        };
        let image = self
            .viewer_image
            .clone()
            .or_else(|| self.ready.get(&tile.id).cloned());
        let placed = place(bounds, natural, self.transform);
        let label = fitted_box(bounds, natural)
            .map(|box_| format_zoom(pixel_ratio(self.transform.scale, box_, natural)))
            .unwrap_or_else(|| tile.kind.clone());
        let hint = if tile.file.is_none() {
            "No file".to_string()
        } else if !showable(&tile) {
            "Enter opens this file".to_string()
        } else if self.viewer_image.is_none() {
            "Loading".to_string()
        } else {
            label
        };
        let view = cx.entity();
        let title = format!(
            "{}   {} / {}   {}",
            tile.name,
            index + 1,
            self.catalog.tiles.len(),
            hint
        );

        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(rgb(0x000000))
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(44.))
                        .px(px(PAD))
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_shrink_0()
                        .text_sm()
                        .child(title)
                        .child(
                            div()
                                .id("viewer-close")
                                .px_2()
                                .py_1()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| style.bg(rgb(0x222222)))
                                .child("Close")
                                .on_click({
                                    let view = view.clone();
                                    move |_, window, cx| {
                                        view.update(cx, |this, cx| this.close_viewer(window, cx));
                                    }
                                }),
                        ),
                )
                .child(
                    div()
                        .id("viewer-stage")
                        .size_full()
                        .relative()
                        .overflow_hidden()
                        .on_scroll({
                            let view = view.clone();
                            move |event, _, cx| {
                                let delta_y = match event.delta {
                                    ScrollDelta::Pixels(delta) => delta.y.as_f32(),
                                    ScrollDelta::Lines(delta) => delta.y * 40.,
                                };
                                let position = event.position;
                                view.update(cx, |this, cx| {
                                    let cursor = (
                                        position.x.as_f32() - bounds.w / 2.,
                                        position.y.as_f32() - 44. - bounds.h / 2.,
                                    );
                                    this.zoom_wheel(delta_y, cursor, bounds, natural, cx);
                                });
                            }
                        })
                        .on_mouse_down(MouseButton::Left, {
                            let view = view.clone();
                            move |event, _, cx| {
                                view.update(cx, |this, cx| {
                                    if event.click_count >= 2 {
                                        this.toggle_zoom(bounds, natural, cx);
                                        return;
                                    }
                                    this.drag = Some((
                                        event.position.x.as_f32(),
                                        event.position.y.as_f32(),
                                    ));
                                    this.dragged = false;
                                });
                            }
                        })
                        .on_mouse_move({
                            let view = view.clone();
                            move |event: &MouseMoveEvent, _, cx| {
                                let position =
                                    (event.position.x.as_f32(), event.position.y.as_f32());
                                view.update(cx, |this, cx| {
                                    let Some(start) = this.drag else { return };
                                    let dx = position.0 - start.0;
                                    let dy = position.1 - start.1;
                                    if dx.hypot(dy) > 2. {
                                        this.dragged = true;
                                    }
                                    this.drag = Some(position);
                                    this.transform.x += dx;
                                    this.transform.y += dy;
                                    if let Some(fitted) = fitted_box(bounds, natural) {
                                        let pan = clamp_pan(
                                            (this.transform.x, this.transform.y),
                                            this.transform.scale,
                                            fitted,
                                            bounds,
                                        );
                                        this.transform.x = pan.0;
                                        this.transform.y = pan.1;
                                    }
                                    cx.notify();
                                });
                            }
                        })
                        .on_mouse_up(MouseButton::Left, {
                            let view = view.clone();
                            move |_, _, cx| {
                                view.update(cx, |this, _| this.drag = None);
                            }
                        })
                        .children(placed.map(|(x, y, w, h)| {
                            div()
                                .absolute()
                                .left(px(x))
                                .top(px(y))
                                .w(px(w.max(1.)))
                                .h(px(h.max(1.)))
                                .child(match image {
                                    Some(image) => img(image)
                                        .size_full()
                                        .object_fit(ObjectFit::Fill)
                                        .into_any_element(),
                                    None => div().size_full().into_any_element(),
                                })
                        })),
                ),
        )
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
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let open = event.click_count >= 2;
                view.update(cx, |this, cx| {
                    this.selected = Some(index);
                    if open {
                        this.open_viewer(index, window, cx);
                    } else {
                        cx.notify();
                    }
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
        self.drop_stale(window);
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

        let viewer = self.viewer_layer(window, cx);

        div()
            .id("abacus")
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.on_key(event, window, cx)
                }),
            )
            .size_full()
            .relative()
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
            .children(viewer)
    }
}

fn decode_file(path: &Path, edge: u32) -> anyhow::Result<Arc<RenderImage>> {
    let bytes = std::fs::read(path)?;
    let (width, height, bgra) = downscale_bgra(&bytes, edge)?;
    let frame = abacus_desktop::frame_from_bgra(width, height, bgra)?;
    Ok(Arc::new(RenderImage::new(smallvec![frame])))
}

fn showable(tile: &abacus_desktop::Tile) -> bool {
    matches!(tile.kind.as_str(), "image" | "gif") && tile.file.as_deref().is_some_and(decodable)
}

fn decodable(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp")
    )
}

fn viewer_edge(window: &Window, tile: &abacus_desktop::Tile) -> u32 {
    let view = window.viewport_size();
    let long = view.width.as_f32().max(view.height.as_f32()) * window.scale_factor();
    let natural = tile.width.unwrap_or(2048).max(tile.height.unwrap_or(2048));
    long.ceil().min(natural as f32).min(2048.).max(64.) as u32
}

fn open_with_system(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .arg(path)
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_default()
}
