use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use abacus_core::Library;
use anyhow::{Context, bail};
use rusqlite::{Connection, OpenFlags};

/// One item of the library. `thumb` is this device's cached thumbnail, not part of the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub ext: String,
    pub source: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size: u64,
    pub thumb: Option<PathBuf>,
    pub file: Option<PathBuf>,
    pub rating: u8,
    pub tags: Vec<String>,
    pub notes: String,
    /// Post text, page description, author and address, lowercased: what search reads besides name, notes and tags.
    pub about: String,
    /// The page it came from.
    pub url: Option<String>,
    pub folders: Vec<String>,
    pub created: i64,
    pub trashed: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub library: PathBuf,
    pub source: &'static str,
    pub tiles: Vec<Tile>,
}

/// Every item, the trash included, newest first.
/// `library` is the folder that holds either `metadata/` or `library.db`.
/// `thumbs` is where this device keeps thumbnails. The old layout keeps them inside the library.
pub fn load(library: &Path, thumbs: Option<&Path>) -> anyhow::Result<Catalog> {
    if library.join("metadata").is_dir() {
        return load_metadata(library, thumbs);
    }
    if library.join("library.db").is_file() {
        return load_legacy(library, thumbs);
    }
    bail!("{} has neither metadata/ nor library.db", library.display());
}

fn load_metadata(library: &Path, thumbs: Option<&Path>) -> anyhow::Result<Catalog> {
    let store = Library::open(library);
    let thumb_dir = thumbs
        .map(Path::to_path_buf)
        .unwrap_or_else(|| library.join("thumbs"));
    let mut tiles = Vec::new();
    for entry in store.items().context("reading metadata/items")? {
        let item = store.read_item(&entry.id)?;
        let thumb = existing_thumb(&thumb_dir, &format!("{}.webp", entry.id));
        let file = store
            .media_path(&entry.id, &item)
            .ok()
            .flatten()
            .filter(|path| path.is_file());
        let about = about(&[
            item.text.as_deref(),
            item.description.as_deref(),
            item.author.as_deref(),
            item.author_handle.as_deref(),
            item.url.as_deref(),
        ]);
        tiles.push(Tile {
            ext: item.ext().unwrap_or_default(),
            id: entry.id,
            name: item.name,
            kind: item.kind,
            source: item.source,
            width: item.width,
            height: item.height,
            size: item.size,
            thumb,
            file,
            rating: item.rating,
            tags: item.tags,
            notes: item.notes.unwrap_or_default(),
            about,
            url: item.url,
            folders: item.folders,
            created: item.created.0,
            trashed: item.trashed.map(|stamp| stamp.0),
        });
    }
    tiles.sort_by(|a, b| b.created.cmp(&a.created).then(a.id.cmp(&b.id)));
    Ok(Catalog {
        library: library.to_path_buf(),
        source: "metadata",
        tiles,
    })
}

