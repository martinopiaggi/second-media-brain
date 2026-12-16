use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, bail};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use second_media_brain_core::{Board, Item, Library, Millis};
use serde_json::{Map, Value};

use crate::{
    appearance::{self, Change},
    catalog::{Folder, Tile, is_library, load_folders},
    decode::{self, Fit},
    thumbs::{BACKDROP, Cache},
};

/// The colours the web app offers for folders.
pub const FOLDER_COLORS: [&str; 8] =
    ["#ff6b6b", "#ff9f43", "#feca57", "#1dd1a1", "#48dbfb", "#5b8cff", "#a55eea", "#ff6bcb"];

/// Which part of an item an edit changed: the store writes that part from the tile it is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Notes,
    Rating,
    Tags,
    Folders,
    Trashed,
}

/// A new item, as an import found it: a picture, a GIF or a video. What isn't known stays empty: the kind follows
/// from the media.
#[derive(Debug, Default)]
pub struct NewItem {
    pub name: String,
    pub kind: Option<&'static str>,
    pub media: Option<Media>,
    /// The media's extension, without the dot.
    pub ext: String,
    pub mime: Option<String>,
    /// `upload`, `web`, `x`, …
    pub source: &'static str,
    /// The page it came from.
    pub url: Option<String>,
    /// Where the media was downloaded from: imports skip addresses already in the library.
    pub media_url: Option<String>,
    pub author: Option<String>,
    pub author_handle: Option<String>,
    pub author_avatar: Option<String>,
    pub text: Option<String>,
    pub posted: Option<i64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration: Option<f64>,
    /// A video's poster: what the old format's thumbnail is made from.
    pub poster: Option<Vec<u8>>,
    pub tags: Vec<String>,
    pub notes: Option<String>,
}

#[derive(Debug)]
pub enum Media {
    /// Downloaded into memory: pictures.
    Bytes(Vec<u8>),
    /// A file of someone's, copied in and left where it is.
    Copy(PathBuf),
    /// A download beside the library's media, moved into place: videos.
    Move(PathBuf),
}

/// Writes to a library, in the shape the web app writes it, in whichever of the two formats it is.
pub struct Store {
    root: PathBuf,
    format: Format,
}

enum Format {
    Metadata(Library),
    Legacy,
}

