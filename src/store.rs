mod history;
mod names;

pub use history::{ItemEdit, SavedItems};

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use anyhow::{Context, bail};
use rayon::prelude::*;
pub use second_media_brain_core::kind_of;
use second_media_brain_core::{Board, Folder as FolderRecord, Item, Library, Millis};
use serde_json::{Map, Value};

use crate::{
    appearance::{self, Change},
    catalog::{Folder, Tile, is_library, load_folders},
    query,
    thumbs::Cache,
};

pub const FOLDER_COLORS: [&str; 8] =
    ["#ff6b6b", "#ff9f43", "#feca57", "#1dd1a1", "#48dbfb", "#5b8cff", "#a55eea", "#ff6bcb"];

/// Only this field may change; all other fields come from the latest disk record.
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

/// The media to add is already in the library, but trashed: adding it again would leave nothing to see.
#[derive(Debug)]
pub struct InTrash {
    pub name: String,
}

impl std::fmt::Display for InTrash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "already in the library as \"{}\", but in Trash: open Trash and choose Restore", self.name)
    }
}

impl std::error::Error for InTrash {}

/// The draft survived a conflict on disk, either in the record itself or a separate copy.
#[derive(Debug)]
pub struct SavedConflict(String);

impl std::fmt::Display for SavedConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SavedConflict {}

/// Held while an import is published and while items or folders are deleted, on any thread: an import can't land in a
/// folder being deleted, or be skipped as a copy of media being deleted.
static MEMBERSHIP: Mutex<()> = Mutex::new(());

fn lock_membership() -> MutexGuard<'static, ()> {
    MEMBERSHIP.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Store {
    root: PathBuf,
    library: Library,
}

fn merge_membership(disk: &mut Vec<String>, before: &[String], after: &[String], same: fn(&str, &str) -> bool) {
    let contains = |list: &[String], value: &str| list.iter().any(|entry| same(entry, value));
    disk.retain(|entry| !contains(before, entry) || contains(after, entry));
    for entry in after {
        if !contains(before, entry) && !contains(disk, entry) {
            disk.push(entry.clone());
        }
    }
}

