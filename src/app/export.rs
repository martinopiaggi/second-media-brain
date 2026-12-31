use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, ensure};
use cosmic_text::{
    Align, Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, FontSystem, Metrics, Shaping, SwashCache,
};
use gpui::{App, AppContext, Context};
use image::{Pixel, Rgb, RgbImage, Rgba};
use second_media_brain::{
    decode::{self, Fit},
    thumbs::BACKDROP,
};
use second_media_brain_core::{BoardSpot, Library, to_json};
use serde::Serialize;

use super::{Gallery, root, system};

const COLUMNS: u32 = 4;
const PAGE: usize = 16;
const SIDE: u32 = 320;
const WIDTH: u32 = SIDE + 16;
const HEIGHT: u32 = SIDE + 48;

struct Selection {
    root: PathBuf,
    include_paths: bool,
    use_names: bool,
    context: &'static str,
    layout: Option<&'static str>,
    items: Vec<Selected>,
}

struct Selected {
    id: String,
    file: String,
    spot: Option<BoardSpot>,
}

#[derive(Serialize)]
struct Manifest {
    version: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    labels: Option<&'static str>,
    context: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    layout: Option<&'static str>,
    items: Vec<Entry>,
}

#[derive(Serialize)]
struct Entry {
    number: usize,
    sheet: String,
    preview: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    id: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    tags: Vec<String>,
    rating: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    spot: Option<BoardSpot>,
}

impl Gallery {
    fn visual_selection(&self, cx: &App) -> Selection {
        let mut layout = None;
        let mut spots = HashMap::new();
        let context = if self.viewer.is_some() {
            "preview"
        } else if let Some(board) = &self.board {
            let board = board.read(cx);
            layout = Some(board.mode().label());
            spots.extend(board.ids().iter().zip(board.boxes()));
            "board"
        } else {
            "gallery"
        };
        let items = self
            .current(cx)
            .into_iter()
            .filter_map(|id| {
                let tile = self.tile(&id)?;
                if !tile.is_visual() || tile.trashed.is_some() || (layout.is_some() && !spots.contains_key(&id)) {
                    return None;
                }
                let file = tile.file.as_ref()?.file_name()?.to_str()?.to_owned();
                Some(Selected { spot: spots.get(&id).copied(), id, file })
            })
            .collect();
        Selection {
            root: self.library_path(),
            include_paths: self.prefs.include_export_paths,
            use_names: self.prefs.use_export_names,
            context,
            layout,
            items,
        }
    }

