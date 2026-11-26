use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use abacus_core::Library;
use anyhow::{Context, bail};
use rusqlite::{Connection, OpenFlags};

/// One item the grid can show. `thumb` is this device's cached thumbnail, not part of the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub thumb: Option<PathBuf>,
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub library: PathBuf,
    pub source: &'static str,
    pub tiles: Vec<Tile>,
}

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
    let mut rows = Vec::new();
    for entry in store.items().context("reading metadata/items")? {
        let item = store.read_item(&entry.id)?;
        if item.trashed.is_some() {
            continue;
        }
        let thumb = existing_thumb(&thumb_dir, &format!("{}.webp", entry.id));
        let file = store
            .media_path(&entry.id, &item)
            .ok()
            .flatten()
            .filter(|path| path.is_file());
        rows.push((
            item.created.0,
            Tile {
                id: entry.id,
                name: item.name,
                kind: item.kind,
                width: item.width,
                height: item.height,
                thumb,
                file,
            },
        ));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    Ok(Catalog {
        library: library.to_path_buf(),
        source: "metadata",
        tiles: rows.into_iter().map(|(_, tile)| tile).collect(),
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
        "SELECT id, name, type, width, height, thumb, file
         FROM items
         WHERE deleted_at IS NULL
         ORDER BY created_at DESC, id ASC",
    )?;
    let files = library.join("files");
    let tiles = statement
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let thumb_name: Option<String> = row.get(5)?;
            let file_name: Option<String> = row.get(6)?;
            Ok(Tile {
                id,
                name: row.get(1)?,
                kind: row.get(2)?,
                width: row.get(3)?,
                height: row.get(4)?,
                thumb: thumb_name.and_then(|name| existing_thumb(&thumb_dir, &name)),
                file: file_name
                    .map(|name| files.join(name))
                    .filter(|path| path.is_file()),
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .context("reading library.db")?;
    Ok(Catalog {
        library: library.to_path_buf(),
        source: "library.db",
        tiles,
    })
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
    fn metadata_skips_the_trash_and_sorts_newest_first() {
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
            vec!["newer", "older"]
        );
    }

    #[test]
    fn legacy_database_is_read_without_being_written() {
        let root = tempfile_dir();
        let db = root.join("library.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE items (
                id TEXT PRIMARY KEY, name TEXT, type TEXT, width INTEGER, height INTEGER,
                thumb TEXT, file TEXT, created_at INTEGER, deleted_at INTEGER
            );
            INSERT INTO items VALUES ('a', 'Alpha', 'image', 10, 20, 'a.webp', 'a/a.jpg', 1, NULL);
            INSERT INTO items VALUES ('b', 'Beta', 'image', 10, 20, NULL, NULL, 2, 9);",
        )
        .unwrap();
        drop(conn);
        std::fs::write(root.join("thumbs/a.webp"), b"not an image").ok();
        std::fs::create_dir_all(root.join("thumbs")).unwrap();
        std::fs::write(root.join("thumbs/a.webp"), b"not an image").unwrap();

        let catalog = load(&root, None).unwrap();
        assert_eq!(catalog.tiles.len(), 1);
        assert_eq!(catalog.tiles[0].id, "a");
        assert!(catalog.tiles[0].thumb.is_some());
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
