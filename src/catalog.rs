use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use rayon::prelude::*;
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
    pub fn from_item(item: Item, file: Option<PathBuf>, thumb: Option<PathBuf>) -> Tile {
        let about = about(&[
            item.text.as_deref(),
            item.description.as_deref(),
            item.author.as_deref(),
            item.author_handle.as_deref(),
            item.url.as_deref(),
        ]);
        Tile {
            ext: item.ext().unwrap_or_default(),
            id: item.id,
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
    pub tiles: Vec<Tile>,
    pub folders: Vec<Folder>,
}

/// Read only metadata at startup: originals may still be syncing.
pub fn load(library: &Path, thumbs: Option<&Path>) -> anyhow::Result<Catalog> {
    if !library.is_dir() {
        bail!("{} isn't there: a drive or a share may be missing", library.display());
    }
    if !is_library(library) {
        bail!("{} is not a Second Media Brain library: missing metadata/items", library.display());
    }
    let store = Library::open(library);
    let thumbs = thumbs.map(ThumbIndex::read);
    let mut tiles = store
        .items()
        .context("listing metadata/items")?
        .into_par_iter()
        .map(|name| {
            let item = store.read_item(&name)?;
            let file = store.media_path(&name)?;
            let thumb = thumbs.as_ref().and_then(|index| index.find(&format!("{}.webp", item.id)));
            Ok(Tile::from_item(item, Some(file), thumb))
        })
        .collect::<Result<Vec<_>, second_media_brain_core::Error>>()?;
    let mut ids = HashSet::new();
    for tile in &tiles {
        if !ids.insert(&tile.id) {
            bail!("duplicate item id: {}", tile.id);
        }
    }
    tiles.sort_by(|a, b| b.created.cmp(&a.created).then(a.id.cmp(&b.id)));
    let folders = load_folders(library)?;
    Ok(Catalog { library: library.to_path_buf(), tiles, folders })
}

pub fn is_library(dir: &Path) -> bool {
    dir.join("metadata/items").is_dir()
}

pub fn load_folders(library: &Path) -> anyhow::Result<Vec<Folder>> {
    let store = Library::open(library);
    let mut folders = Vec::new();
    let mut ids = HashSet::new();
    for stem in store.folders()? {
        let f = store.read_folder(&stem)?;
        if !ids.insert(f.id.clone()) {
            bail!("duplicate folder id: {}", f.id);
        }
        folders.push((f.order, Folder { id: f.id, name: f.name, parent: f.parent, color: f.color }));
    }
    folders.sort_by(|(a_order, a), (b_order, b)| {
        a_order.total_cmp(b_order).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then(a.id.cmp(&b.id))
    });
    Ok(folders.into_iter().map(|(_, folder)| folder).collect())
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
            id: name.into(),
            name: name.into(),
            kind: "image".into(),
            file: format!("{name}.jpg"),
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
        store.create_item(&item("older", 1)).unwrap();
        store.create_item(&item("newer", 2)).unwrap();
        store.create_item(&Item { trashed: Some(Millis(4)), ..item("gone", 3) }).unwrap();
        std::fs::create_dir_all(root.path().join("thumbs")).unwrap();
        std::fs::write(root.path().join("thumbs/newer.webp"), b"x").unwrap();

        let catalog = load(root.path(), Some(&root.path().join("thumbs"))).unwrap();
        let ids: Vec<_> = catalog.tiles.iter().map(|tile| tile.id.as_str()).collect();
        assert_eq!(ids, ["gone", "newer", "older"]);
        assert_eq!(catalog.tiles[0].trashed, Some(4));
        assert!(catalog.tiles[1].thumb.is_some());
        assert!(catalog.tiles[2].thumb.is_none());
    }

    #[test]
    fn copied_record_with_duplicate_id_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let store = Library::open(root.path());
        store.create_item(&item("original", 1)).unwrap();
        store.create_item(&Item { file: "copy.jpg".into(), ..item("original", 1) }).unwrap();
        assert!(load(root.path(), None).is_err());
    }
}