impl Store {
    pub fn open(root: &Path) -> Store {
        let format =
            if root.join("metadata").is_dir() { Format::Metadata(Library::open(root)) } else { Format::Legacy };
        Store { root: root.to_path_buf(), format }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Writes `field` of every tile. The old format does it in one transaction; the new one writes a file per item,
    /// several at once, since each waits for the disk.
    pub fn save(&self, tiles: &[&Tile], field: Field) -> anyhow::Result<()> {
        match &self.format {
            Format::Metadata(library) => tiles.par_iter().try_for_each(|tile| {
                let mut item = library.read_item(&tile.id)?;
                match field {
                    Field::Name => item.name = tile.name.clone(),
                    Field::Notes => item.notes = (!tile.notes.is_empty()).then(|| tile.notes.clone()),
                    Field::Rating => item.rating = tile.rating.min(5),
                    Field::Tags => item.tags = tile.tags.clone(),
                    Field::Folders => item.folders = tile.folders.clone(),
                    Field::Trashed => item.trashed = tile.trashed.map(Millis),
                }
                item.updated = Millis::now();
                anyhow::Ok(library.write_item(&tile.id, &item)?)
            }),
            Format::Legacy => {
                let conn = self.connect()?;
                let tx = conn.unchecked_transaction()?;
                let now = Millis::now().0;
                for tile in tiles {
                    let id = tile.id.as_str();
                    match field {
                        Field::Name => {
                            tx.prepare_cached("UPDATE items SET name = ?1 WHERE id = ?2")?
                                .execute(params![tile.name, id])?;
                        }
                        Field::Notes => {
                            tx.prepare_cached("UPDATE items SET notes = ?1 WHERE id = ?2")?
                                .execute(params![tile.notes, id])?;
                        }
                        Field::Rating => {
                            tx.prepare_cached("UPDATE items SET rating = ?1 WHERE id = ?2")?
                                .execute(params![tile.rating.min(5), id])?;
                        }
                        Field::Trashed => {
                            tx.prepare_cached("UPDATE items SET deleted_at = ?1 WHERE id = ?2")?
                                .execute(params![tile.trashed, id])?;
                        }
                        Field::Tags => {
                            tx.prepare_cached("DELETE FROM item_tags WHERE item_id = ?1")?.execute([id])?;
                            for tag in &tile.tags {
                                tx.prepare_cached("INSERT INTO item_tags (item_id, tag) VALUES (?1, ?2)")?
                                    .execute(params![id, tag])?;
                            }
                        }
                        Field::Folders => {
                            tx.prepare_cached("DELETE FROM item_folders WHERE item_id = ?1")?.execute([id])?;
                            for folder in &tile.folders {
                                tx.prepare_cached(
                                    "INSERT INTO item_folders (item_id, folder_id, added_at) VALUES (?1, ?2, ?3)",
                                )?
                                .execute(params![id, folder, now])?;
                            }
                        }
                    }
                    tx.prepare_cached("UPDATE items SET updated_at = ?1 WHERE id = ?2")?.execute(params![now, id])?;
                }
                tx.commit()?;
                Ok(())
            }
        }
    }

    /// Removes the items and their media for good. The record goes first: without it the item is gone everywhere,
    /// and media left behind by a failure is only clutter.
    pub fn delete_forever(&self, tiles: &[&Tile], cache: &Cache) -> anyhow::Result<()> {
        if let Some(bad) = tiles.iter().find(|tile| !second_media_brain_core::is_valid_id(&tile.id)) {
            bail!("refusing to delete an item with the id {:?}", bad.id);
        }
        match &self.format {
            Format::Metadata(library) => {
                for tile in tiles {
                    library.remove_item(&tile.id)?;
                }
            }
            Format::Legacy => {
                let conn = self.connect()?;
                let tx = conn.unchecked_transaction()?;
                for tile in tiles {
                    tx.execute("DELETE FROM item_tags WHERE item_id = ?1", [&tile.id])?;
                    tx.execute("DELETE FROM item_folders WHERE item_id = ?1", [&tile.id])?;
                    tx.execute("DELETE FROM items WHERE id = ?1", [&tile.id])?;
                }
                tx.commit()?;
            }
        }
        for tile in tiles {
            remove_if_present(&self.root.join("files").join(&tile.id))?;
            if let Some(thumb) = &tile.thumb {
                remove_if_present(thumb)?;
            }
            cache.remove(&tile.id).with_context(|| format!("removing the thumbnails of {}", tile.id))?;
        }
        Ok(())
    }

    pub fn create_folder(&self, name: &str, parent: Option<&str>) -> anyhow::Result<Folder> {
        let folder =
            Folder { id: new_id(), name: clean_name(name, 80), parent: parent.map(str::to_string), color: None };
        match &self.format {
            Format::Metadata(library) => {
                let order = load_folders(&self.root)?.len() as f64 + 1.;
                library.write_folder(
                    &folder.id,
                    &second_media_brain_core::Folder {
                        name: folder.name.clone(),
                        parent: folder.parent.clone(),
                        color: None,
                        order,
                        created: Millis::now(),
                        extra: Default::default(),
                    },
                )?;
            }
            Format::Legacy => {
                let conn = self.connect()?;
                conn.execute(
                    "INSERT INTO folders (id, name, parent_id, color, sort, created_at)
                     VALUES (?1, ?2, ?3, NULL, (SELECT COALESCE(MAX(sort), 0) + 1 FROM folders), ?4)",
                    params![folder.id, folder.name, folder.parent, Millis::now().0],
                )?;
            }
        }
        Ok(folder)
    }

    pub fn rename_folder(&self, id: &str, name: &str) -> anyhow::Result<String> {
        let name = clean_name(name, 80);
        self.change_folder(
            id,
            |folder| folder.name = name.clone(),
            "UPDATE folders SET name = ?1 WHERE id = ?2",
            &name,
        )?;
        Ok(name)
    }

    pub fn set_folder_color(&self, id: &str, color: Option<&str>) -> anyhow::Result<()> {
        if let Some(color) = color
            && !FOLDER_COLORS.contains(&color)
        {
            bail!("{color} is not a folder colour");
        }
        self.change_folder(
            id,
            |folder| folder.color = color.map(str::to_string),
            "UPDATE folders SET color = ?1 WHERE id = ?2",
            &color,
        )
    }

    /// Puts the folder inside `parent`, or at the top level. Refuses to put a folder inside itself or its subfolders.
    pub fn set_folder_parent(&self, id: &str, parent: Option<&str>) -> anyhow::Result<()> {
        if let Some(parent) = parent {
            let folders = load_folders(&self.root)?;
            let mut walk = Some(parent.to_string());
            while let Some(current) = walk {
                if current == id {
                    bail!("a folder can't go inside itself");
                }
                walk = folders.iter().find(|folder| folder.id == current).and_then(|folder| folder.parent.clone());
            }
        }
        self.change_folder(
            id,
            |folder| folder.parent = parent.map(str::to_string),
            "UPDATE folders SET parent_id = ?1 WHERE id = ?2",
            &parent,
        )
    }

    /// Deletes the folders (a folder and its subfolders, as the caller lists them) and their boards. Items stay.
    pub fn delete_folders(&self, ids: &[String]) -> anyhow::Result<()> {
        match &self.format {
            Format::Metadata(library) => {
                for id in ids {
                    match library.remove_board(id) {
                        Err(second_media_brain_core::Error::Io { source, .. })
                            if source.kind() == io::ErrorKind::NotFound => {}
                        other => other?,
                    }
                    library.remove_folder(id)?;
                }
            }
            Format::Legacy => {
                let conn = self.connect()?;
                let tx = conn.unchecked_transaction()?;
                for id in ids {
                    tx.execute("DELETE FROM item_folders WHERE folder_id = ?1", [id])?;
                    tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
                }
                tx.commit()?;
            }
        }
        Ok(())
    }

    /// The appearance the library's shared settings hold, as the web app wrote it; None until someone chose one.
    pub fn read_appearance(&self) -> anyhow::Result<Option<Value>> {
        match &self.format {
            Format::Metadata(library) => Ok(library.read_settings()?.get(appearance::KEY).cloned()),
            Format::Legacy => {
                let path = self.root.join("library.db");
                let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .with_context(|| format!("opening {}", path.display()))?;
                let has_settings: bool = conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'settings')",
                    [],
                    |row| row.get(0),
                )?;
                if !has_settings {
                    return Ok(None);
                }
                let text: Option<String> = conn
                    .query_row("SELECT value FROM settings WHERE key = ?1", [appearance::KEY], |row| row.get(0))
                    .optional()?;
                Ok(text.map(|text| serde_json::from_str(&text)).transpose()?)
            }
        }
    }

    /// Writes one choice of the appearance, keeping the others and any key a newer version added, as the server's
    /// updateAppearance does.
    pub fn change_appearance(&self, change: Change) -> anyhow::Result<()> {
        let mut stored: Map<String, Value> =
            self.read_appearance()?.and_then(|stored| stored.as_object().cloned()).unwrap_or_default();
        change.apply_to(&mut stored);
        match &self.format {
            Format::Metadata(library) => {
                let mut settings = library.read_settings()?;
                settings.insert(appearance::KEY.to_string(), Value::Object(stored));
                Ok(library.write_settings(&settings)?)
            }
            Format::Legacy => {
                let conn = self.connect()?;
                conn.execute("CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)", [])?;
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![appearance::KEY, serde_json::to_string(&stored)?],
                )?;
                Ok(())
            }
        }
    }

    pub fn read_board(&self, folder: &str) -> anyhow::Result<Option<Board>> {
        match &self.format {
            Format::Metadata(library) => match library.read_board(folder) {
                Ok(board) => Ok(Some(board)),
                Err(second_media_brain_core::Error::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                    Ok(None)
                }
                Err(err) => Err(err.into()),
            },
            Format::Legacy => {
                let conn = self.connect()?;
                let text: Option<String> =
                    conn.query_row("SELECT board FROM folders WHERE id = ?1", [folder], |row| row.get(0))?;
                Ok(text.filter(|text| !text.is_empty()).map(|text| serde_json::from_str(&text)).transpose()?)
            }
        }
    }

    pub fn write_board(&self, folder: &str, board: &Board) -> anyhow::Result<()> {
        match &self.format {
            Format::Metadata(library) => Ok(library.write_board(folder, board)?),
            Format::Legacy => {
                let conn = self.connect()?;
                conn.execute(
                    "UPDATE folders SET board = ?1 WHERE id = ?2",
                    params![serde_json::to_string(board)?, folder],
                )?;
                Ok(())
            }
        }
    }

    /// Copies a file into the library as a new item, named after the file as the web app names uploads.
    pub fn import(&self, source: &Path, folder: Option<&str>) -> anyhow::Result<Tile> {
        if !source.is_file() {
            bail!("{} is not a file", source.display());
        }
        let name = source.file_stem().and_then(|name| name.to_str()).unwrap_or("file").to_string();
        let ext = source.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
        let media = Some(Media::Copy(source.to_path_buf()));
        self.add(NewItem { name, ext, source: "upload", media, ..NewItem::default() }, folder)
    }

    /// Adds a picture, GIF or video: the media first, the record last, so an item never exists without its media.
    /// Anything else is refused. The old format also gets a thumbnail, which its web app needs and nothing else makes.
    pub fn add(&self, new: NewItem, folder: Option<&str>) -> anyhow::Result<Tile> {
        let ext = new.ext.trim_start_matches('.').to_ascii_lowercase();
        let video = new.mime.as_deref().is_some_and(|mime| mime.starts_with("video/"));
        let kind = match (new.kind, kind_of(&ext)) {
            (Some(kind), _) => kind,
            (None, _) if video => "video",
            (None, "file") => bail!("only pictures, GIFs and videos can be added (not .{ext})"),
            (None, kind) => kind,
        };
        let Some(media) = &new.media else { bail!("nothing to add: no picture or video") };
        let id = new_id();
        let name = clean_name(&new.name, 120);
        let file_name = match ext.as_str() {
            "" => clean_name(&name, 80),
            ext => format!("{}.{ext}", clean_name(&name, 80)),
        };
        let dest = self.place_media(&id, &file_name, media)?;
        let size = fs::metadata(&dest)?.len();
        let measured = image::image_dimensions(&dest).ok();
        let now = Millis::now();
        let item = Item {
            name,
            kind: kind.to_string(),
            file: Some(file_name),
            mime: new.mime,
            width: new.width.or(measured.map(|(width, _)| width)),
            height: new.height.or(measured.map(|(_, height)| height)),
            duration: new.duration,
            size,
            source: new.source.to_string(),
            url: new.url,
            media_url: new.media_url,
            author: new.author,
            author_handle: new.author_handle,
            author_avatar: new.author_avatar,
            text: new.text,
            description: None,
            notes: new.notes.filter(|notes| !notes.trim().is_empty()),
            rating: 0,
            tags: normalize_tags(&new.tags),
            folders: folder.map(|folder| vec![folder.to_string()]).unwrap_or_default(),
            posted: new.posted.map(Millis),
            created: now,
            updated: now,
            trashed: None,
            extra: Default::default(),
        };
        let thumb = match &self.format {
            Format::Metadata(library) => {
                library.write_item(&id, &item)?;
                None
            }
            Format::Legacy => {
                let thumb = self.legacy_thumbnail(&id, new.poster.as_deref(), &dest);
                self.insert_legacy(&id, &item, &ext, thumb.as_deref())?;
                thumb
            }
        };
        Ok(Tile::from_item(id, item, Some(dest), thumb))
    }

    fn place_media(&self, id: &str, file_name: &str, media: &Media) -> anyhow::Result<PathBuf> {
        let dest = self.root.join("files").join(id).join(file_name);
        fs::create_dir_all(dest.parent().context("a file without a folder")?)?;
        let placed = match media {
            Media::Bytes(bytes) => fs::write(&dest, bytes),
            Media::Copy(source) => fs::copy(source, &dest).map(drop),
            Media::Move(source) => fs::rename(source, &dest),
        };
        placed.with_context(|| format!("writing {}", dest.display()))?;
        Ok(dest)
    }

    fn insert_legacy(&self, id: &str, item: &Item, ext: &str, thumb: Option<&Path>) -> anyhow::Result<()> {
        let thumb_name = thumb.and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned());
        let file = item.file.as_ref().map(|file| format!("{id}/{file}"));
        let (created, posted) = (item.created.0, item.posted.map(|posted| posted.0));
        let conn = self.connect()?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO items (id, name, type, ext, mime, file, thumb, width, height, duration, size, url, media_url,
                source, author, author_handle, author_avatar, text, description, notes, rating, posted_at, created_at,
                updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, 0, ?21, ?22,
                ?22)",
            params![
                id,
                item.name,
                item.kind,
                (!ext.is_empty()).then_some(ext),
                item.mime,
                file,
                thumb_name,
                item.width,
                item.height,
                item.duration,
                item.size as i64,
                item.url,
                item.media_url,
                item.source,
                item.author,
                item.author_handle,
                item.author_avatar,
                item.text,
                item.description,
                item.notes,
                posted,
                created
            ],
        )?;
        for folder in &item.folders {
            tx.execute(
                "INSERT INTO item_folders (item_id, folder_id, added_at) VALUES (?1, ?2, ?3)",
                params![id, folder, created],
            )?;
        }
        for tag in &item.tags {
            tx.execute("INSERT INTO item_tags (item_id, tag) VALUES (?1, ?2)", params![id, tag])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The thumbnail the old format's web app shows: from a video's poster when there is one, else from the media,
    /// pictures as they are and videos as Windows sees them. None when neither can be read.
    fn legacy_thumbnail(&self, id: &str, poster: Option<&[u8]>, media: &Path) -> Option<PathBuf> {
        let mut picture = match poster {
            Some(poster) => decode::decode_bytes(poster, Fit::Edge(720)).ok()?,
            None => decode::decode_file(media, Fit::Edge(720)).ok()?,
        };
        decode::flatten(&mut picture, BACKDROP);
        let path = self.root.join("thumbs").join(format!("{id}.jpg"));
        decode::write_jpeg(&path, &picture, 80).ok()?;
        Some(path)
    }

    fn change_folder(
        &self,
        id: &str,
        change: impl FnOnce(&mut second_media_brain_core::Folder),
        sql: &str,
        value: &dyn rusqlite::ToSql,
    ) -> anyhow::Result<()> {
        match &self.format {
            Format::Metadata(library) => {
                let mut folder = library.read_folder(id)?;
                change(&mut folder);
                Ok(library.write_folder(id, &folder)?)
            }
            Format::Legacy => {
                self.connect()?.execute(sql, params![value, id])?;
                Ok(())
            }
        }
    }

    fn connect(&self) -> anyhow::Result<Connection> {
        let path = self.root.join("library.db");
        let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(conn)
    }
}