/// Forget when the item was added to folders it is no longer in.
fn drop_folder_dates(item: &mut Item) {
    if let Some(Value::Object(dates)) = item.extra.get_mut("folderAdded") {
        dates.retain(|id, _| item.folders.contains(id));
    }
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

    fn keep_conflict(&self, section: &str, id: &str, draft: &impl serde::Serialize) -> anyhow::Result<PathBuf> {
        use std::io::Write;
        let dir = self.library.metadata_dir().join(section);
        fs::create_dir_all(&dir)?;
        let mut copy =
            tempfile::Builder::new().prefix(&format!("{id}.sync-conflict-")).suffix(".json").tempfile_in(dir)?;
        copy.write_all(&second_media_brain_core::to_json(draft)?)?;
        copy.as_file().sync_all()?;
        Ok(copy.keep()?.1)
    }

    pub fn save(&self, tiles: &[&Tile], field: Field, change: impl Fn(&mut Tile) + Sync) -> anyhow::Result<Vec<Tile>> {
        Ok(self.save_edit(tiles, field, change)?.tiles)
    }

    pub fn save_edit(
        &self,
        tiles: &[&Tile],
        field: Field,
        change: impl Fn(&mut Tile) + Sync,
    ) -> anyhow::Result<SavedItems> {
        // Check the whole selection before writing any file. A later I/O failure can still split a batch.
        let prepared = tiles
            .par_iter()
            .map(|&before| -> anyhow::Result<_> {
                let item = self.record(before)?;
                let conflict = item.trashed.map(|stamp| stamp.0) != before.trashed
                    || match field {
                        Field::Name => item.name != before.name,
                        Field::Notes => item.notes.as_deref().unwrap_or_default() != before.notes,
                        Field::Rating => item.rating != before.rating,
                        _ => false,
                    };
                let mut edited = before.clone();
                change(&mut edited);
                let mut next = item.clone();
                match field {
                    Field::Name => next.name = edited.name,
                    Field::Notes => next.notes = (!edited.notes.is_empty()).then_some(edited.notes),
                    Field::Rating => next.rating = edited.rating.min(5),
                    Field::Tags => merge_membership(&mut next.tags, &before.tags, &edited.tags, query::same_tag),
                    Field::Folders => {
                        merge_membership(&mut next.folders, &before.folders, &edited.folders, str::eq);
                        drop_folder_dates(&mut next);
                    }
                    Field::Trashed => next.trashed = edited.trashed.map(Millis),
                }
                if conflict {
                    if matches!(field, Field::Name | Field::Notes) {
                        if next == item {
                            bail!(SavedConflict(format!(
                                "{} changed on disk; reload metadata before editing again",
                                item.file
                            )));
                        }
                        let path = self.keep_conflict("items", &item.id, &next)?;
                        bail!(SavedConflict(format!(
                            "{} changed on disk; your draft is in {}",
                            item.file,
                            path.display()
                        )));
                    }
                    bail!("{} changed on disk; reload metadata before editing again", item.file);
                }
                Ok((item, next))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut saved = self.write_changes(prepared, field)?;
        for (tile, before) in saved.tiles.iter_mut().zip(tiles) {
            tile.thumb.clone_from(&before.thumb);
        }
        Ok(saved)
    }

    pub fn delete_forever(&self, tiles: &[&Tile], cache: &Cache) -> anyhow::Result<()> {
        let _guard = lock_membership();
        let items = tiles
            .iter()
            .map(|tile| {
                let item = self.record(tile)?;
                if item.trashed.map(|stamp| stamp.0) != tile.trashed {
                    bail!("{} changed on disk; reload before deleting", item.file);
                }
                Ok(item)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        for item in items {
            if self.library.read_item(&item.file)? != item {
                bail!("{} changed during deletion; reload metadata", item.file);
            }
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

    fn find_folder(&self, id: &str) -> anyhow::Result<Option<(String, FolderRecord)>> {
        for stem in self.library.folders()? {
            let folder = self.library.read_folder(&stem)?;
            if folder.id == id {
                return Ok(Some((stem, folder)));
            }
        }
        Ok(None)
    }

    fn folder(&self, id: &str) -> anyhow::Result<(String, FolderRecord)> {
        self.find_folder(id)?.with_context(|| format!("folder {id} not found"))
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
        let stem = names::folder_stem(&self.library, &folder.name)?;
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

    /// The record keeps its filename, which its board shares: one atomic write can't be interrupted halfway.
    pub fn rename_folder(&self, before: &Folder, name: &str) -> anyhow::Result<String> {
        let (stem, mut folder) = self.folder(&before.id)?;
        let renamed = folder.name != before.name;
        folder.name = clean_name(name, 80);
        if renamed {
            let path = self.keep_conflict("folders", &folder.id, &folder)?;
            bail!(SavedConflict(format!("Folder renamed on disk; your draft is in {}", path.display())));
        }
        self.library.update_folder(&stem, &folder)?;
        Ok(folder.name)
    }

    pub fn restore_folder(&self, expected: &Folder, restore: &Folder) -> anyhow::Result<Folder> {
        let (stem, mut current) = self.folder(&expected.id)?;
        if expected.id != restore.id
            || current.name != expected.name
            || current.parent != expected.parent
            || current.color != expected.color
        {
            bail!("Folder changed on disk; reload metadata before editing again");
        }
        if restore.parent != expected.parent {
            self.set_folder_parent(expected, restore.parent.as_deref())?;
        } else {
            current.name.clone_from(&restore.name);
            current.color.clone_from(&restore.color);
            self.library.update_folder(&stem, &current)?;
        }
        Ok(restore.clone())
    }

    pub fn set_folder_color(&self, before: &Folder, color: Option<&str>) -> anyhow::Result<()> {
        if let Some(color) = color
            && !FOLDER_COLORS.contains(&color)
        {
            bail!("{color} is not a folder colour");
        }
        let (stem, mut folder) = self.folder(&before.id)?;
        if folder.color != before.color {
            bail!("Folder colour changed on disk; reload metadata");
        }
        folder.color = color.map(str::to_string);
        Ok(self.library.update_folder(&stem, &folder)?)
    }

    /// Puts the folder inside `parent`, or at the top level. Refuses to put a folder inside itself or its subfolders.
    pub fn set_folder_parent(&self, before: &Folder, parent: Option<&str>) -> anyhow::Result<()> {
        let id = &before.id;
        if let Some(parent) = parent {
            let folders = load_folders(&self.root)?;
            let tree = crate::query::Tree::new(&folders);
            let at = tree.find(parent).context("parent folder no longer exists")?;
            if folders[at].id == *id || tree.ancestors(at).iter().any(|&i| folders[i].id == *id) {
                bail!("a folder can't go inside itself");
            }
        }
        let (stem, mut folder) = self.folder(id)?;
        if folder.parent != before.parent {
            bail!("Folder moved on disk; reload metadata");
        }
        folder.parent = parent.map(str::to_string);
        Ok(self.library.update_folder(&stem, &folder)?)
    }

    /// Also takes the folders off items the caller hasn't seen yet, such as an import that just finished. A folder that
    /// is already gone counts as deleted.
    pub fn delete_folders(&self, ids: &[String]) -> anyhow::Result<()> {
        let clear = |file: &String| -> anyhow::Result<()> {
            let mut item = self.library.read_item(file)?;
            if item.folders.iter().any(|id| ids.contains(id)) {
                item.folders.retain(|id| !ids.contains(id));
                drop_folder_dates(&mut item);
                item.updated = Millis::now();
                self.library.update_item(&item)?;
            }
            Ok(())
        };
        let listed = self.library.items()?;
        listed.par_iter().try_for_each(clear)?;
        // Only what was imported meanwhile is left to read while imports wait. Not in parallel: rayon's threads may be
        // waiting for this lock.
        let _guard = lock_membership();
        self.library.items()?.iter().filter(|file| listed.binary_search(file).is_err()).try_for_each(clear)?;
        for id in ids {
            let Some((stem, _)) = self.find_folder(id)? else { continue };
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

    pub fn write_board(&self, id: &str, before: Option<&Board>, board: &Board) -> anyhow::Result<()> {
        let (stem, _) = self.folder(id)?;
        let current = self.board_at(&stem)?;
        if current.as_ref() == Some(board) {
            return Ok(());
        }
        if current.as_ref() != before {
            let path = self.keep_conflict("boards", id, board)?;
            bail!(SavedConflict(format!("layout changed on disk; your version is in {}", path.display())));
        }
        if before.is_none() {
            self.library.create_board(&stem, board)?;
        } else {
            self.library.write_board(&stem, board)?;
        }
        Ok(())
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

    /// None means the same media is already filed under this name; if it is in the trash, that is an `InTrash` error.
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
        let measured = crate::decode::dimensions(staged.path());
        // Browser, clipboard and link imports may finish simultaneously, even with different casing.
        let _guard = lock_membership();
        // The folder was chosen before a download that can take minutes.
        if let Some(folder) = folder
            && self.find_folder(folder)?.is_none()
        {
            bail!("the folder to import into no longer exists: choose another one and import again");
        }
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
            compact: true,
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
    fs::write(root.join("AGENTS.md"), include_str!("../docs/library-agents.md"))?;
    Ok(root)
}

fn is_empty(dir: &Path) -> anyhow::Result<bool> {
    match fs::read_dir(dir) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(err) => Err(err).with_context(|| format!("reading {}", dir.display())),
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

pub const MAX_TAG_PATH_CHARS: usize = 256;

/// Apply limits only to new tags. Never shorten a path into a different branch.
pub fn new_tag(tag: &str) -> String {
    let tag = tag.trim().trim_start_matches('#');
    let parts: Vec<_> = tag.split('/').map(str::trim).filter(|part| !part.is_empty()).collect();
    let mut label = query::tag_label(&parts.join("/"));
    if label.contains('/') {
        return if label.chars().count() > MAX_TAG_PATH_CHARS { String::new() } else { label };
    }
    if let Some((end, _)) = label.char_indices().nth(40) {
        label.truncate(end);
        if label.ends_with(' ') {
            label.pop();
        }
    }
    label
}

pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    query::distinct_labels(tags.iter().map(|tag| new_tag(tag)))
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
    fn editing_a_minimal_record_keeps_its_added_date_and_only_writes_edits() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let items = store.library.metadata_dir().join("items");
        fs::create_dir_all(&items).unwrap();
        let path = items.join("Frame.2.JPG.json");
        let added = "2021-01-01T00:00:00.000Z";
        let record = serde_json::json!({"id": "frame", "created": added, "updated": added});
        fs::write(&path, record.to_string()).unwrap();
        let tile = catalog::load(root.path(), None).unwrap().tiles.remove(0);
        assert_eq!((tile.name.as_str(), tile.kind.as_str()), ("Frame.2", "image"));
        assert_eq!(tile.file, Some(root.path().join("files/Frame.2.JPG")));
        let edited = store.save(&[&tile], Field::Notes, |t| t.notes = "Keep".into()).unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_ne!(saved["updated"], added);
        assert_eq!(
            saved,
            serde_json::json!({
                "id": "frame", "created": added, "updated": saved["updated"], "notes": "Keep"
            })
        );
        assert_eq!(edited, catalog::load(root.path(), None).unwrap().tiles);
        store.save(&[&edited[0]], Field::Name, |t| t.name = "New title".into()).unwrap();
        assert_eq!(store.library.read_item("Frame.2.JPG").unwrap().name, "New title");
    }

    #[test]
    fn edits_apply_only_the_local_delta_to_external_changes() {
        let root = metadata_library();
        let store = Store::open(root.path());
        let mut disk = store.library.read_item("Alpha.jpg").unwrap();
        disk.tags = vec!["keep".into(), "remove".into()];
        disk.folders = vec!["a".into(), "b".into()];
        store.library.update_item(&disk).unwrap();
        let tile = Tile::from_item(disk.clone(), Some(store.library.media_path(&disk.file).unwrap()), None);
        disk.notes = Some("other editor".into());
        disk.tags = vec!["REMOVE".into(), "night".into()];
        disk.folders = vec!["b".into(), "c".into()];
        disk.extra.insert("ai".into(), serde_json::json!({"caption":"untouched"}));
        disk.extra.insert("folderAdded".into(), serde_json::json!({"b":1,"c":2}));
        store.library.update_item(&disk).unwrap();
        let changed =
            store.save(&[&tile], Field::Tags, |t| t.tags = vec!["keep".into(), "Night".into(), "new".into()]).unwrap();
        assert_eq!(changed[0].tags, ["night", "new"]);
        assert_eq!(changed[0].notes, "other editor");
        store.save(&[&tile], Field::Folders, |t| t.folders = vec!["a".into(), "d".into()]).unwrap();
        let saved = store.library.read_item(&disk.file).unwrap();
        assert_eq!(saved.folders, ["c", "d"]);
        assert_eq!(saved.tags, ["night", "new"]);
        assert_eq!(saved.extra["folderAdded"], serde_json::json!({"c":2}));
        assert_eq!(saved.extra["ai"], disk.extra["ai"]);
    }

    #[test]
    fn unicode_tag_edits_merge_by_identity_without_rewriting_other_tags() {
        let root = metadata_library();
        let store = Store::open(root.path());
        let mut disk = store.library.read_item("Alpha.jpg").unwrap();
        let long = "é".repeat(40);
        let keep = format!("{long}a");
        let remove = format!("{long}b");
        disk.tags = vec!["CAFÉ noir".into(), keep.clone(), remove.clone()];
        store.library.update_item(&disk).unwrap();
        let tile = Tile::from_item(disk.clone(), Some(store.library.media_path(&disk.file).unwrap()), None);
        disk.tags = vec!["cafe\u{301}\tNOIR".into(), keep.clone(), remove, "  ÉTÉ ".into()];
        store.library.update_item(&disk).unwrap();
        let edited = store
            .save(&[&tile], Field::Tags, |t| {
                t.tags = vec![keep.clone(), "été".into(), "new".into()];
            })
            .unwrap();
        assert_eq!(edited[0].tags, [keep, "  ÉTÉ ".into(), "new".into()]);
        assert_eq!(store.library.read_item(&disk.file).unwrap().tags, edited[0].tags);
    }

    #[test]
    fn a_stale_scalar_stops_the_batch_and_a_restore_stops_deletion() {
        let root = metadata_library();
        let store = Store::open(root.path());
        let mut tiles = catalog::load(root.path(), None).unwrap().tiles;
        let mut item = store.library.read_item("Alpha.jpg").unwrap();
        item.rating = 3;
        item.notes = Some("edited".into());
        item.name = "renamed".into();
        store.library.update_item(&item).unwrap();
        for field in [Field::Rating, Field::Name, Field::Notes] {
            let result = store.save(&[&tiles[0], &tiles[1]], field, |t| {
                t.rating = 2;
                t.name = "My title".into();
                t.notes = "My draft".into();
            });
            assert!(result.is_err());
        }
        let drafts: Vec<Item> = store
            .library
            .conflicts()
            .unwrap()
            .iter()
            .map(|path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
            .collect();
        assert_eq!(drafts.len(), 2);
        assert!(drafts.iter().any(|d| d.name == "My title" && d.notes == item.notes));
        assert!(drafts.iter().any(|d| d.name == item.name && d.notes.as_deref() == Some("My draft")));
        assert_eq!(store.library.read_item("Beta.jpg").unwrap().rating, 0);
        let alpha = tiles.iter_mut().find(|t| t.id == item.id).unwrap();
        alpha.trashed = Some(3);
        assert!(store.delete_forever(&[alpha], &Cache::new(root.path().join("cache"))).is_err());
        assert_eq!(store.library.read_item("Alpha.jpg").unwrap(), item);
    }

    #[test]
    fn a_sideways_photo_is_recorded_as_it_is_shown() {
        let root = metadata_library();
        let photo = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/orientation-6.jpg");
        let tile = Store::open(root.path()).import(&photo, None).unwrap().unwrap();
        assert_eq!((tile.width, tile.height), (Some(32), Some(48)));
        let item = Library::open(root.path()).read_item("orientation-6.jpg").unwrap();
        assert_eq!((item.width, item.height), (Some(32), Some(48)));
        assert_eq!(fs::read(tile.file.unwrap()).unwrap(), fs::read(photo).unwrap(), "the original is untouched");
    }

    #[test]
    fn a_conflicting_layout_keeps_both_versions() {
        let root = metadata_library();
        let store = Store::open(root.path());
        let folder = store.create_folder("Lighting", None).unwrap();
        let external = Board {
            mode: "grid".into(),
            view: None,
            spots: Default::default(),
            z_order: vec![],
            hidden: Default::default(),
            extra: Default::default(),
        };
        let local = Board { mode: "free".into(), ..external.clone() };
        store.write_board(&folder.id, None, &external).unwrap();
        assert!(store.write_board(&folder.id, None, &local).is_err());
        assert_eq!(store.read_board(&folder.id).unwrap(), Some(external));
        assert_eq!(store.library.boards().unwrap(), ["Lighting"]);
        let copies = store.library.conflicts().unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(serde_json::from_slice::<Board>(&fs::read(&copies[0]).unwrap()).unwrap(), local);
    }

    #[test]
    fn edits_round_trip() {
        let dir = metadata_library();
        let root = dir.path();
        let store = Store::open(root);
        let cache = Cache::new(root.join("cache"));
        let tiles = catalog::load(root, None).unwrap().tiles;
        let refs: Vec<&Tile> = tiles.iter().collect();
        store.save(&refs, Field::Rating, |tile| tile.rating = 4).unwrap();
        store
            .save(&refs, Field::Tags, |tile| {
                tile.tags = normalize_tags(&["Red".into(), " red ".into(), "blue".into()]);
            })
            .unwrap();
        let folder = store.create_folder("Ideas", None).unwrap();
        store.save(&[&tiles[0]], Field::Folders, |tile| tile.folders = vec![folder.id.clone()]).unwrap();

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

        let trashed = store.save(&[&imported], Field::Trashed, |tile| tile.trashed = Some(5)).unwrap().remove(0);
        let reloaded = catalog::load(root, None).unwrap();
        assert_eq!(reloaded.tiles.iter().find(|tile| tile.id == imported.id).unwrap().trashed, Some(5));

        store.delete_forever(&[&trashed], &cache).unwrap();
        assert!(catalog::load(root, None).unwrap().tiles.iter().all(|tile| tile.id != imported.id));
        assert!(!root.join("files/drop.png").exists());
        assert!(!root.join("metadata/items/drop.png.json").exists());

        let child = store.create_folder("Child", Some(&folder.id)).unwrap();
        assert_eq!(store.rename_folder(&child, "  Kid / one ").unwrap(), "Kid one");
        store.set_folder_color(&child, Some("#ff6b6b")).unwrap();
        assert!(store.set_folder_color(&child, Some("red; drop table")).is_err());
        assert!(store.set_folder_parent(&folder, Some(&child.id)).is_err());
        store.set_folder_parent(&child, None).unwrap();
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
            hidden: Default::default(),
            extra: Default::default(),
        };
        store.write_board(&folder.id, None, &board).unwrap();
        assert_eq!(store.read_board(&folder.id).unwrap().unwrap().z_order, ["a"]);
        let other = store.create_folder("Cinema", None).unwrap();
        assert_eq!(store.rename_folder(&folder, "Cinema").unwrap(), "Cinema");
        assert_eq!(store.read_board(&folder.id).unwrap(), Some(board));
        assert_eq!(store.read_board(&other.id).unwrap(), None);
        for kind in ["boards", "folders"] {
            let dir = root.join("metadata").join(kind);
            assert!(dir.join("Ideas.json").is_file(), "a rename keeps the filename");
            assert!(!dir.join("Cinema (2).json").exists());
        }
        store.delete_folders(&[folder.id.clone(), child.id.clone(), other.id]).unwrap();
        assert!(!root.join("metadata/boards/Ideas.json").exists());
        assert!(load_folders(root).unwrap().is_empty());

        assert_eq!(store.read_appearance().unwrap(), None);
        store.change_appearance(Change::Scheme(appearance::Scheme::Light)).unwrap();
        store.change_appearance(Change::Accent([1, 2, 3])).unwrap();
        let stored = store.read_appearance().unwrap().unwrap();
        assert_eq!(appearance::Appearance::from_stored(Some(&stored)).scheme, appearance::Scheme::Light);
        assert_eq!((stored["scheme"].as_str(), stored["accent"].as_str()), (Some("light"), Some("#010203")));
    }

    #[test]
    fn imports_omit_redundant_keys_but_keep_measurements_and_source() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let tile = store.import(&png(root.path()), None).unwrap().unwrap();
        let path = root.path().join("metadata/items/drop.png.json");
        let record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            record,
            serde_json::json!({
                "id": tile.id, "created": Millis(tile.created), "updated": Millis(tile.created),
                "width": 4, "height": 2, "size": tile.size, "source": "upload"
            })
        );
        assert_eq!(catalog::load(root.path(), None).unwrap().tiles, [tile]);
    }

    #[test]
    fn flat_files_keep_names_and_never_overwrite_an_original() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let path = root.path().join("Città  100%.PNG");
        fs::write(&path, b"one").unwrap();
        let first = store.import(&path, None).unwrap().unwrap();
        let original = root.path().join("files/Città  100%.PNG");
        assert_eq!(first.file.as_ref(), Some(&original));
        store.save(&[&first], Field::Name, |tile| tile.name = "Edited title".into()).unwrap();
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
    fn an_import_needs_a_folder_that_still_exists() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let path = png(root.path());
        let folder = store.create_folder("Ideas", None).unwrap();
        store.delete_folders(std::slice::from_ref(&folder.id)).unwrap();
        for id in [folder.id.as_str(), "never-existed"] {
            let message = store.import(&path, Some(id)).unwrap_err().to_string();
            assert!(message.contains("no longer exists"), "{message}");
        }
        assert!(store.library.items().unwrap().is_empty());
        assert_eq!(fs::read_dir(root.path().join("files")).unwrap().count(), 0, "nothing is left behind");
        store.delete_folders(&[folder.id]).unwrap();
    }

    #[test]
    fn imports_racing_a_folder_deletion_never_keep_the_deleted_folder() {
        for _ in 0..20 {
            let root = tempfile::tempdir().unwrap();
            let store = Store::open(&create_library(root.path()).unwrap());
            let folder = store.create_folder("Ideas", None).unwrap();
            let kept = store.create_folder("Kept", None).unwrap();
            let start = std::sync::Barrier::new(5);
            std::thread::scope(|scope| {
                for n in 0..4u8 {
                    let (store, folder, start) = (&store, &folder, &start);
                    scope.spawn(move || {
                        let media = Some(Media::Bytes(vec![n]));
                        let new = NewItem { name: format!("{n}"), ext: "png".into(), media, ..Default::default() };
                        start.wait();
                        let _ = store.add(new, Some(&folder.id));
                    });
                }
                start.wait();
                store.delete_folders(std::slice::from_ref(&folder.id)).unwrap();
            });
            let catalog = catalog::load(root.path(), None).unwrap();
            assert_eq!(catalog.folders, [kept]);
            assert!(catalog.tiles.iter().all(|tile| tile.folders.is_empty()));
        }
    }

    #[test]
    fn deleting_a_folder_clears_only_its_own_memberships() {
        let root = metadata_library();
        let store = Store::open(root.path());
        let gone = store.create_folder("Gone", None).unwrap();
        let kept = store.create_folder("Kept", None).unwrap();
        let mut item = store.library.read_item("Alpha.jpg").unwrap();
        item.folders = vec![gone.id.clone(), kept.id.clone()];
        item.extra.insert("folderAdded".into(), serde_json::json!({ gone.id.clone(): 1, kept.id.clone(): 2 }));
        store.library.update_item(&item).unwrap();
        let other = store.library.read_item("Beta.jpg").unwrap();
        store.delete_folders(&[gone.id]).unwrap();
        let saved = store.library.read_item("Alpha.jpg").unwrap();
        assert_eq!(saved.folders, std::slice::from_ref(&kept.id));
        assert_eq!(saved.extra["folderAdded"], serde_json::json!({ kept.id: 2 }));
        assert_eq!(store.library.read_item("Beta.jpg").unwrap(), other);
    }

    #[test]
    fn importing_trashed_media_again_points_to_the_trash() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let path = png(root.path());
        let tile = store.import(&path, None).unwrap().unwrap();
        let named = store.save(&[&tile], Field::Name, |tile| tile.name = "Blue hour".into()).unwrap().remove(0);
        let trashed = store.save(&[&named], Field::Trashed, |tile| tile.trashed = Some(5)).unwrap().remove(0);
        let err = store.import(&path, None).unwrap_err();
        assert!(err.is::<InTrash>());
        let message = err.to_string();
        assert!(["Blue hour", "Trash", "Restore"].iter().all(|word| message.contains(word)), "{message}");
        assert_eq!(catalog::load(root.path(), None).unwrap().tiles, std::slice::from_ref(&trashed));
        store.save(&[&trashed], Field::Trashed, |tile| tile.trashed = None).unwrap();
        assert!(store.import(&path, None).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn edits_keep_shared_permissions_while_conflict_copies_stay_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = metadata_library();
        let store = Store::open(root.path());
        let record = root.path().join("metadata/items/Alpha.jpg.json");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        fs::set_permissions(&record, fs::Permissions::from_mode(0o644)).unwrap();
        let tiles = catalog::load(root.path(), None).unwrap().tiles;
        let alpha = tiles.iter().find(|tile| tile.id == "Alpha").unwrap();
        store.save(&[alpha], Field::Notes, |tile| tile.notes = "Shared".into()).unwrap();
        assert_eq!(mode(&record), 0o644);
        assert!(store.save(&[alpha], Field::Notes, |tile| tile.notes = "Stale".into()).is_err());
        let copies = store.library.conflicts().unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(mode(&copies[0]), 0o600);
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
        assert!(store.save(&[&first], Field::Rating, |tile| tile.rating = 3).is_err());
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
        assert_eq!(fs::read_to_string(empty.join("AGENTS.md")).unwrap(), include_str!("../docs/library-agents.md"));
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
    fn new_tag_normalizes_paths_without_adding_ancestors_or_truncating_segments() {
        let tags = [" # / Cafe\u{301}  Noir // 海 / ".into(), "café noir/海".into(), " / / ".into()];
        assert_eq!(normalize_tags(&tags), ["Café Noir/海"]);
        let path = format!("a/{}", "海".repeat(MAX_TAG_PATH_CHARS - 2));
        assert_eq!(new_tag(&path), path);
        assert!(new_tag(&format!("{path}b")).is_empty());
        assert_eq!(new_tag(&"海".repeat(41)), "海".repeat(40));
    }

    #[test]
    fn tag_edits_do_not_merge_explicit_parents_with_descendants() {
        let before = ["Art".into(), "Art/Ink".into()];
        let mut disk = vec!["art".into(), "ART / ink".into(), "Art/Ink/Wash".into()];
        merge_membership(&mut disk, &before, &["art/ink".into()], query::same_tag);
        assert_eq!(disk, ["ART / ink", "Art/Ink/Wash"]);
        merge_membership(&mut disk, &["art/ink".into()], &["Art".into()], query::same_tag);
        assert_eq!(disk, ["Art/Ink/Wash", "Art"]);
    }

    #[test]
    fn normalizes_names_and_deduplicates_tags() {
        assert_eq!(clean_name("  a/b:c  ", 120), "a b c");
        assert_eq!(clean_name("???", 120), "untitled");
        assert_eq!(normalize_tags(&["  x  y ".into(), "X Y".into(), "".into()]), ["x y"]);
        assert_eq!(normalize_tags(&[" Cafe\u{301}  Noir".into(), "CAFÉ NOIR".into()]), ["Café Noir"]);
        assert_eq!(normalize_tags(&["e\u{301}".repeat(41), "É".repeat(42)]), ["é".repeat(40)]);
        assert_eq!(new_tag(&format!("{} more", "é".repeat(39))), "é".repeat(39));
        assert_eq!(kind_of("gif"), "gif");
    }
}
