use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use abacus_core::{Board, Item, Library, Millis};
use anyhow::{Context, bail};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags, params};

use crate::{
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
        if let Some(bad) = tiles.iter().find(|tile| !abacus_core::is_valid_id(&tile.id)) {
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
                    &abacus_core::Folder {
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
                        Err(abacus_core::Error::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {}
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

    pub fn read_board(&self, folder: &str) -> anyhow::Result<Option<Board>> {
        match &self.format {
            Format::Metadata(library) => match library.read_board(folder) {
                Ok(board) => Ok(Some(board)),
                Err(abacus_core::Error::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(None),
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

    /// Copies a file into the library as a new item: the media first, the record last, so an item never exists
    /// without its media. The old format also gets a thumbnail, which its web app needs and nothing makes for it.
    pub fn import(&self, source: &Path, folder: Option<&str>) -> anyhow::Result<Tile> {
        if !source.is_file() {
            bail!("{} is not a file", source.display());
        }
        let id = new_id();
        let name = clean_name(source.file_name().and_then(|name| name.to_str()).unwrap_or("file"), 120);
        let ext = source.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
        let kind = kind_of(&ext);
        let dest = self.root.join("files").join(&id).join(&name);
        fs::create_dir_all(dest.parent().context("a file without a folder")?)?;
        fs::copy(source, &dest).with_context(|| format!("copying {}", source.display()))?;
        let size = fs::metadata(&dest)?.len();
        let (width, height) = match image::image_dimensions(&dest) {
            Ok((width, height)) => (Some(width), Some(height)),
            Err(_) => (None, None),
        };
        let now = Millis::now();
        let item = Item {
            name: name.clone(),
            kind: kind.to_string(),
            file: Some(name.clone()),
            mime: None,
            width,
            height,
            duration: None,
            size,
            source: "upload".into(),
            url: None,
            media_url: None,
            author: None,
            author_handle: None,
            author_avatar: None,
            text: None,
            description: None,
            notes: None,
            rating: 0,
            tags: Vec::new(),
            folders: folder.map(|folder| vec![folder.to_string()]).unwrap_or_default(),
            posted: None,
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
                let thumb = matches!(kind, "image" | "gif").then(|| self.legacy_thumbnail(&id, &dest)).flatten();
                let thumb_name =
                    thumb.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned());
                let conn = self.connect()?;
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO items (id, name, type, ext, file, thumb, width, height, size, source, rating, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'upload', 0, ?10, ?10)",
                    params![id, name, kind, ext, format!("{id}/{name}"), thumb_name, width, height, size as i64, now.0],
                )?;
                for folder in &item.folders {
                    tx.execute(
                        "INSERT INTO item_folders (item_id, folder_id, added_at) VALUES (?1, ?2, ?3)",
                        params![id, folder, now.0],
                    )?;
                }
                tx.commit()?;
                thumb
            }
        };
        Ok(Tile::from_item(id, item, Some(dest), thumb))
    }

    fn legacy_thumbnail(&self, id: &str, file: &Path) -> Option<PathBuf> {
        let mut picture = decode::decode_file(file, Fit::Edge(720)).ok()?;
        decode::flatten(&mut picture, BACKDROP);
        let path = self.root.join("thumbs").join(format!("{id}.jpg"));
        decode::write_jpeg(&path, &picture, 80).ok()?;
        Some(path)
    }

    fn change_folder(
        &self,
        id: &str,
        change: impl FnOnce(&mut abacus_core::Folder),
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

/// Makes an empty library in the new format, in `dir` when it is empty or doesn't exist yet, else in `dir/Abacus`,
/// so choosing a folder full of other things never mixes a library into them. A library already there is left as it
/// is. Returns the library's folder.
pub fn create_library(dir: &Path) -> anyhow::Result<PathBuf> {
    let root = if is_library(dir) || is_empty(dir)? { dir.to_path_buf() } else { dir.join("Abacus") };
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
fn new_id() -> String {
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
                deleted_at INTEGER, text TEXT, description TEXT, author TEXT, author_handle TEXT, url TEXT,
                duration REAL, posted_at INTEGER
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

        let imported = store.import(&png(root), Some(&folder.id)).unwrap();
        assert!(imported.file.as_ref().unwrap().is_file());
        assert_eq!((imported.width, imported.height), (Some(4), Some(2)));
        assert_eq!(imported.folders, [folder.id.clone()]);
        assert!(abacus_core::is_valid_id(&imported.id));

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

        let busy = dir.path().join("busy");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("notes.txt"), b"mine").unwrap();
        assert_eq!(create_library(&busy).unwrap(), busy.join("Abacus"));
        assert!(catalog::is_library(&busy.join("Abacus")));

        std::fs::write(busy.join("Abacus/stray.txt"), b"x").unwrap();
        std::fs::remove_dir_all(busy.join("Abacus/metadata")).unwrap();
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