/// Use an empty folder directly, or a dedicated subfolder beside other files. Reuse an existing library,
/// including one created under the old name, rather than silently starting a second one.
pub fn create_library(dir: &Path) -> anyhow::Result<PathBuf> {
    let root = if is_library(dir) || is_empty(dir)? {
        dir.to_path_buf()
    } else {
        let current = dir.join("Second Media Brain");
        let legacy = dir.join("Abacus");
        if !current.exists() && is_library(&legacy) { legacy } else { current }
    };
    if is_library(&root) {
        return Ok(root);
    }
    if !is_empty(&root)? {
        bail!("{} already holds other files: choose an empty folder", root.display());
    }
    let library = Library::open(&root);
    let metadata = library.metadata_dir();
    for dir in [metadata.join("items"), metadata.join("folders"), library.files_dir().to_path_buf()] {
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    Ok(root)
}

fn is_empty(dir: &Path) -> anyhow::Result<bool> {
    match fs::read_dir(dir) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(err) => Err(err).with_context(|| format!("reading {}", dir.display())),
    }
}

pub fn kind_of(ext: &str) -> &'static str {
    match ext {
        "gif" => "gif",
        "jpg" | "jpeg" | "png" | "webp" | "bmp" | "avif" | "heic" | "heif" | "tif" | "tiff" => "image",
        "mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v" => "video",
        _ => "file",
    }
}

