use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, bail};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags};
use second_media_brain_core::{Item, Library};

/// One item of the library. `thumb` is a thumbnail a server made, which this device may or may not have.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub ext: String,
    pub source: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration: Option<f64>,
    pub size: u64,
    pub thumb: Option<PathBuf>,
    pub file: Option<PathBuf>,
    pub rating: u8,
    pub tags: Vec<String>,
    pub notes: String,
    pub author: String,
    /// A post's text or a page's description.
    pub text: String,
    /// Lowercased text, author and address: what search reads besides name, notes and tags.
    pub about: String,
    pub url: Option<String>,
    /// Where the media was downloaded from: importing the same address again skips it.
    pub media_url: Option<String>,
    pub folders: Vec<String>,
    pub posted: Option<i64>,
    pub created: i64,
    pub trashed: Option<i64>,
}

impl Tile {
    pub fn from_item(id: String, item: Item, file: Option<PathBuf>, thumb: Option<PathBuf>) -> Tile {
        let about = about(&[
            item.text.as_deref(),
            item.description.as_deref(),
            item.author.as_deref(),
            item.author_handle.as_deref(),
            item.url.as_deref(),
        ]);
        Tile {
            ext: item.ext().unwrap_or_default(),
            id,
            name: item.name,
            kind: item.kind,
            source: item.source,
            width: item.width,
            height: item.height,
            duration: item.duration,
            size: item.size,
            thumb,
            file,
            rating: item.rating,
            tags: item.tags,
            notes: item.notes.unwrap_or_default(),
            author: item.author.or(item.author_handle).unwrap_or_default(),
            text: item.text.or(item.description).unwrap_or_default(),
            about,
            url: item.url,
            media_url: item.media_url,
            folders: item.folders,
            posted: item.posted.map(|stamp| stamp.0),
            created: item.created.0,
            trashed: item.trashed.map(|stamp| stamp.0),
        }
    }

    pub fn is_visual(&self) -> bool {
        matches!(self.kind.as_str(), "image" | "gif" | "video")
    }

