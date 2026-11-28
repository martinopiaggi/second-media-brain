use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use abacus_core::{Board, Folder, Library, Millis};
use anyhow::{Context, bail};
use rusqlite::{Connection, OpenFlags};

use crate::{cache::cached_thumb, catalog::Tile};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFolder {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    /// `#rrggbb`
    pub color: Option<String>,
}

/// The colours the web app offers for folders.
pub const FOLDER_COLORS: [&str; 8] = ["#ff6b6b", "#ff9f43", "#feca57", "#1dd1a1", "#48dbfb", "#5b8cff", "#a55eea", "#ff6bcb"];

/// Folders sorted by their order, then by name.
pub fn list_folders(library: &Path) -> anyhow::Result<Vec<LibraryFolder>> {
    if library.join("metadata").is_dir() {
        let store = Library::open(library);
        let mut folders = Vec::new();
        for entry in store.folders()? {
            let folder = store.read_folder(&entry.id)?;
            folders.push((
                folder.order,
                LibraryFolder { id: entry.id, name: folder.name, parent: folder.parent, color: folder.color },
            ));
        }
        folders.sort_by(|(a_order, a), (b_order, b)| {
            a_order
                .total_cmp(b_order)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then(a.id.cmp(&b.id))
        });
        return Ok(folders.into_iter().map(|(_, folder)| folder).collect());
    }
    let conn = open_write(library)?;
    let mut statement =
        conn.prepare("SELECT id, name, parent_id, color FROM folders ORDER BY sort, name COLLATE NOCASE")?;
    let folders = statement
        .query_map([], |row| {
            Ok(LibraryFolder { id: row.get(0)?, name: row.get(1)?, parent: row.get(2)?, color: row.get(3)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(folders)
}

pub fn set_rating(library: &Path, id: &str, rating: u8) -> anyhow::Result<()> {
    let rating = rating.min(5);
    if metadata(library) {
        let store = Library::open(library);
        let mut item = store.read_item(id)?;
        item.rating = rating;
        item.updated = Millis::now();
        return Ok(store.write_item(id, &item)?);
    }
    let conn = open_write(library)?;
    conn.execute(
        "UPDATE items SET rating = ?1, updated_at = ?2 WHERE id = ?3",
        (rating, now_ms(), id),
    )?;
    Ok(())
}

pub fn set_name(library: &Path, id: &str, name: &str) -> anyhow::Result<()> {
    let name = clean_name(name, 120);
    if metadata(library) {
        let store = Library::open(library);
        let mut item = store.read_item(id)?;
        item.name = name;
        item.updated = Millis::now();
        return Ok(store.write_item(id, &item)?);
    }
    let conn = open_write(library)?;
    conn.execute("UPDATE items SET name = ?1, updated_at = ?2 WHERE id = ?3", (name, now_ms(), id))?;
    Ok(())
}

pub fn set_notes(library: &Path, id: &str, notes: &str) -> anyhow::Result<()> {
    let notes = notes.trim();
    if metadata(library) {
        let store = Library::open(library);
        let mut item = store.read_item(id)?;
        item.notes = (!notes.is_empty()).then(|| notes.to_string());
        item.updated = Millis::now();
        return Ok(store.write_item(id, &item)?);
    }
    let conn = open_write(library)?;
    conn.execute(
        "UPDATE items SET notes = ?1, updated_at = ?2 WHERE id = ?3",
        (notes, now_ms(), id),
    )?;
    Ok(())
}

pub fn set_tags(library: &Path, id: &str, tags: &[String]) -> anyhow::Result<()> {
    let tags = normalize_tags(tags);
    if metadata(library) {
        let store = Library::open(library);
        let mut item = store.read_item(id)?;
        item.tags = tags;
        item.updated = Millis::now();
        return Ok(store.write_item(id, &item)?);
    }
    let conn = open_write(library)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM item_tags WHERE item_id = ?1", [id])?;
    for tag in &tags {
        tx.execute("INSERT INTO item_tags (item_id, tag) VALUES (?1, ?2)", (id, tag))?;
    }
    tx.execute("UPDATE items SET updated_at = ?1 WHERE id = ?2", (now_ms(), id))?;
    tx.commit()?;
    Ok(())
}

pub fn set_folders(library: &Path, id: &str, folders: &[String]) -> anyhow::Result<()> {
    if metadata(library) {
        let store = Library::open(library);
        let mut item = store.read_item(id)?;
        item.folders = folders.to_vec();
        item.updated = Millis::now();
        return Ok(store.write_item(id, &item)?);
    }
    let conn = open_write(library)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM item_folders WHERE item_id = ?1", [id])?;
    let stamp = now_ms();
    for folder in folders {
        tx.execute(
            "INSERT INTO item_folders (item_id, folder_id, added_at) VALUES (?1, ?2, ?3)",
            (id, folder, stamp),
        )?;
    }
    tx.execute("UPDATE items SET updated_at = ?1 WHERE id = ?2", (stamp, id))?;
    tx.commit()?;
    Ok(())
}

/// Returns the stamp it was trashed with, so the caller's copy can sort the trash the same way.
pub fn trash(library: &Path, ids: &[String]) -> anyhow::Result<i64> {
    let stamp = now_ms();
    set_trashed(library, ids, Some(stamp))?;
    Ok(stamp)
}

pub fn restore(library: &Path, ids: &[String]) -> anyhow::Result<()> {
    set_trashed(library, ids, None)
}

fn set_trashed(library: &Path, ids: &[String], stamp: Option<i64>) -> anyhow::Result<()> {
    if metadata(library) {
        let store = Library::open(library);
        for id in ids {
            let mut item = store.read_item(id)?;
            item.trashed = stamp.map(Millis);
            item.updated = Millis::now();
            store.write_item(id, &item)?;
        }
        return Ok(());
    }
    let conn = open_write(library)?;
    let tx = conn.unchecked_transaction()?;
    for id in ids {
        tx.execute(
            "UPDATE items SET deleted_at = ?1, updated_at = ?2 WHERE id = ?3",
            (stamp, now_ms(), id),
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Removes the items and their media for good. The record goes first: without it the item is gone everywhere,
/// and media left behind by a failure is only clutter.
pub fn delete_forever(library: &Path, tiles: &[&Tile]) -> anyhow::Result<()> {
    for tile in tiles {
        if !abacus_core::is_valid_id(&tile.id) {
            bail!("refusing to delete an item with the id {:?}", tile.id);
        }
    }
    if metadata(library) {
        let store = Library::open(library);
        for tile in tiles {
            store.remove_item(&tile.id)?;
        }
    } else {
        let conn = open_write(library)?;
        let tx = conn.unchecked_transaction()?;
        for tile in tiles {
            tx.execute("DELETE FROM item_tags WHERE item_id = ?1", [&tile.id])?;
            tx.execute("DELETE FROM item_folders WHERE item_id = ?1", [&tile.id])?;
            tx.execute("DELETE FROM items WHERE id = ?1", [&tile.id])?;
        }
        tx.commit()?;
    }
    for tile in tiles {
        remove_dir_if_present(&library.join("files").join(&tile.id))?;
        if let Some(thumb) = &tile.thumb {
            remove_file_if_present(thumb)?;
        }
        remove_file_if_present(&cached_thumb(&tile.id))?;
    }
    Ok(())
}

fn remove_dir_if_present(path: &Path) -> anyhow::Result<()> {
    match fs::remove_dir_all(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

fn remove_file_if_present(path: &Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

pub fn create_folder(library: &Path, name: &str, parent: Option<&str>) -> anyhow::Result<LibraryFolder> {
    let name = clean_name(name, 80);
    let id = new_id();
    let parent = parent.map(str::to_string);
    if metadata(library) {
        let store = Library::open(library);
        let order = list_folders(library)?.len() as f64 + 1.;
        store.write_folder(
            &id,
            &Folder {
                name: name.clone(),
                parent: parent.clone(),
                color: None,
                order,
                created: Millis::now(),
                extra: Default::default(),
            },
        )?;
        return Ok(LibraryFolder { id, name, parent, color: None });
    }
    let conn = open_write(library)?;
    let sort: f64 = conn.query_row("SELECT COALESCE(MAX(sort), 0) + 1 FROM folders", [], |row| row.get(0))?;
    conn.execute(
        "INSERT INTO folders (id, name, parent_id, color, sort, created_at) VALUES (?1, ?2, ?3, NULL, ?4, ?5)",
        (&id, &name, &parent, sort, now_ms()),
    )?;
    Ok(LibraryFolder { id, name, parent, color: None })
}

/// Deletes the folders (a folder and its subfolders, as the caller lists them) and their boards. Items stay.
pub fn delete_folders(library: &Path, ids: &[String]) -> anyhow::Result<()> {
    if metadata(library) {
        let store = Library::open(library);
        for id in ids {
            match store.remove_board(id) {
                Err(abacus_core::Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {}
                other => other?,
            }
            store.remove_folder(id)?;
        }
        return Ok(());
    }
    let conn = open_write(library)?;
    let tx = conn.unchecked_transaction()?;
    for id in ids {
        tx.execute("DELETE FROM item_folders WHERE folder_id = ?1", [id])?;
        tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
    }
    tx.commit()?;
    Ok(())
}

pub fn set_folder_color(library: &Path, id: &str, color: Option<&str>) -> anyhow::Result<()> {
    if let Some(color) = color
        && !FOLDER_COLORS.contains(&color)
    {
        bail!("{color} is not a folder colour");
    }
    if metadata(library) {
        let store = Library::open(library);
        let mut folder = store.read_folder(id)?;
        folder.color = color.map(str::to_string);
        return Ok(store.write_folder(id, &folder)?);
    }
    let conn = open_write(library)?;
    conn.execute("UPDATE folders SET color = ?1 WHERE id = ?2", (color, id))?;
    Ok(())
}

/// Puts the folder inside `parent`, or at the top level. Refuses to put a folder inside itself or its subfolders.
pub fn set_folder_parent(library: &Path, id: &str, parent: Option<&str>) -> anyhow::Result<()> {
    if let Some(parent) = parent {
        let folders = list_folders(library)?;
        let mut walk = Some(parent.to_string());
        while let Some(current) = walk {
            if current == id {
                bail!("a folder can't go inside itself");
            }
            walk = folders.iter().find(|folder| folder.id == current).and_then(|folder| folder.parent.clone());
        }
    }
    if metadata(library) {
        let store = Library::open(library);
        let mut folder = store.read_folder(id)?;
        folder.parent = parent.map(str::to_string);
        return Ok(store.write_folder(id, &folder)?);
    }
    let conn = open_write(library)?;
    conn.execute("UPDATE folders SET parent_id = ?1 WHERE id = ?2", (parent, id))?;
    Ok(())
}

pub fn rename_folder(library: &Path, id: &str, name: &str) -> anyhow::Result<()> {
    let name = clean_name(name, 80);
    if metadata(library) {
        let store = Library::open(library);
        let mut folder = store.read_folder(id)?;
        folder.name = name;
        return Ok(store.write_folder(id, &folder)?);
    }
    let conn = open_write(library)?;
    conn.execute("UPDATE folders SET name = ?1 WHERE id = ?2", (name, id))?;
    Ok(())
}

pub fn read_board(library: &Path, folder_id: &str) -> anyhow::Result<Option<Board>> {
    if metadata(library) {
        let store = Library::open(library);
        return match store.read_board(folder_id) {
            Ok(board) => Ok(Some(board)),
            Err(abacus_core::Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        };
    }
    let conn = open_write(library)?;
    let text: Option<String> = conn.query_row("SELECT board FROM folders WHERE id = ?1", [folder_id], |row| row.get(0))?;
    Ok(text.filter(|text| !text.is_empty()).map(|text| serde_json::from_str(&text)).transpose()?)
}

pub fn write_board(library: &Path, folder_id: &str, board: &Board) -> anyhow::Result<()> {
    if metadata(library) {
        return Ok(Library::open(library).write_board(folder_id, board)?);
    }
    let text = serde_json::to_string(board)?;
    let conn = open_write(library)?;
    conn.execute("UPDATE folders SET board = ?1 WHERE id = ?2", (text, folder_id))?;
    Ok(())
}

/// Copy a file into the library and return the new item. Images also get a JPEG thumbnail the web app can show.
pub fn import_file(library: &Path, source: &Path, folder: Option<&str>) -> anyhow::Result<Tile> {
    if !source.is_file() {
        bail!("{} is not a file", source.display());
    }
    let id = new_id();
    let name = clean_name(source.file_name().and_then(|n| n.to_str()).unwrap_or("file"), 120);
    let ext = source.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
    let kind = match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" => "image",
        "mp4" | "mov" | "webm" | "mkv" => "video",
        _ => "file",
    };
    let relative = format!("{id}/{name}");
    let dest = library.join("files").join(&relative);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(source, &dest).with_context(|| format!("copying {}", source.display()))?;
    let size = fs::metadata(&dest)?.len();
    let (width, height, thumb_name) = thumbnail(library, &id, &dest, kind == "image")?;
    let folders = folder.map(|id| vec![id.to_string()]).unwrap_or_default();
    let tile = Tile {
        id: id.clone(),
        name: name.clone(),
        kind: kind.to_string(),
        ext: ext.clone(),
        source: "upload".into(),
        width,
        height,
        size,
        thumb: thumb_name.as_ref().map(|name| library.join("thumbs").join(name)),
        file: Some(dest),
        rating: 0,
        tags: Vec::new(),
        notes: String::new(),
        about: String::new(),
        url: None,
        folders: folders.clone(),
        created: now_ms(),
        trashed: None,
    };
    if metadata(library) {
        let store = Library::open(library);
        let stamp = Millis::now();
        store.write_item(
            &id,
            &abacus_core::Item {
                name,
                kind: kind.to_string(),
                file: Some(relative.rsplit_once('/').map(|(_, name)| name.to_string()).unwrap_or(relative)),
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
                folders,
                posted: None,
                created: stamp,
                updated: stamp,
                trashed: None,
                extra: Default::default(),
            },
        )?;
        return Ok(tile);
    }
    let conn = open_write(library)?;
    let stamp = now_ms();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO items (id, name, type, ext, mime, file, thumb, width, height, size, source, rating, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9, 'upload', 0, ?10, ?10)",
        (&id, &name, kind, &ext, &relative, &thumb_name, width, height, size as i64, stamp),
    )?;
    if let Some(folder) = folder {
        tx.execute(
            "INSERT INTO item_folders (item_id, folder_id, added_at) VALUES (?1, ?2, ?3)",
            (&id, folder, stamp),
        )?;
    }
    tx.commit()?;
    Ok(tile)
}

fn thumbnail(library: &Path, id: &str, file: &Path, image: bool) -> anyhow::Result<(Option<u32>, Option<u32>, Option<String>)> {
    if !image {
        return Ok((None, None, None));
    }
    let bytes = fs::read(file)?;
    let decoded = image::load_from_memory(&bytes)?;
    let (width, height) = (decoded.width(), decoded.height());
    let fitted = if width.max(height) > 720 {
        decoded.resize(720, 720, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let name = format!("{id}.jpg");
    let path = library.join("thumbs").join(&name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut rgb = fitted.to_rgb8();
    let (w, h) = rgb.dimensions();
    let out = std::fs::File::create(&path)?;
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(out, 80);
    encoder.encode(rgb.as_mut(), w, h, image::ExtendedColorType::Rgb8)?;
    Ok((Some(width), Some(height), Some(name)))
}

fn metadata(library: &Path) -> bool {
    library.join("metadata").is_dir()
}

fn open_write(library: &Path) -> anyhow::Result<Connection> {
    let path = library.join("library.db");
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .with_context(|| format!("opening {}", path.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(conn)
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn new_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{nanos:x}{count:04x}")
}

fn clean_name(name: &str, max: usize) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | '?' | '%' | '*' | ':' | '|' | '"' | '<' | '>' => ' ',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.chars().take(max).collect::<String>();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() { "untitled".into() } else { cleaned }
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for tag in tags {
        let tag = tag.split_whitespace().collect::<Vec<_>>().join(" ");
        let tag = tag.chars().take(40).collect::<String>();
        if tag.is_empty() || out.iter().any(|have: &String| have.eq_ignore_ascii_case(&tag)) {
            continue;
        }
        out.push(tag);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_tags_folder_and_import_round_trip() {
        let root = std::env::temp_dir().join(format!(
            "abacus-edit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let db = root.join("library.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE items (
                id TEXT PRIMARY KEY, name TEXT, type TEXT, ext TEXT, mime TEXT, file TEXT, thumb TEXT,
                width INTEGER, height INTEGER, size INTEGER NOT NULL DEFAULT 0, source TEXT NOT NULL DEFAULT 'upload',
                rating INTEGER NOT NULL DEFAULT 0, notes TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                deleted_at INTEGER, text TEXT, description TEXT, author TEXT, author_handle TEXT, url TEXT
            );
            CREATE TABLE item_tags (item_id TEXT, tag TEXT);
            CREATE TABLE item_folders (item_id TEXT, folder_id TEXT, added_at INTEGER);
            CREATE TABLE folders (
                id TEXT PRIMARY KEY, name TEXT, parent_id TEXT, color TEXT, sort REAL, created_at INTEGER, board TEXT
            );
            INSERT INTO items (id, name, type, created_at, updated_at) VALUES ('a', 'Alpha', 'image', 1, 1);",
        )
        .unwrap();
        drop(conn);

        set_rating(&root, "a", 4).unwrap();
        set_tags(&root, "a", &["Red".into(), " red ".into(), "blue".into()]).unwrap();
        let folder = create_folder(&root, "Ideas", None).unwrap();
        set_folders(&root, "a", &[folder.id.clone()]).unwrap();

        let catalog = crate::catalog::load(&root, None).unwrap();
        let tile = catalog.tiles.iter().find(|tile| tile.id == "a").unwrap();
        assert_eq!(tile.rating, 4);
        assert_eq!(tile.tags, vec!["Red".to_string(), "blue".to_string()]);
        assert_eq!(tile.folders, vec![folder.id.clone()]);

        let png = root.join("drop.png");
        let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([1, 2, 3, 255]));
        image.save(&png).unwrap();
        let imported = import_file(&root, &png, Some(&folder.id)).unwrap();
        assert!(imported.file.unwrap().is_file());
        assert!(imported.thumb.clone().unwrap().is_file());
        assert_eq!(imported.folders, vec![folder.id.clone()]);

        trash(&root, &[imported.id.clone()]).unwrap();
        let catalog = crate::catalog::load(&root, None).unwrap();
        let trashed = catalog.tiles.iter().find(|tile| tile.id == imported.id).unwrap();
        assert!(trashed.trashed.is_some());
        restore(&root, &[imported.id.clone()]).unwrap();
        let catalog = crate::catalog::load(&root, None).unwrap();
        let restored = catalog.tiles.iter().find(|tile| tile.id == imported.id).unwrap().clone();
        assert!(restored.trashed.is_none());

        delete_forever(&root, &[&restored]).unwrap();
        let catalog = crate::catalog::load(&root, None).unwrap();
        assert!(catalog.tiles.iter().all(|tile| tile.id != imported.id));
        assert!(!root.join("files").join(&imported.id).exists());
        assert!(!imported.thumb.unwrap().exists());

        let child = create_folder(&root, "Child", Some(&folder.id)).unwrap();
        assert_eq!(child.parent.as_deref(), Some(folder.id.as_str()));
        set_folder_color(&root, &child.id, Some("#ff6b6b")).unwrap();
        assert!(set_folder_color(&root, &child.id, Some("red; drop table")).is_err());
        assert!(set_folder_parent(&root, &folder.id, Some(&child.id)).is_err());
        set_folder_parent(&root, &child.id, None).unwrap();
        let listed = list_folders(&root).unwrap();
        let listed = listed.iter().find(|have| have.id == child.id).unwrap();
        assert_eq!(listed.color.as_deref(), Some("#ff6b6b"));
        assert_eq!(listed.parent, None);
        delete_folders(&root, &[folder.id.clone(), child.id.clone()]).unwrap();
        assert!(list_folders(&root).unwrap().is_empty());
        let catalog = crate::catalog::load(&root, None).unwrap();
        assert!(catalog.tiles.iter().all(|tile| tile.folders.is_empty()));
    }

    #[test]
    fn a_bad_id_deletes_nothing() {
        let root = std::env::temp_dir().join(format!("abacus-edit-bad-{}", std::process::id()));
        std::fs::create_dir_all(root.join("files")).unwrap();
        let bad = Tile {
            id: String::new(),
            name: String::new(),
            kind: "image".into(),
            ext: String::new(),
            source: String::new(),
            width: None,
            height: None,
            size: 0,
            thumb: None,
            file: None,
            rating: 0,
            tags: Vec::new(),
            notes: String::new(),
            about: String::new(),
            url: None,
            folders: Vec::new(),
            created: 0,
            trashed: None,
        };
        assert!(delete_forever(&root, &[&bad]).is_err());
        assert!(root.join("files").is_dir());
    }
}
