use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use crate::{
    decode::{self, Fit},
    thumbs::BACKDROP,
};
use anyhow::{Context as _, ensure};
use image::{Rgb, RgbImage};
use second_media_brain_core::{BoardSpot, Library, to_json};
use serde::Serialize;

const COLUMNS: u32 = 4;
const PAGE: usize = 16;
const SIDE: u32 = 320;
const WIDTH: u32 = SIDE + 16;
const HEIGHT: u32 = SIDE + 48;

pub struct Selection {
    pub root: PathBuf,
    pub context: &'static str,
    pub layout: Option<&'static str>,
    pub items: Vec<Selected>,
}

pub struct Selected {
    pub id: String,
    pub file: String,
    pub spot: Option<BoardSpot>,
}

#[derive(Serialize)]
struct Manifest {
    version: u8,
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
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated: Option<second_media_brain_core::Millis>,
    #[serde(rename = "type")]
    kind: String,
    tags: Vec<String>,
    rating: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    spot: Option<BoardSpot>,
}

impl Selection {
    pub fn export(self, parent: &Path) -> anyhow::Result<(PathBuf, usize)> {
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
        let mut manifest = Manifest { version: 1, context: self.context, layout: self.layout, items: Vec::new() };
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
                let picture = path
                    .canonicalize()
                    .ok()
                    .filter(|file| file == &path && file.is_file())
                    .and_then(|file| decode::decode_file(&file, Fit::Edge(SIDE)).ok());
                let preview = picture.is_some();
                missing += usize::from(!preview);
                let number = manifest.items.len() + 1;
                draw(&mut canvas, slot as u32, number, picture);
                manifest.items.push(Entry {
                    number,
                    sheet: sheet.clone(),
                    preview,
                    id: item.id,
                    name: item.name,
                    file: (self.context == "review").then_some(item.file),
                    updated: (self.context == "review").then_some(item.updated),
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

fn draw(canvas: &mut RgbImage, slot: u32, number: usize, picture: Option<decode::Bgra>) {
    let x = slot % COLUMNS * WIDTH + 8;
    let y = slot / COLUMNS * HEIGHT + 8;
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
    let label = number.to_string();
    let mut left = x + (SIDE - label.len() as u32 * 18) / 2;
    for digit in label.bytes() {
        let rows = DIGITS[(digit - b'0') as usize];
        for row in 0..21 {
            for col in 0..15 {
                if rows[row as usize / 3] & (16 >> (col / 3)) != 0 {
                    canvas.put_pixel(left + col, y + SIDE + 9 + row, Rgb([244, 244, 245]));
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