/// The same rules as the web app's: no characters a file system rejects, single spaces, at most `max` characters.
pub fn clean_name(name: &str, max: usize) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if matches!(ch, '/' | '\\' | '?' | '%' | '*' | ':' | '|' | '"' | '<' | '>') || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let cleaned: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect();
    match cleaned.trim() {
        "" => "untitled".into(),
        trimmed => trimmed.to_string(),
    }
}

/// Tags with single spaces, at most 40 characters, and no two that differ only in case.
pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag: String = tag.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
        if !tag.is_empty() && !out.iter().any(|have| have.eq_ignore_ascii_case(&tag)) {
            out.push(tag);
        }
    }
    out
}

/// The web app's id: the time in base 36, then 12 random hex digits.
pub fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut time = Millis::now().0.max(0) as u64;
    let mut digits = Vec::new();
    while time > 0 {
        digits.push(char::from_digit((time % 36) as u32, 36).unwrap_or('0'));
        time /= 36;
    }
    let random = std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("{}{:012x}", digits.iter().rev().collect::<String>(), random & 0xffff_ffff_ffff)
}

fn remove_if_present(path: &Path) -> anyhow::Result<()> {
    let removed = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    match removed {
        Err(err) if err.kind() != io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn legacy_library() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let conn = Connection::open(root.path().join("library.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE items (
                id TEXT PRIMARY KEY, name TEXT, type TEXT, ext TEXT, mime TEXT, file TEXT, thumb TEXT,
                width INTEGER, height INTEGER, size INTEGER NOT NULL DEFAULT 0, source TEXT NOT NULL DEFAULT 'upload',
                rating INTEGER NOT NULL DEFAULT 0, notes TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                deleted_at INTEGER, text TEXT, description TEXT, author TEXT, author_handle TEXT, author_avatar TEXT,
                url TEXT, media_url TEXT, duration REAL, posted_at INTEGER
            );
            CREATE TABLE item_tags (item_id TEXT, tag TEXT);
            CREATE TABLE item_folders (item_id TEXT, folder_id TEXT, added_at INTEGER);
            CREATE TABLE folders (
                id TEXT PRIMARY KEY, name TEXT, parent_id TEXT, color TEXT, sort REAL, created_at INTEGER, board TEXT
            );
            INSERT INTO items (id, name, type, created_at, updated_at) VALUES ('a', 'Alpha', 'image', 1, 1);
            INSERT INTO items (id, name, type, created_at, updated_at) VALUES ('b', 'Beta', 'image', 2, 2);",
        )
        .unwrap();
        root
    }

    fn metadata_library() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(root.path());
        library.write_item("a", &catalog::tests::item("Alpha", 1)).unwrap();
        library.write_item("b", &catalog::tests::item("Beta", 2)).unwrap();
        root
    }

    fn png(dir: &Path) -> PathBuf {
        let path = dir.join("drop.png");
        image::RgbaImage::from_pixel(4, 2, image::Rgba([1, 2, 3, 255])).save(&path).unwrap();
        path
    }

    fn round_trip(root: &Path) {
        let store = Store::open(root);
        let cache = Cache::new(root.join("cache"));
        let mut tiles = catalog::load(root, None).unwrap().tiles;
        for tile in &mut tiles {
            tile.rating = 4;
            tile.tags = normalize_tags(&["Red".into(), " red ".into(), "blue".into()]);
        }
        let refs: Vec<&Tile> = tiles.iter().collect();
        store.save(&refs, Field::Rating).unwrap();
        store.save(&refs, Field::Tags).unwrap();
        let folder = store.create_folder("Ideas", None).unwrap();
        tiles[0].folders = vec![folder.id.clone()];
        store.save(&[&tiles[0]], Field::Folders).unwrap();

        let reloaded = catalog::load(root, None).unwrap();
        assert!(reloaded.tiles.iter().all(|tile| tile.rating == 4 && tile.tags == ["Red", "blue"]));
        assert_eq!(reloaded.tiles.iter().filter(|tile| tile.folders == [folder.id.clone()]).count(), 1);

        let tagged = NewItem {
            name: "Saved".into(),
            ext: "png".into(),
            media: Some(Media::Copy(png(root))),
            tags: vec!["web".into(), "Web".into()],
            notes: Some("for later".into()),
            ..NewItem::default()
        };
        let tagged = store.add(tagged, None).unwrap();
        let reloaded = catalog::load(root, None).unwrap();
        let tagged = reloaded.tiles.iter().find(|tile| tile.id == tagged.id).unwrap();
        assert_eq!((tagged.kind.as_str(), tagged.notes.as_str()), ("image", "for later"));
        assert_eq!(tagged.tags, ["web"]);
        let note = NewItem { name: "A note".into(), ..NewItem::default() };
        assert!(store.add(note, None).is_err(), "only pictures, GIFs and videos get in");
        let document = NewItem { ext: "pdf".into(), media: Some(Media::Bytes(b"%PDF".to_vec())), ..NewItem::default() };
        assert!(store.add(document, None).is_err());

        let imported = store.import(&png(root), Some(&folder.id)).unwrap();
        assert!(imported.file.as_ref().unwrap().is_file());
        assert_eq!((imported.width, imported.height), (Some(4), Some(2)));
        assert_eq!(imported.folders, std::slice::from_ref(&folder.id));
        assert!(second_media_brain_core::is_valid_id(&imported.id));

        let mut trashed = imported.clone();
        trashed.trashed = Some(5);
        store.save(&[&trashed], Field::Trashed).unwrap();
        let reloaded = catalog::load(root, None).unwrap();
        assert_eq!(reloaded.tiles.iter().find(|tile| tile.id == imported.id).unwrap().trashed, Some(5));

        store.delete_forever(&[&trashed], &cache).unwrap();
        assert!(catalog::load(root, None).unwrap().tiles.iter().all(|tile| tile.id != imported.id));
        assert!(!root.join("files").join(&imported.id).exists());

        let child = store.create_folder("Child", Some(&folder.id)).unwrap();
        assert_eq!(store.rename_folder(&child.id, "  Kid / one ").unwrap(), "Kid one");
        store.set_folder_color(&child.id, Some("#ff6b6b")).unwrap();
        assert!(store.set_folder_color(&child.id, Some("red; drop table")).is_err());
        assert!(store.set_folder_parent(&folder.id, Some(&child.id)).is_err());
        store.set_folder_parent(&child.id, None).unwrap();
        let listed = load_folders(root).unwrap();
        let listed = listed.iter().find(|have| have.id == child.id).unwrap();
        assert_eq!(
            (listed.name.as_str(), listed.color.as_deref(), listed.parent.as_deref()),
            ("Kid one", Some("#ff6b6b"), None)
        );

        let board = Board {
            mode: "free".into(),
            view: None,
            spots: Default::default(),
            z_order: vec!["a".into()],
            extra: Default::default(),
        };
        store.write_board(&folder.id, &board).unwrap();
        assert_eq!(store.read_board(&folder.id).unwrap().unwrap().z_order, ["a"]);
        store.delete_folders(&[folder.id.clone(), child.id.clone()]).unwrap();
        assert!(load_folders(root).unwrap().is_empty());

        assert_eq!(store.read_appearance().unwrap(), None);
        store.change_appearance(Change::Scheme(appearance::Scheme::Light)).unwrap();
        store.change_appearance(Change::Accent([1, 2, 3])).unwrap();
        let stored = store.read_appearance().unwrap().unwrap();
        assert_eq!(appearance::Appearance::from_stored(Some(&stored)).scheme, appearance::Scheme::Light);
        assert_eq!((stored["scheme"].as_str(), stored["accent"].as_str()), (Some("light"), Some("#010203")));
    }

    #[test]
    fn edits_round_trip_in_the_old_format() {
        round_trip(legacy_library().path());
    }

    #[test]
    fn edits_round_trip_in_the_new_format() {
        round_trip(metadata_library().path());
    }

    #[test]
    fn a_bad_id_deletes_nothing() {
        let root = metadata_library();
        std::fs::create_dir_all(root.path().join("files")).unwrap();
        let mut bad = catalog::load(root.path(), None).unwrap().tiles.remove(0);
        bad.id = String::new();
        assert!(Store::open(root.path()).delete_forever(&[&bad], &Cache::new(root.path().join("c"))).is_err());
        assert!(root.path().join("files").is_dir());
    }

    #[test]
    fn a_new_library_goes_into_an_empty_folder_or_beside_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        assert_eq!(create_library(&empty).unwrap(), empty);
        assert_eq!(catalog::load(&empty, None).unwrap().tiles.len(), 0);
        assert_eq!(create_library(&empty).unwrap(), empty, "a library is opened as it is");

        let old = dir.path().join("old");
        let legacy = create_library(&old.join("Abacus")).unwrap();
        assert_eq!(create_library(&old).unwrap(), legacy);

        let busy = dir.path().join("busy");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("notes.txt"), b"mine").unwrap();
        assert_eq!(create_library(&busy).unwrap(), busy.join("Second Media Brain"));
        assert!(catalog::is_library(&busy.join("Second Media Brain")));

        std::fs::write(busy.join("Second Media Brain/stray.txt"), b"x").unwrap();
        std::fs::remove_dir_all(busy.join("Second Media Brain/metadata")).unwrap();
        assert!(create_library(&busy).is_err());
    }

    #[test]
    fn names_and_tags_are_cleaned_like_the_web_app_cleans_them() {
        assert_eq!(clean_name("  a/b:c  ", 120), "a b c");
        assert_eq!(clean_name("???", 120), "untitled");
        assert_eq!(normalize_tags(&["  x  y ".into(), "X Y".into(), "".into()]), ["x y"]);
        assert_eq!(kind_of("gif"), "gif");
    }
}
