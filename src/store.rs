mod names;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use rayon::prelude::*;
use second_media_brain_core::{Board, Folder as FolderRecord, Item, Library, Millis};
use serde_json::{Map, Value};

use crate::{
    appearance::{self, Change},
    catalog::{Folder, Tile, is_library, load_folders},
    thumbs::Cache,
};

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
    pub original_stem: Option<String>,
    pub tags: Vec<String>,
    pub notes: Option<String>,
}

#[derive(Debug)]
pub enum Media {
    /// Downloaded into memory: pictures.
    Bytes(Vec<u8>),
    /// A file of someone's, copied in and left where it is.
    Copy(PathBuf),
    Download(tempfile::NamedTempFile),
}

pub struct Store {
    root: PathBuf,
    library: Library,
}

impl Store {
    pub fn open(root: &Path) -> Store {
        Store { root: root.to_path_buf(), library: Library::open(root) }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn record(&self, tile: &Tile) -> anyhow::Result<Item> {
        let path = tile.file.as_deref().context("missing media path")?;
        let file = path.file_name().and_then(|n| n.to_str()).context("invalid media filename")?;
        let item = self.library.read_item(file)?;
        if item.id != tile.id || path != self.library.media_path(file)? {
            bail!("record changed for {file}; reopen the library");
        }
        Ok(item)
    }

    pub fn save(&self, tiles: &[&Tile], field: Field) -> anyhow::Result<()> {
        tiles.par_iter().try_for_each(|tile| {
            let mut item = self.record(tile)?;
            match field {
                Field::Name => item.name = tile.name.clone(),
                Field::Notes => item.notes = (!tile.notes.is_empty()).then(|| tile.notes.clone()),
                Field::Rating => item.rating = tile.rating.min(5),
                Field::Tags => item.tags = tile.tags.clone(),
                Field::Folders => {
                    item.folders = tile.folders.clone();
                    if let Some(Value::Object(dates)) = item.extra.get_mut("folderAdded") {
                        dates.retain(|id, _| item.folders.contains(id));
                    }
                }
                Field::Trashed => item.trashed = tile.trashed.map(Millis),
            }
            item.updated = Millis::now();
            Ok(self.library.update_item(&item)?)
        })
    }

    pub fn delete_forever(&self, tiles: &[&Tile], cache: &Cache) -> anyhow::Result<()> {
        let items = tiles.iter().map(|tile| self.record(tile)).collect::<anyhow::Result<Vec<_>>>()?;
        for item in items {
            let path = self.library.media_path(&item.file)?;
            self.library.remove_item(&item.file)?;
            if let Err(err) = fs::remove_file(&path)
                && err.kind() != io::ErrorKind::NotFound
            {
                self.library.create_item(&item)?;
                return Err(err).with_context(|| format!("removing {}", path.display()));
            }
            cache.remove(&item.id)?;
        }
        Ok(())
    }

    fn folder(&self, id: &str) -> anyhow::Result<(String, FolderRecord)> {
        for stem in self.library.folders()? {
            let folder = self.library.read_folder(&stem)?;
            if folder.id == id {
                return Ok((stem, folder));
            }
        }
        bail!("folder {id} not found")
    }

    pub fn create_folder(&self, name: &str, parent: Option<&str>) -> anyhow::Result<Folder> {
        let folder = FolderRecord {
            id: new_id(),
            name: clean_name(name, 80),
            parent: parent.map(str::to_string),
            color: None,
            order: self.library.folders()?.len() as f64 + 1.,
            created: Millis::now(),
            extra: Default::default(),
        };
        let stem = names::folder_stem(&self.library, &folder.name, None)?;
        self.library.create_folder(&stem, &folder)?;
        Ok(Folder { id: folder.id, name: folder.name, parent: folder.parent, color: None })
    }

    pub fn resolve_folder(&self, path: &str, folders: &mut Vec<Folder>) -> anyhow::Result<Option<String>> {
        let mut parent = None;
        for segment in path.split('/').map(str::trim).filter(|s| !s.is_empty()) {
            let name = clean_name(segment, 80);
            let key = name.to_lowercase();
            let found = folders.iter().find(|f| f.parent == parent && f.name.to_lowercase() == key);
            let folder = match found {
                Some(folder) => folder,
                None => folders.push_mut(self.create_folder(&name, parent.as_deref())?),
            };
            parent = Some(folder.id.clone());
        }
        Ok(parent)
    }

    pub fn rename_folder(&self, id: &str, name: &str) -> anyhow::Result<String> {
        let (old, mut folder) = self.folder(id)?;
        folder.name = clean_name(name, 80);
        let new = names::folder_stem(&self.library, &folder.name, Some(&old))?;
        if old == new {
            self.library.update_folder(&old, &folder)?;
        } else {
            let board = self.board_at(&old)?;
            self.library.create_folder(&new, &folder)?;
            if let Some(board) = board
                && let Err(err) = self.library.create_board(&new, &board)
            {
                self.library.remove_folder(&new)?;
                return Err(err.into());
            }
            self.library.remove_folder(&old)?;
            self.library.remove_board(&old)?;
        }
        Ok(folder.name)
    }

    pub fn set_folder_color(&self, id: &str, color: Option<&str>) -> anyhow::Result<()> {
        if let Some(color) = color
            && !FOLDER_COLORS.contains(&color)
        {
            bail!("{color} is not a folder colour");
        }
        let (stem, mut folder) = self.folder(id)?;
        folder.color = color.map(str::to_string);
        Ok(self.library.update_folder(&stem, &folder)?)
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
        let (stem, mut folder) = self.folder(id)?;
        folder.parent = parent.map(str::to_string);
        Ok(self.library.update_folder(&stem, &folder)?)
    }

    pub fn delete_folders(&self, ids: &[String]) -> anyhow::Result<()> {
        for id in ids {
            let (stem, _) = self.folder(id)?;
            self.library.remove_board(&stem)?;
            self.library.remove_folder(&stem)?;
        }
        Ok(())
    }

    pub fn read_appearance(&self) -> anyhow::Result<Option<Value>> {
        Ok(self.library.read_settings()?.remove(appearance::KEY))
    }

    pub fn change_appearance(&self, change: Change) -> anyhow::Result<()> {
        let mut settings = self.library.read_settings()?;
        let mut stored: Map<String, Value> =
            settings.remove(appearance::KEY).and_then(|value| value.as_object().cloned()).unwrap_or_default();
        change.apply_to(&mut stored);
        settings.insert(appearance::KEY.to_string(), Value::Object(stored));
        Ok(self.library.write_settings(&settings)?)
    }

    fn board_at(&self, stem: &str) -> anyhow::Result<Option<Board>> {
        match self.library.read_board(stem) {
            Ok(board) => Ok(Some(board)),
            Err(second_media_brain_core::Error::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                Ok(None)
            }
            Err(err) => Err(err.into()),
        }
    }

    pub fn read_board(&self, id: &str) -> anyhow::Result<Option<Board>> {
        self.board_at(&self.folder(id)?.0)
    }

    pub fn write_board(&self, id: &str, board: &Board) -> anyhow::Result<()> {
        Ok(self.library.write_board(&self.folder(id)?.0, board)?)
    }

    pub fn import(&self, source: &Path, folder: Option<&str>) -> anyhow::Result<Option<Tile>> {
        if !source.is_file() {
            bail!("{} is not a file", source.display());
        }
        let name = source.file_stem().and_then(|name| name.to_str()).unwrap_or("file").to_string();
        let ext = source.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_string();
        let media = Some(Media::Copy(source.to_path_buf()));
        self.add(NewItem { name, ext, source: "upload", media, ..NewItem::default() }, folder)
    }

    /// None means the same media is already filed under this name.
    pub fn add(&self, new: NewItem, folder: Option<&str>) -> anyhow::Result<Option<Tile>> {
        let ext = new.ext.trim_start_matches('.').to_ascii_lowercase();
        let video = new.mime.as_deref().is_some_and(|mime| mime.starts_with("video/"));
        let kind = match (new.kind, kind_of(&ext)) {
            (Some(kind), _) => kind,
            (None, _) if video => "video",
            (None, "file") => bail!("only pictures, GIFs and videos can be added (not .{ext})"),
            (None, kind) => kind,
        };
        let media = new.media.context("nothing to add: no picture or video")?;
        let stem = new.original_stem.as_deref().unwrap_or(&new.name);
        let extension = new.ext.trim_start_matches('.');
        let staged = names::stage(self.library.files_dir(), media)?;
        let size = staged.as_file().metadata()?.len();
        let measured = image::ImageReader::open(staged.path())
            .and_then(|reader| reader.with_guessed_format())
            .ok()
            .and_then(|reader| reader.into_dimensions().ok());
        // Browser, clipboard and link imports may finish simultaneously, even with different casing.
        static PUBLISH: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PUBLISH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(file) = names::place(&self.library, staged, stem, extension)? else {
            return Ok(None);
        };
        let dest = self.library.media_path(&file)?;
        let original = if extension.is_empty() { stem.to_string() } else { format!("{stem}.{extension}") };
        let mut extra = Map::new();
        if file != original {
            extra.insert("originalFile".into(), Value::String(original));
        }
        let now = Millis::now();
        let item = Item {
            id: new_id(),
            name: clean_name(&new.name, 120),
            kind: kind.to_string(),
            file,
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
            extra,
        };
        if let Err(err) = self.library.create_item(&item) {
            fs::remove_file(&dest)?;
            return Err(err.into());
        }
        Ok(Some(Tile::from_item(item, Some(dest), None)))
    }
}

/// Use an empty folder or existing library directly, or a dedicated subfolder beside other files.
pub fn create_library(dir: &Path) -> anyhow::Result<PathBuf> {
    let root = if is_library(dir) || is_empty(dir)? { dir.to_path_buf() } else { dir.join(crate::APP_NAME) };
    if is_library(&root) {
        return Ok(root);
    }
    if !is_empty(&root)? {
        bail!("{} already holds other files: choose an empty folder", root.display());
    }
    let library = Library::open(&root);
    let metadata = library.metadata_dir();
    for dir in
        [metadata.join("items"), metadata.join("folders"), metadata.join("boards"), library.files_dir().to_path_buf()]
    {
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    fs::write(root.join("FORMAT.md"), include_str!("../docs/FORMAT.md"))?;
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

/// Millisecond timestamp in base 36 followed by 12 random hex digits.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn metadata_library() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(root.path());
        library.create_item(&catalog::tests::item("Alpha", 1)).unwrap();
        library.create_item(&catalog::tests::item("Beta", 2)).unwrap();
        root
    }

    fn png(dir: &Path) -> PathBuf {
        let path = dir.join("drop.png");
        image::RgbaImage::from_pixel(4, 2, image::Rgba([1, 2, 3, 255])).save(&path).unwrap();
        path
    }

    #[test]
    fn edits_round_trip() {
        let dir = metadata_library();
        let root = dir.path();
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
        let tagged = store.add(tagged, None).unwrap().unwrap();
        let reloaded = catalog::load(root, None).unwrap();
        let tagged = reloaded.tiles.iter().find(|tile| tile.id == tagged.id).unwrap();
        assert_eq!((tagged.kind.as_str(), tagged.notes.as_str()), ("image", "for later"));
        assert_eq!(tagged.tags, ["web"]);
        let note = NewItem { name: "A note".into(), ..NewItem::default() };
        assert!(store.add(note, None).is_err(), "only pictures, GIFs and videos get in");
        let document = NewItem { ext: "pdf".into(), media: Some(Media::Bytes(b"%PDF".to_vec())), ..NewItem::default() };
        assert!(store.add(document, None).is_err());

        let imported = store.import(&png(root), Some(&folder.id)).unwrap().unwrap();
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
        assert!(!root.join("files/drop.png").exists());
        assert!(!root.join("metadata/items/drop.png.json").exists());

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
        let other = store.create_folder("Cinema", None).unwrap();
        store.rename_folder(&folder.id, "Cinema").unwrap();
        assert_eq!(store.read_board(&folder.id).unwrap(), Some(board));
        assert_eq!(store.read_board(&other.id).unwrap(), None);
        for kind in ["boards", "folders"] {
            let dir = root.join("metadata").join(kind);
            assert!(dir.join("Cinema (2).json").is_file());
            assert!(!dir.join("Ideas.json").exists());
        }
        store.delete_folders(&[folder.id.clone(), child.id.clone(), other.id]).unwrap();
        assert!(!root.join("metadata/boards/Cinema (2).json").exists());
        assert!(load_folders(root).unwrap().is_empty());

        assert_eq!(store.read_appearance().unwrap(), None);
        store.change_appearance(Change::Scheme(appearance::Scheme::Light)).unwrap();
        store.change_appearance(Change::Accent([1, 2, 3])).unwrap();
        let stored = store.read_appearance().unwrap().unwrap();
        assert_eq!(appearance::Appearance::from_stored(Some(&stored)).scheme, appearance::Scheme::Light);
        assert_eq!((stored["scheme"].as_str(), stored["accent"].as_str()), (Some("light"), Some("#010203")));
    }

    #[test]
    fn flat_files_keep_names_and_never_overwrite_an_original() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let path = root.path().join("Città  100%.PNG");
        fs::write(&path, b"one").unwrap();
        let mut first = store.import(&path, None).unwrap().unwrap();
        let original = root.path().join("files/Città  100%.PNG");
        assert_eq!(first.file.as_ref(), Some(&original));
        first.name = "Edited title".into();
        store.save(&[&first], Field::Name).unwrap();
        assert!(store.import(&path, None).unwrap().is_none());
        fs::write(&path, b"two").unwrap();
        let second = store.import(&path, None).unwrap().unwrap();
        assert_ne!(first.id, second.id);
        assert!(store.import(&path, None).unwrap().is_none());
        assert_eq!(fs::read(&original).unwrap(), b"one");
        assert_eq!(fs::read(root.path().join("files/Città  100% (2).PNG")).unwrap(), b"two");
        assert_eq!(store.library.read_item("Città  100%.PNG").unwrap().name, "Edited title");
        assert_eq!(store.library.read_item("Città  100% (2).PNG").unwrap().id, second.id);
        assert_eq!(catalog::load(root.path(), None).unwrap().tiles.len(), 2);
    }

