//! Are.na channel exports, imported as the web server imports them. An export is a zip of `<channel>-<id>.csv`
//! files, each listing its blocks (ID, Filename, Title, Description, Created At, Updated At, Source), beside the
//! files they name. Each channel becomes a folder and each block an item: its file, or a link card when it has none.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::Path,
    sync::LazyLock,
};

use anyhow::Context;
use regex::Regex;
use zip::ZipArchive;

use crate::{
    catalog::{Folder, Tile, load_folders},
    store::{Media, NewItem, Store, clean_name, kind_of},
};

/// The columns a CSV must have to be a channel.
const REQUIRED: [&str; 3] = ["id", "filename", "title"];

#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub name: String,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub id: String,
    pub filename: String,
    pub title: String,
    pub description: String,
    pub created: Option<i64>,
    pub source: String,
    /// The block's file in the zip, when it has one.
    pub entry: Option<usize>,
}

/// What importing an export came to.
#[derive(Debug, Default)]
pub struct Summary {
    pub folders: Vec<Folder>,
    pub added: Vec<Tile>,
    /// Blocks imported before, left alone.
    pub skipped: usize,
    pub failures: Vec<String>,
}

/// The channels of an export, or None when the zip isn't one.
pub fn read(path: &Path) -> anyhow::Result<Option<Vec<Channel>>> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut zip = ZipArchive::new(file).with_context(|| format!("reading {} as a zip", path.display()))?;
    let mut names = HashMap::new();
    let mut tables = Vec::new();
    for at in 0..zip.len() {
        let entry = zip.by_index(at)?;
        let name = entry.name()?.into_owned();
        if entry.is_dir() || name.starts_with("__MACOSX/") {
            continue;
        }
        if name.to_lowercase().ends_with(".csv") {
            tables.push(at);
        }
        names.insert(name, at);
    }
    let mut channels = Vec::new();
    for at in tables {
        let mut entry = zip.by_index(at)?;
        let name = entry.name()?.into_owned();
        let mut text = String::new();
        entry.read_to_string(&mut text).with_context(|| format!("reading {name}"))?;
        if let Some(channel) = channel(&name, &text, &names) {
            channels.push(channel);
        }
    }
    Ok((!channels.is_empty()).then_some(channels))
}

fn channel(path: &str, text: &str, names: &HashMap<String, usize>) -> Option<Channel> {
    let rows = parse_csv(text.trim_start_matches('\u{feff}'));
    let header: Vec<String> = rows.first()?.iter().map(|title| title.trim().to_lowercase()).collect();
    if !REQUIRED.iter().all(|column| header.iter().any(|have| have == column)) {
        return None;
    }
    let column = |row: &[String], name: &str| -> String {
        header
            .iter()
            .position(|have| have == name)
            .and_then(|at| row.get(at))
            .map_or("", |value| value.trim())
            .to_string()
    };
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let slug = file.strip_suffix(".csv").or_else(|| file.strip_suffix(".CSV")).unwrap_or(file);
    let blocks = rows[1..]
        .iter()
        .map(|row| {
            let filename = column(row, "filename");
            let inside = if dir.is_empty() { filename.clone() } else { format!("{dir}/{filename}") };
            Block {
                id: column(row, "id"),
                entry: (!filename.is_empty()).then(|| names.get(&inside).copied()).flatten(),
                filename,
                title: column(row, "title"),
                description: column(row, "description"),
                created: parse_date(&column(row, "created at")),
                source: column(row, "source"),
            }
        })
        .collect();
    Some(Channel { name: channel_name(slug), blocks })
}

/// `interface-nhlps28vt6m` is the channel "interface".
fn channel_name(slug: &str) -> String {
    static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)-[a-z0-9]{8,14}$").expect("a valid pattern"));
    static DASHES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[-_]+").expect("a valid pattern"));
    let name = DASHES.replace_all(&ID.replace(slug, ""), " ").trim().to_string();
    if name.is_empty() { slug.to_string() } else { name }
}

/// Are.na writes `2023-05-01 12:34:56 UTC`.
fn parse_date(text: &str) -> Option<i64> {
    let iso = text.replace(" UTC", "Z").replacen(' ', "T", 1);
    second_media_brain_core::Millis::parse(&iso).map(|millis| millis.0)
}

