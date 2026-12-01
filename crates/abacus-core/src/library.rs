use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Serialize, de::DeserializeOwned};

use crate::{
    atomic,
    model::{Board, Folder, Item, Settings},
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{}: {source}", path.display())]
    Json { path: PathBuf, source: serde_json::Error },
    #[error("{0:?} is not a valid id: use 1 to 80 characters from A-Z a-z 0-9 _ -")]
    InvalidId(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// A metadata file found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// A library: JSON metadata in one folder, media in another. See docs/library-format.md.
#[derive(Debug, Clone)]
pub struct Library {
    metadata: PathBuf,
    files: PathBuf,
}

impl Library {
    /// The library in `root`: `root/metadata` and `root/files`.
    pub fn open(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self::with_folders(root.join("metadata"), root.join("files"))
    }

    pub fn with_folders(metadata: impl Into<PathBuf>, files: impl Into<PathBuf>) -> Self {
        Library { metadata: metadata.into(), files: files.into() }
    }

    pub fn metadata_dir(&self) -> &Path {
        &self.metadata
    }

    pub fn files_dir(&self) -> &Path {
        &self.files
    }

    pub fn media_dir(&self, id: &str) -> Result<PathBuf> {
        Ok(self.files.join(valid(id)?))
    }

    /// Where an item's media is, if it has any.
    pub fn media_path(&self, id: &str, item: &Item) -> Result<Option<PathBuf>> {
        let Some(file) = item.file.as_deref() else { return Ok(None) };
        Ok(Some(self.media_dir(id)?.join(file)))
    }

    pub fn items(&self) -> Result<Vec<Entry>> {
        list(&self.items_dir())
    }

    pub fn read_item(&self, id: &str) -> Result<Item> {
        read(&self.items_dir().join(file_name(id)?))
    }

    pub fn write_item(&self, id: &str, item: &Item) -> Result<()> {
        write(&self.items_dir().join(file_name(id)?), item)
    }

    pub fn remove_item(&self, id: &str) -> Result<()> {
        remove(&self.items_dir().join(file_name(id)?))
    }

    pub fn folders(&self) -> Result<Vec<Entry>> {
        list(&self.folders_dir())
    }

    pub fn read_folder(&self, id: &str) -> Result<Folder> {
        read(&self.folders_dir().join(file_name(id)?))
    }

    pub fn write_folder(&self, id: &str, folder: &Folder) -> Result<()> {
        write(&self.folders_dir().join(file_name(id)?), folder)
    }

    pub fn remove_folder(&self, id: &str) -> Result<()> {
        remove(&self.folders_dir().join(file_name(id)?))
    }

    pub fn boards(&self) -> Result<Vec<Entry>> {
        list(&self.boards_dir())
    }

    pub fn read_board(&self, folder_id: &str) -> Result<Board> {
        read(&self.boards_dir().join(file_name(folder_id)?))
    }

    pub fn write_board(&self, folder_id: &str, board: &Board) -> Result<()> {
        write(&self.boards_dir().join(file_name(folder_id)?), board)
    }

    pub fn remove_board(&self, folder_id: &str) -> Result<()> {
        remove(&self.boards_dir().join(file_name(folder_id)?))
    }

    /// The shared settings; none yet is an empty set.
    pub fn read_settings(&self) -> Result<Settings> {
        let path = self.settings_path();
        if !path.exists() {
            return Ok(Settings::new());
        }
        read(&path)
    }

    pub fn write_settings(&self, settings: &Settings) -> Result<()> {
        write(&self.settings_path(), settings)
    }

    /// Copies a sync tool made when two devices changed the same file before they synced.
    pub fn conflicts(&self) -> Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        for dir in [self.metadata.clone(), self.items_dir(), self.folders_dir(), self.boards_dir()] {
            for entry in read_dir(&dir)? {
                if entry.file_name().to_string_lossy().contains(".sync-conflict-") {
                    found.push(entry.path());
                }
            }
        }
        found.sort();
        Ok(found)
    }

    fn items_dir(&self) -> PathBuf {
        self.metadata.join("items")
    }

    fn folders_dir(&self) -> PathBuf {
        self.metadata.join("folders")
    }

    fn boards_dir(&self) -> PathBuf {
        self.metadata.join("boards")
    }

    fn settings_path(&self) -> PathBuf {
        self.metadata.join("settings.json")
    }
}

pub fn is_valid_id(id: &str) -> bool {
    (1..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Pretty JSON with a trailing newline, as every implementation writes it.
pub fn to_json<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn valid(id: &str) -> Result<&str> {
    if is_valid_id(id) { Ok(id) } else { Err(Error::InvalidId(id.to_string())) }
}

fn file_name(id: &str) -> Result<String> {
    Ok(format!("{}.json", valid(id)?))
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).map_err(|source| Error::Io { path: path.into(), source })?;
    serde_json::from_slice(&bytes).map_err(|source| Error::Json { path: path.into(), source })
}

fn write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = to_json(value).map_err(|source| Error::Json { path: path.into(), source })?;
    atomic::write(path, &bytes).map_err(|source| Error::Io { path: path.into(), source })
}

fn remove(path: &Path) -> Result<()> {
    atomic::remove(path).map_err(|source| Error::Io { path: path.into(), source })
}

/// The `<id>.json` files in `dir`. Temporary files and conflict copies don't have a valid id, so they are skipped.
fn list(dir: &Path) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in read_dir(dir)? {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")).filter(|id| is_valid_id(id)) else {
            continue;
        };
        // On Windows this comes with the directory listing, without opening the file.
        let meta = entry.metadata().map_err(|source| Error::Io { path: entry.path(), source })?;
        if meta.is_file() {
            entries.push(Entry { id: id.to_string(), size: meta.len(), modified: meta.modified().ok() });
        }
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(entries)
}

fn read_dir(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    let listing = match fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(Error::Io { path: dir.into(), source }),
    };
    listing.collect::<io::Result<Vec<_>>>().map_err(|source| Error::Io { path: dir.into(), source })
}