    /// What its thumbnail is made from: a server's thumbnail, or else the file itself.
    pub fn picture_source(&self) -> Option<&Path> {
        self.thumb.as_deref().or(self.file.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    /// `#rrggbb`
    pub color: Option<String>,
}

pub struct Catalog {
    pub library: PathBuf,
    pub source: &'static str,
    pub tiles: Vec<Tile>,
    pub folders: Vec<Folder>,
}

/// Every item, the trash included, newest first. `library` holds either `metadata/` or `library.db`. `thumbs` is
/// where this device keeps a server's thumbnails; the old layout keeps them inside the library.
///
/// Nothing here touches the media: on Windows, asking whether ten thousand files exist takes seconds. A file that
/// hasn't synced yet shows up when its thumbnail can't be made.
pub fn load(library: &Path, thumbs: Option<&Path>) -> anyhow::Result<Catalog> {
    let thumb_dir = thumbs.map(Path::to_path_buf).unwrap_or_else(|| library.join("thumbs"));
    let (source, tiles) = if library.join("metadata").is_dir() {
        ("metadata", load_metadata(library, &thumb_dir)?)
    } else if library.join("library.db").is_file() {
        ("library.db", load_legacy(library, &thumb_dir, None)?)
    } else if !library.is_dir() {
        bail!("{} isn't there: a drive or a share may be missing", library.display());
    } else {
        bail!("{} is not a Second Media Brain library: it has neither metadata/ nor library.db", library.display());
    };
    let folders = load_folders(library)?;
    Ok(Catalog { library: library.to_path_buf(), source, tiles, folders })
}

/// Whether `dir` holds a library, in either format.
pub fn is_library(dir: &Path) -> bool {
    dir.join("metadata").is_dir() || dir.join("library.db").is_file()
}

/// Folders sorted by their order, then by name.
pub fn load_folders(library: &Path) -> anyhow::Result<Vec<Folder>> {
    if library.join("metadata").is_dir() {
        let store = Library::open(library);
        let mut folders = store
            .folders()?
            .into_iter()
            .map(|entry| {
                let folder = store.read_folder(&entry.id)?;
                Ok((
                    folder.order,
                    Folder { id: entry.id, name: folder.name, parent: folder.parent, color: folder.color },
                ))
            })
            .collect::<Result<Vec<_>, second_media_brain_core::Error>>()?;
        folders.sort_by(|(a_order, a), (b_order, b)| {
            a_order
                .total_cmp(b_order)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then(a.id.cmp(&b.id))
        });
        return Ok(folders.into_iter().map(|(_, folder)| folder).collect());
    }
    let conn = Connection::open_with_flags(library.join("library.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut statement =
        conn.prepare("SELECT id, name, parent_id, color FROM folders ORDER BY sort, name COLLATE NOCASE")?;
    let folders = statement
        .query_map([], |row| {
            Ok(Folder { id: row.get(0)?, name: row.get(1)?, parent: row.get(2)?, color: row.get(3)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(folders)
}

fn load_metadata(library: &Path, thumb_dir: &Path) -> anyhow::Result<Vec<Tile>> {
    let store = Library::open(library);
    let thumbs = ThumbIndex::read(thumb_dir);
    let entries = store.items().context("listing metadata/items")?;
    let mut tiles = entries
        .into_par_iter()
        .map(|entry| {
            let item = store.read_item(&entry.id)?;
            let file = store.media_path(&entry.id, &item)?;
            let thumb = thumbs.find(&format!("{}.webp", entry.id));
            Ok(Tile::from_item(entry.id, item, file, thumb))
        })
        .collect::<Result<Vec<_>, second_media_brain_core::Error>>()?;
    tiles.sort_by(|a, b| b.created.cmp(&a.created).then(a.id.cmp(&b.id)));
    Ok(tiles)
}

/// Items indexed by the companion importer while a SQLite gallery is open.
pub fn telegram_items(library: &Path) -> anyhow::Result<Vec<Tile>> {
    load_legacy(library, &library.join("thumbs"), Some("telegram"))
}

fn load_legacy(library: &Path, thumb_dir: &Path, source: Option<&str>) -> anyhow::Result<Vec<Tile>> {
    let db = library.join("library.db");
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("opening {}", db.display()))?;
    conn.busy_timeout(Duration::from_millis(500))?;
    let thumbs = ThumbIndex::read(thumb_dir);
    let files = library.join("files");
    let mut statement = conn.prepare(
        "SELECT id, name, type, width, height, thumb, file, rating, notes,
                (SELECT group_concat(tag, X'1F') FROM item_tags WHERE item_id = items.id),
                (SELECT group_concat(folder_id, X'1F') FROM item_folders WHERE item_id = items.id),
                ext, source, size, created_at, deleted_at,
                text, description, author, author_handle, url, duration, posted_at, media_url
         FROM items WHERE (?1 IS NULL OR source = ?1)
         ORDER BY created_at DESC, id ASC",
    )?;
    let tiles = statement
        .query_map([source], |row| {
            let text: Option<String> = row.get(16)?;
            let description: Option<String> = row.get(17)?;
            let author: Option<String> = row.get(18)?;
            let handle: Option<String> = row.get(19)?;
            let url: Option<String> = row.get(20)?;
            let about =
                about(&[text.as_deref(), description.as_deref(), author.as_deref(), handle.as_deref(), url.as_deref()]);
            Ok(Tile {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                ext: row.get::<_, Option<String>>(11)?.unwrap_or_default().to_ascii_lowercase(),
                source: row.get::<_, Option<String>>(12)?.unwrap_or_default(),
                width: row.get(3)?,
                height: row.get(4)?,
                duration: row.get(21)?,
                size: row.get::<_, Option<i64>>(13)?.unwrap_or(0).max(0) as u64,
                thumb: row.get::<_, Option<String>>(5)?.and_then(|name| thumbs.find(&name)),
                file: row.get::<_, Option<String>>(6)?.map(|name| files.join(name)),
                rating: row.get::<_, Option<u8>>(7)?.unwrap_or(0),
                tags: split_list(row.get(9)?),
                notes: row.get::<_, Option<String>>(8)?.unwrap_or_default(),
                author: author.or(handle).unwrap_or_default(),
                text: text.or(description).unwrap_or_default(),
                about,
                url,
                media_url: row.get(23)?,
                folders: split_list(row.get(10)?),
                posted: row.get(22)?,
                created: row.get::<_, Option<i64>>(14)?.unwrap_or(0),
                trashed: row.get(15)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .context("reading items")?;
    Ok(tiles)
}

/// The names in the thumbnail folder, listed once: cheaper than asking about each thumbnail.
struct ThumbIndex {
    dir: PathBuf,
    names: HashSet<OsString>,
}

impl ThumbIndex {
    fn read(dir: &Path) -> Self {
        let names = std::fs::read_dir(dir)
            .map(|listing| listing.filter_map(Result::ok).map(|entry| entry.file_name()).collect())
            .unwrap_or_default();
        ThumbIndex { dir: dir.to_path_buf(), names }
    }

    fn find(&self, name: &str) -> Option<PathBuf> {
        self.names.contains(std::ffi::OsStr::new(name)).then(|| self.dir.join(name))
    }
}

fn about(parts: &[Option<&str>]) -> String {
    parts.iter().flatten().map(|part| part.to_lowercase()).collect::<Vec<_>>().join("\n")
}

fn split_list(value: Option<String>) -> Vec<String> {
    value.unwrap_or_default().split('\u{1f}').filter(|part| !part.is_empty()).map(str::to_string).collect()
}

/// The library to open when none is named, for a build that runs from its checkout, as `cargo run` does: the one the
/// sibling abacus checkout points to, or its data folder. An installed copy has no checkout beside it, and a folder
/// of the build machine that happens to exist on another must not be opened.
pub fn default_library() -> Option<PathBuf> {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"));
    if !runs_from(&checkout.join("target")) {
        return None;
    }
    let root = checkout.join("../abacus/data");
    if let Some(dir) = pointer_dir(&root.join("data-location.json")) {
        return Some(dir);
    }
    is_library(&root).then_some(root)
}

/// Whether this executable is inside `dir`. Windows paths ignore case.
fn runs_from(dir: &Path) -> bool {
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    std::env::current_exe().is_ok_and(|exe| lower(&exe).starts_with(&lower(dir)))
}

fn pointer_dir(path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("dataDir").and_then(|dir| dir.as_str()).map(PathBuf::from)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use second_media_brain_core::Millis;

    pub fn item(name: &str, created: i64) -> Item {
        Item {
            name: name.into(),
            kind: "image".into(),
            file: None,
            mime: None,
            width: None,
            height: None,
            duration: None,
            size: 0,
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
            folders: Vec::new(),
            posted: None,
            created: Millis(created),
            updated: Millis(created),
            trashed: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn metadata_keeps_the_trash_marked_and_sorts_newest_first() {
        let root = tempfile::tempdir().unwrap();
        let store = Library::open(root.path());
        store.write_item("older", &item("older", 1)).unwrap();
        store.write_item("newer", &item("newer", 2)).unwrap();
        store.write_item("gone", &Item { trashed: Some(Millis(4)), ..item("gone", 3) }).unwrap();
        std::fs::create_dir_all(root.path().join("thumbs")).unwrap();
        std::fs::write(root.path().join("thumbs/newer.webp"), b"x").unwrap();

        let catalog = load(root.path(), None).unwrap();
        assert_eq!(catalog.source, "metadata");
        let ids: Vec<_> = catalog.tiles.iter().map(|tile| tile.id.as_str()).collect();
        assert_eq!(ids, ["gone", "newer", "older"]);
        assert_eq!(catalog.tiles[0].trashed, Some(4));
        assert!(catalog.tiles[1].thumb.is_some());
        assert!(catalog.tiles[2].thumb.is_none());
    }

    #[test]
    fn legacy_database_is_read_without_being_written() {
        let root = tempfile::tempdir().unwrap();
        let conn = Connection::open(root.path().join("library.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE items (
                id TEXT PRIMARY KEY, name TEXT, type TEXT, width INTEGER, height INTEGER,
                thumb TEXT, file TEXT, rating INTEGER, notes TEXT, created_at INTEGER, deleted_at INTEGER,
                ext TEXT, source TEXT, size INTEGER, text TEXT, description TEXT, author TEXT,
                author_handle TEXT, url TEXT, duration REAL, posted_at INTEGER, media_url TEXT
            );
            CREATE TABLE item_tags (item_id TEXT, tag TEXT);
            CREATE TABLE item_folders (item_id TEXT, folder_id TEXT);
            CREATE TABLE folders (id TEXT PRIMARY KEY, name TEXT, parent_id TEXT, color TEXT, sort REAL);
            INSERT INTO folders VALUES ('f', 'Ideas', NULL, '#ff6b6b', 1);
            INSERT INTO items VALUES ('a', 'Alpha', 'image', 10, 20, 'a.webp', 'a/a.jpg', 3, 'hello', 1, NULL,
                'JPG', 'upload', 5, 'A Post', NULL, NULL, '@who', NULL, NULL, NULL, NULL);
            INSERT INTO items VALUES ('b', 'Beta', 'video', 10, 20, NULL, NULL, 0, NULL, 2, 9,
                NULL, 'web', 0, NULL, NULL, NULL, NULL, NULL, 12.5, NULL, 'https://example.com/b.mp4');
            INSERT INTO item_tags VALUES ('a', 'red');",
        )
        .unwrap();
        drop(conn);
        std::fs::create_dir_all(root.path().join("thumbs")).unwrap();
        std::fs::write(root.path().join("thumbs/a.webp"), b"not an image").unwrap();

        let catalog = load(root.path(), None).unwrap();
        let ids: Vec<_> = catalog.tiles.iter().map(|tile| tile.id.as_str()).collect();
        assert_eq!(ids, ["b", "a"]);
        assert_eq!(catalog.tiles[0].trashed, Some(9));
        assert_eq!(catalog.tiles[0].duration, Some(12.5));
        assert_eq!(catalog.tiles[0].media_url.as_deref(), Some("https://example.com/b.mp4"));
        let alpha = &catalog.tiles[1];
        assert!(alpha.thumb.is_some());
        assert_eq!(alpha.tags, ["red"]);
        assert_eq!(alpha.ext, "jpg");
        assert_eq!(alpha.about, "a post\n@who");
        assert_eq!(alpha.text, "A Post");
        assert_eq!(alpha.author, "@who");
        assert_eq!(catalog.folders[0].name, "Ideas");
    }
}