fn load_legacy(library: &Path, thumbs: Option<&Path>) -> anyhow::Result<Catalog> {
    let db = library.join("library.db");
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("opening {}", db.display()))?;
    conn.busy_timeout(Duration::from_millis(500))?;
    let thumb_dir = thumbs
        .map(Path::to_path_buf)
        .unwrap_or_else(|| library.join("thumbs"));
    let mut statement = conn.prepare(
        "SELECT id, name, type, width, height, thumb, file, rating, notes,
                (SELECT group_concat(tag, X'1F') FROM item_tags WHERE item_id = items.id),
                (SELECT group_concat(folder_id, X'1F') FROM item_folders WHERE item_id = items.id),
                ext, source, size, created_at, deleted_at,
                text, description, author, author_handle, url
         FROM items
         ORDER BY created_at DESC, id ASC",
    )?;
    let files = library.join("files");
    let tiles = statement
        .query_map([], |row| {
            let thumb_name: Option<String> = row.get(5)?;
            let file_name: Option<String> = row.get(6)?;
            let tags: Option<String> = row.get(9)?;
            let folders: Option<String> = row.get(10)?;
            let url: Option<String> = row.get(20)?;
            let about = about(&[
                row.get::<_, Option<String>>(16)?.as_deref(),
                row.get::<_, Option<String>>(17)?.as_deref(),
                row.get::<_, Option<String>>(18)?.as_deref(),
                row.get::<_, Option<String>>(19)?.as_deref(),
                url.as_deref(),
            ]);
            Ok(Tile {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                ext: row.get::<_, Option<String>>(11)?.unwrap_or_default().to_ascii_lowercase(),
                source: row.get::<_, Option<String>>(12)?.unwrap_or_default(),
                width: row.get(3)?,
                height: row.get(4)?,
                size: row.get::<_, Option<i64>>(13)?.unwrap_or(0).max(0) as u64,
                thumb: thumb_name.and_then(|name| existing_thumb(&thumb_dir, &name)),
                file: file_name.map(|name| files.join(name)).filter(|path| path.is_file()),
                rating: row.get::<_, Option<u8>>(7)?.unwrap_or(0),
                tags: split_list(tags),
                notes: row.get::<_, Option<String>>(8)?.unwrap_or_default(),
                about,
                url,
                folders: split_list(folders),
                created: row.get::<_, Option<i64>>(14)?.unwrap_or(0),
                trashed: row.get(15)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .context("reading items")?;
    Ok(Catalog {
        library: library.to_path_buf(),
        source: "library.db",
        tiles,
    })
}

fn about(parts: &[Option<&str>]) -> String {
    parts
        .iter()
        .flatten()
        .map(|part| part.to_lowercase())
        .collect::<Vec<_>>()
        .join("\n")
}

fn split_list(value: Option<String>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split('\u{1f}')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn existing_thumb(dir: &Path, name: &str) -> Option<PathBuf> {
    let path = dir.join(name);
    path.is_file().then_some(path)
}

/// Where to look when the user doesn't pass a path: the sibling abacus checkout's pointer, then its data folder.
pub fn default_library() -> Option<PathBuf> {
    if let Some(from_env) = std::env::var_os("ABACUS_LIBRARY") {
        return Some(PathBuf::from(from_env));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../abacus/data");
    if let Some(dir) = pointer_dir(&root.join("data-location.json")) {
        return Some(dir);
    }
    if root.join("library.db").is_file() || root.join("metadata").is_dir() {
        return Some(root);
    }
    None
}

fn pointer_dir(path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("dataDir")
        .and_then(|dir| dir.as_str())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use abacus_core::{Item, Library, Millis};

    #[test]
    fn metadata_keeps_the_trash_marked_and_sorts_newest_first() {
        let root = tempfile_dir();
        let store = Library::open(&root);
        std::fs::create_dir_all(root.join("metadata/items")).unwrap();
        write_item(&store, "older", 1, None);
        write_item(&store, "newer", 2, None);
        write_item(&store, "gone", 3, Some(4));

        let catalog = load(&root, None).unwrap();
        assert_eq!(catalog.source, "metadata");
        assert_eq!(
            catalog
                .tiles
                .iter()
                .map(|tile| tile.id.as_str())
                .collect::<Vec<_>>(),
            vec!["gone", "newer", "older"]
        );
        assert_eq!(catalog.tiles[0].trashed, Some(4));
        assert_eq!(catalog.tiles[1].trashed, None);
    }

    #[test]
    fn legacy_database_is_read_without_being_written() {
        let root = tempfile_dir();
        let db = root.join("library.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE items (
                id TEXT PRIMARY KEY, name TEXT, type TEXT, width INTEGER, height INTEGER,
                thumb TEXT, file TEXT, rating INTEGER, notes TEXT, created_at INTEGER, deleted_at INTEGER,
                ext TEXT, source TEXT, size INTEGER, text TEXT, description TEXT, author TEXT,
                author_handle TEXT, url TEXT
            );
            CREATE TABLE item_tags (item_id TEXT, tag TEXT);
            CREATE TABLE item_folders (item_id TEXT, folder_id TEXT);
            INSERT INTO items VALUES ('a', 'Alpha', 'image', 10, 20, 'a.webp', 'a/a.jpg', 3, 'hello', 1, NULL,
                'JPG', 'upload', 5, 'A Post', NULL, NULL, NULL, NULL);
            INSERT INTO items VALUES ('b', 'Beta', 'image', 10, 20, NULL, NULL, 0, NULL, 2, 9,
                NULL, 'web', 0, NULL, NULL, NULL, NULL, NULL);
            INSERT INTO item_tags VALUES ('a', 'red');",
        )
        .unwrap();
        drop(conn);
        std::fs::write(root.join("thumbs/a.webp"), b"not an image").ok();
        std::fs::create_dir_all(root.join("thumbs")).unwrap();
        std::fs::write(root.join("thumbs/a.webp"), b"not an image").unwrap();

        let catalog = load(&root, None).unwrap();
        let ids: Vec<_> = catalog.tiles.iter().map(|tile| tile.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "a"]);
        assert_eq!(catalog.tiles[0].trashed, Some(9));
        let alpha = &catalog.tiles[1];
        assert!(alpha.thumb.is_some());
        assert_eq!(alpha.tags, vec!["red".to_string()]);
        assert_eq!(alpha.ext, "jpg");
        assert_eq!(alpha.about, "a post");
    }

    fn write_item(store: &Library, id: &str, created: i64, trashed: Option<i64>) {
        store
            .write_item(
                id,
                &Item {
                    name: id.into(),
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
                    trashed: trashed.map(Millis),
                    extra: Default::default(),
                },
            )
            .unwrap();
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("abacus-desktop-{}", std::process::id()));
        let dir = dir.join(format!("{}", rand_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn rand_suffix() -> u32 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    }
}