/// RFC 4180: quoted fields, commas and line breaks inside quotes, `""` for a quote. Empty rows are dropped.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\n' | '\r') => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|field| !field.is_empty()));
    rows
}

/// Imports the channels of the export at `path`: a folder for each, inside `parent`, found by name or else made, and
/// an item for each block. `known` holds the media addresses already in the library, so an export imported twice
/// adds nothing the second time.
pub fn import(
    path: &Path,
    channels: &[Channel],
    store: &Store,
    parent: Option<&str>,
    known: &mut HashSet<String>,
) -> anyhow::Result<Summary> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    let mut folders = load_folders(store.root())?;
    let mut summary = Summary::default();
    for channel in channels {
        let name = clean_name(&channel.name, 80);
        let existing = folders
            .iter()
            .find(|folder| folder.parent.as_deref() == parent && folder.name.eq_ignore_ascii_case(&name))
            .map(|folder| folder.id.clone());
        let folder = match existing {
            Some(id) => id,
            None => {
                let made = store.create_folder(&name, parent)?;
                let id = made.id.clone();
                folders.push(made.clone());
                summary.folders.push(made);
                id
            }
        };
        for block in &channel.blocks {
            let key = format!("arena:block:{}", block.id);
            if !known.insert(key.clone()) {
                summary.skipped += 1;
                continue;
            }
            let added = item(block, key, &mut zip).and_then(|item| store.add(item, Some(&folder)));
            match added {
                Ok(tile) => summary.added.push(tile),
                Err(err) => summary.failures.push(format!("{}: {err:#}", block_label(block))),
            }
        }
    }
    Ok(summary)
}

fn block_label(block: &Block) -> String {
    [&block.title, &block.filename]
        .into_iter()
        .find(|text| !text.is_empty())
        .cloned()
        .unwrap_or_else(|| format!("block {}", block.id))
}