    pub(super) fn export_selection(&mut self, cx: &mut Context<Self>) {
        if self.session.opening {
            return;
        }
        let selection = self.visual_selection(cx);
        if selection.items.is_empty() {
            self.status = "Select images or videos outside the trash first".into();
            cx.notify();
            return;
        }
        let generation = self.session.generation;
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Export contact sheets and manifest here".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = match root::picked_folder(chosen.await) {
                Ok(None) => return,
                Err(err) => Err(err),
                Ok(Some(dir)) => {
                    let started = this.update(cx, |gallery, cx| {
                        if gallery.session.generation != generation {
                            return false;
                        }
                        gallery.status = "Making contact sheets…".into();
                        cx.notify();
                        true
                    });
                    if !matches!(started, Ok(true)) {
                        return;
                    }
                    cx.background_spawn(async move { selection.export(&dir) }).await
                }
            };
            let _ = this.update(cx, |gallery, cx| {
                if gallery.session.generation != generation {
                    return;
                }
                gallery.status = match result {
                    Ok((path, missing)) => {
                        let warning = if missing == 0 { String::new() } else { format!(" ({missing} unavailable)") };
                        if !cfg!(test) {
                            let _ = system::reveal(&path);
                        }
                        format!("Exported{}: {}", warning, path.display())
                    }
                    Err(err) => format!("Couldn't export: {err:#}"),
                }
                .into();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Selection {
    fn export(self, parent: &Path) -> anyhow::Result<(PathBuf, usize)> {
        let root = self.root.canonicalize()?;
        let parent = parent.canonicalize()?;
        ensure!(!parent.starts_with(&root), "choose a destination outside the library");
        let library = Library::open(&root);
        let records = root.join("metadata/items");
        ensure!(records.canonicalize()? == records, "linked metadata directories are not supported");
        let mut destination = tempfile::Builder::new();
        destination.prefix("Selection-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            destination.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = destination.tempdir_in(parent)?;
        let mut names = self.use_names.then(NameLabels::new).transpose()?;
        let mut manifest = Manifest {
            version: 1,
            labels: self.use_names.then_some("name"),
            context: self.context,
            layout: self.layout,
            items: Vec::new(),
        };
        let mut missing = 0;
        for (page, chunk) in self.items.chunks(PAGE).enumerate() {
            let sheet = format!("sheet-{:03}.jpg", page + 1);
            let count = chunk.len() as u32;
            let mut canvas =
                RgbImage::from_pixel(COLUMNS.min(count) * WIDTH, count.div_ceil(COLUMNS) * HEIGHT, Rgb([18, 19, 22]));
            for (slot, selected) in chunk.iter().enumerate() {
                let record = records.join(format!("{}.json", selected.file));
                ensure!(record.symlink_metadata()?.file_type().is_file(), "not a regular item record");
                let item = library.read_item(&selected.file).context("selection changed; reselect and try again")?;
                ensure!(
                    item.id == selected.id
                        && item.trashed.is_none()
                        && matches!(item.kind.as_str(), "image" | "gif" | "video"),
                    "selection changed; reselect and try again"
                );
                let path = library.media_path(&item.file)?;
                let original = path.canonicalize().ok().filter(|file| file == &path && file.is_file());
                #[cfg(windows)]
                let original = original.map(|file| system::for_shell(&file));
                let picture = original.as_deref().and_then(|file| {
                    if item.kind == "video" {
                        second_media_brain::video::preview(file, SIDE).ok()
                    } else {
                        decode::decode_file(file, Fit::Edge(SIDE)).ok()
                    }
                });
                let preview = picture.is_some();
                missing += usize::from(!preview);
                let number = manifest.items.len() + 1;
                let x = slot as u32 % COLUMNS * WIDTH + 8;
                let y = slot as u32 / COLUMNS * HEIGHT + 8;
                draw_picture(&mut canvas, x, y, picture);
                if let Some(names) = names.as_mut().filter(|_| !item.name.trim().is_empty()) {
                    names.draw(&mut canvas, x, y + SIDE, &item.name);
                } else {
                    draw_number(&mut canvas, x, y + SIDE, number);
                }
                manifest.items.push(Entry {
                    number,
                    sheet: sheet.clone(),
                    preview,
                    path: original
                        .filter(|_| self.include_paths)
                        .and_then(|file| file.into_os_string().into_string().ok()),
                    id: item.id,
                    name: item.name,
                    kind: item.kind,
                    tags: item.tags,
                    rating: item.rating,
                    spot: selected.spot,
                });
            }
            let mut output = std::io::BufWriter::new(fs::File::create(dir.path().join(sheet))?);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 90).encode_image(&canvas)?;
            output.flush()?;
        }
        second_media_brain_core::write_atomic(&dir.path().join("manifest.json"), &to_json(&manifest)?)?;
        Ok((dir.keep().join("manifest.json"), missing))
    }
}

fn draw_picture(canvas: &mut RgbImage, x: u32, y: u32, picture: Option<decode::Bgra>) {
    let mut tile = RgbImage::from_pixel(SIDE, SIDE, Rgb(BACKDROP));
    if let Some(mut picture) = picture {
        decode::flatten(&mut picture, BACKDROP);
        let edge = picture.width.max(picture.height);
        let width = (picture.width * SIDE / edge).max(1);
        let height = (picture.height * SIDE / edge).max(1);
        let pixels = picture.pixels.as_chunks::<4>().0;
        for row in 0..height {
            for col in 0..width {
                let source = (row * picture.height / height) * picture.width + col * picture.width / width;
                let [b, g, r, _] = pixels[source as usize];
                tile.put_pixel((SIDE - width) / 2 + col, (SIDE - height) / 2 + row, Rgb([r, g, b]));
            }
        }
    } else {
        for i in 0..56 {
            for d in 0..4 {
                for j in [i, 55 - i] {
                    tile.put_pixel(130 + i + d, 132 + j, Rgb([187, 123, 108]));
                }
            }
        }
    }
    image::imageops::replace(canvas, &tile, x.into(), y.into());
}

struct NameLabels {
    fonts: FontSystem,
    cache: SwashCache,
    buffer: Buffer,
}

impl NameLabels {
    const LINE_HEIGHT: i32 = 19;

    fn new() -> anyhow::Result<Self> {
        let fonts = FontSystem::new();
        ensure!(!fonts.db().is_empty(), "no system fonts available for item names; switch to numbered sheets");
        let mut buffer = Buffer::new_empty(Metrics::new(16., Self::LINE_HEIGHT as f32));
        buffer.set_size(Some(SIDE as f32), None);
        buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(2)));
        Ok(Self { fonts, cache: SwashCache::new(), buffer })
    }

    fn draw(&mut self, canvas: &mut RgbImage, x: u32, y: u32, name: &str) {
        const FOOTER: i32 = (HEIGHT - SIDE - 8) as i32;
        let text = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut buffer = self.buffer.borrow_with(&mut self.fonts);
        buffer.set_text(&text, &Attrs::new(), Shaping::Advanced, Some(Align::Center));
        let top = (FOOTER - buffer.layout_runs().count() as i32 * Self::LINE_HEIGHT) / 2;
        buffer.draw(&mut self.cache, Color::rgb(244, 244, 245), |dx, dy, _, _, color| {
            let dy = dy + top;
            if (0..SIDE as i32).contains(&dx) && (0..FOOTER).contains(&dy) {
                let pixel = canvas.get_pixel_mut(x + dx as u32, y + dy as u32);
                let mut blended = pixel.to_rgba();
                blended.blend(&Rgba(color.as_rgba()));
                *pixel = blended.to_rgb();
            }
        });
    }
}

fn draw_number(canvas: &mut RgbImage, x: u32, y: u32, number: usize) {
    let label = number.to_string();
    let mut left = x + (SIDE - label.len() as u32 * 18) / 2;
    for digit in label.bytes() {
        let rows = DIGITS[(digit - b'0') as usize];
        for row in 0..21 {
            for col in 0..15 {
                if rows[row as usize / 3] & (16 >> (col / 3)) != 0 {
                    canvas.put_pixel(left + col, y + 9 + row, Rgb([244, 244, 245]));
                }
            }
        }
        left += 18;
    }
}

const DIGITS: [[u8; 7]; 10] = [
    [14, 17, 17, 17, 17, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 2, 4, 8, 31],
    [30, 1, 1, 14, 1, 1, 30],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 16, 30, 1, 1, 30],
    [14, 16, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 1, 14],
];