    #[test]
    fn portable_names_avoid_reserved_devices_and_collisions_with_unsynced_records() {
        let dir = metadata_library();
        let store = Store::open(dir.path());
        let add = |name: &str, data: u8| {
            let new = NewItem {
                name: name.into(),
                ext: "jpg".into(),
                media: Some(Media::Bytes(vec![data])),
                ..Default::default()
            };
            let tile = store.add(new, None).unwrap().unwrap();
            tile.file.unwrap().file_name().unwrap().to_str().unwrap().to_string()
        };
        assert_eq!(add("alpha", 1), "alpha (2).jpg");
        assert_eq!(add("CoN", 1), "_CoN.jpg");
        assert_eq!(add("Café", 1), "Café.jpg");
        assert_eq!(add("CAFE\u{301}", 2), "CAFE\u{301} (2).jpg");
        assert!(add(&"海".repeat(140), 1).len() <= 250);
        assert!(add(&"海".repeat(140), 2).ends_with(" (2).jpg"));
        let name = add("../one:two", 3);
        assert!(!name.contains('/'));
        assert!(!name.contains(':'));
        assert!(dir.path().join("files").join(name).is_file());
    }

    #[test]
    fn concurrent_pastes_skip_identical_media_without_losing_distinct_items() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let count = (0..12u8)
            .into_par_iter()
            .map(|n| {
                let item = NewItem {
                    name: if n % 2 == 0 { "Image" } else { "image" }.into(),
                    ext: "png".into(),
                    media: Some(Media::Bytes(vec![n % 3])),
                    ..Default::default()
                };
                store.add(item, None).unwrap()
            })
            .flatten()
            .count();
        assert_eq!(count, 3);
        assert_eq!(catalog::load(root.path(), None).unwrap().tiles.len(), 3);
        assert_eq!(fs::read_dir(root.path().join("files")).unwrap().count(), 3);
    }

    #[test]
    fn a_stale_tile_cannot_edit_or_delete_a_reused_filename() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let cache = Cache::new(root.path().join("cache"));
        let path = png(root.path());
        let first = store.import(&path, None).unwrap().unwrap();
        store.delete_forever(&[&first], &cache).unwrap();
        let second = store.import(&path, None).unwrap().unwrap();
        assert!(store.save(&[&first], Field::Rating).is_err());
        assert!(store.delete_forever(&[&first], &cache).is_err());
        assert!(second.file.unwrap().is_file());
        assert_eq!(store.library.read_item("drop.png").unwrap().id, second.id);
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
        assert_eq!(fs::read_to_string(empty.join("FORMAT.md")).unwrap(), include_str!("../docs/FORMAT.md"));
        assert_eq!(catalog::load(&empty, None).unwrap().tiles.len(), 0);
        assert_eq!(create_library(&empty).unwrap(), empty, "a library is opened as it is");

        let busy = dir.path().join("busy");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("notes.txt"), b"mine").unwrap();
        assert_eq!(create_library(&busy).unwrap(), busy.join("Second Media Brain"));
        assert!(catalog::is_library(&busy.join("Second Media Brain")));
        assert_eq!(create_library(&busy).unwrap(), busy.join("Second Media Brain"));

        std::fs::write(busy.join("Second Media Brain/stray.txt"), b"x").unwrap();
        std::fs::remove_dir_all(busy.join("Second Media Brain/metadata")).unwrap();
        assert!(create_library(&busy).is_err());
    }

    #[test]
    fn folder_paths_reuse_matching_children_and_create_only_missing_segments() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        let mut folders = Vec::new();
        assert_eq!(store.resolve_folder(" / ", &mut folders).unwrap(), None);
        let root = store.resolve_folder("Logos", &mut folders).unwrap();
        let nested = store.resolve_folder("Design / Logos", &mut folders).unwrap();
        assert_ne!(root, nested);
        assert_eq!(store.resolve_folder(" design /LOGOS ", &mut folders).unwrap(), nested);
        let leaf = store.resolve_folder("Design / Logos / Old / Gone?", &mut folders).unwrap();
        assert_eq!(folders.len(), 5);
        assert_eq!(folders[3].parent, nested);
        assert_eq!(folders[4].parent.as_ref(), Some(&folders[3].id));
        assert_eq!(folders[4].name, "Gone");
        assert_eq!(Some(&folders[4].id), leaf.as_ref());
        assert_eq!(load_folders(dir.path()).unwrap(), folders);
    }

    #[test]
    fn normalizes_names_and_deduplicates_tags() {
        assert_eq!(clean_name("  a/b:c  ", 120), "a b c");
        assert_eq!(clean_name("???", 120), "untitled");
        assert_eq!(normalize_tags(&["  x  y ".into(), "X Y".into(), "".into()]), ["x y"]);
        assert_eq!(kind_of("gif"), "gif");
    }
}