/// A block as the server makes it an item: blocks saved from X are posts, named after their text.
fn item(block: &Block, key: String, zip: &mut ZipArchive<File>) -> anyhow::Result<NewItem> {
    static X_TITLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*?) on X:? @?([A-Za-z0-9_]{1,30})\b").expect("a valid pattern"));
    static X_STATUS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^https?://(?:www\.)?(?:x|twitter)\.com/([A-Za-z0-9_]{1,30})/status/(\d+)")
            .expect("a valid pattern")
    });
    let x_title = X_TITLE.captures(&block.title);
    let x_status = X_STATUS.captures(&block.source);
    let from_x = x_title.is_some() || x_status.is_some();
    let first_line = block.description.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let mut name = if from_x && !first_line.is_empty() {
        first_line.to_string()
    } else {
        [block.title.as_str(), first_line, block.filename.as_str()]
            .into_iter()
            .find(|text| !text.is_empty())
            .unwrap_or("Untitled")
            .to_string()
    };
    if name.chars().count() > 100 {
        name = format!("{}\u{2026}", name.chars().take(98).collect::<String>().trim_end());
    }
    let common = NewItem {
        name,
        source: if from_x { "x" } else { "arena" },
        url: Some(if block.source.is_empty() {
            format!("https://www.are.na/block/{}", block.id)
        } else {
            block.source.clone()
        }),
        media_url: Some(key),
        text: Some(block.description.clone()).filter(|text| !text.is_empty()),
        author: x_title.as_ref().map(|found| found[1].to_string()),
        author_handle: x_title
            .as_ref()
            .map(|found| found[2].to_string())
            .or_else(|| x_status.as_ref().map(|found| found[1].to_string())),
        posted: block.created,
        ..NewItem::default()
    };
    let Some(entry) = block.entry else {
        let name = if block.title.is_empty() { common.name.clone() } else { block.title.clone() };
        return Ok(NewItem { kind: Some("bookmark"), name, ..common });
    };
    let mut bytes = Vec::new();
    zip.by_index(entry)?.read_to_end(&mut bytes).with_context(|| format!("reading {}", block.filename))?;
    let ext = block.filename.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
    let video = kind_of(&ext) == "video";
    Ok(NewItem {
        kind: video.then_some("video"),
        mime: video.then(|| format!("video/{}", if ext == "mov" { "quicktime" } else { ext.as_str() })),
        media: Some(Media::Bytes(bytes)),
        ext,
        ..common
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::catalog;

    fn export(dir: &Path) -> std::path::PathBuf {
        let path = dir.join("arena-export.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let csv = "\u{feff}ID,Filename,Title,Description,Created At,Updated At,Source\n\
                   1,red.png,A red square,\"Plain, and \"\"red\"\"\",2023-05-01 12:34:56 UTC,,https://example.com/red\n\
                   2,,A link,,2023-05-02 08:00:00 UTC,,https://example.com/page\n\
                   3,clip.mp4,Some One on X @someone,\"The post's words\nsecond line\",,,https://x.com/someone/status/42\n";
        zip.start_file("moodboard-abc123def4/moodboard-abc123def4.csv", options).unwrap();
        zip.write_all(csv.as_bytes()).unwrap();
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(5, 3, image::Rgba([255, 0, 0, 255]))
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut png))
            .unwrap();
        zip.start_file("moodboard-abc123def4/red.png", options).unwrap();
        zip.write_all(&png).unwrap();
        zip.start_file("moodboard-abc123def4/clip.mp4", options).unwrap();
        zip.write_all(b"not really a video").unwrap();
        zip.start_file("__MACOSX/moodboard-abc123def4/._red.png", options).unwrap();
        zip.write_all(b"junk").unwrap();
        zip.finish().unwrap();
        path
    }

    #[test]
    fn csv_keeps_quoted_commas_quotes_and_line_breaks() {
        let rows = parse_csv("a,\"b, c\",\"say \"\"hi\"\"\"\r\n\"two\nlines\",,x\n\n");
        assert_eq!(rows, [vec!["a", "b, c", "say \"hi\""], vec!["two\nlines", "", "x"]]);
    }

    #[test]
    fn a_channel_is_named_without_its_id() {
        assert_eq!(channel_name("interface-nhlps28vt6m"), "interface");
        assert_eq!(channel_name("design_refs-abc123def4"), "design refs");
        assert_eq!(channel_name("x"), "x");
        assert_eq!(parse_date("2023-05-01 12:34:56 UTC"), Some(1682944496000));
    }

    #[test]
    fn an_export_becomes_a_folder_of_items_once() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library");
        crate::store::create_library(&library).unwrap();
        let path = export(dir.path());
        let channels = read(&path).unwrap().expect("an Are.na export");
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "moodboard");
        assert_eq!(channels[0].blocks.len(), 3);

        let store = Store::open(&library);
        let mut known = HashSet::new();
        let summary = import(&path, &channels, &store, None, &mut known).unwrap();
        assert!(summary.failures.is_empty(), "{:?}", summary.failures);
        assert_eq!(summary.folders.len(), 1);
        assert_eq!(summary.added.len(), 3);
        let by_name = |name: &str| summary.added.iter().find(|tile| tile.name == name).unwrap();
        let red = by_name("A red square");
        assert_eq!((red.kind.as_str(), red.width, red.source.as_str()), ("image", Some(5), "arena"));
        assert_eq!(red.text, "Plain, and \"red\"");
        assert_eq!(red.posted, Some(1682944496000));
        assert_eq!(red.url.as_deref(), Some("https://example.com/red"));
        assert_eq!(by_name("A link").kind, "bookmark");
        let post = by_name("The post's words");
        assert_eq!((post.kind.as_str(), post.source.as_str(), post.author.as_str()), ("video", "x", "Some One"));

        let again = import(&path, &channels, &store, None, &mut known).unwrap();
        assert_eq!((again.added.len(), again.skipped, again.folders.len()), (0, 3, 0));
        let catalog = catalog::load(&library, None).unwrap();
        assert_eq!(catalog.tiles.len(), 3);
        assert!(catalog.tiles.iter().all(|tile| tile.folders == [summary.folders[0].id.clone()]));
    }

    #[test]
    fn a_zip_without_channels_is_not_an_export() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plain.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("notes.csv", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"name,size\na,1\n").unwrap();
        zip.finish().unwrap();
        assert_eq!(read(&path).unwrap(), None);
    }
}
