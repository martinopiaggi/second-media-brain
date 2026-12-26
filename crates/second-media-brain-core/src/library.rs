use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::{Serialize, de::DeserializeOwned};

use crate::{
    atomic,
    model::{Board, Folder, Item, ItemRecord, Settings},
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{}: {source}", path.display())]
    Json { path: PathBuf, source: serde_json::Error },
    #[error("{0:?} is not a valid id")]
    InvalidId(String),
    #[error("{0:?} is not a portable filename")]
    InvalidName(String),
    #[error("{0:?} does not match the record on disk")]
    Mismatch(String),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
pub struct Library {
    metadata: PathBuf,
    files: PathBuf,
}

impl Library {
    pub fn open(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Library { metadata: root.join("metadata"), files: root.join("files") }
    }

    pub fn metadata_dir(&self) -> &Path {
        &self.metadata
    }

    pub fn files_dir(&self) -> &Path {
        &self.files
    }

    pub fn media_path(&self, file: &str) -> Result<PathBuf> {
        Ok(self.files.join(valid_name(file)?))
    }

    pub fn items(&self) -> Result<Vec<String>> {
        list(&self.metadata.join("items"))
    }

    pub fn read_item(&self, file: &str) -> Result<Item> {
        let mut item: Item = read(&self.path("items", file)?)?;
        valid_id(&item.id)?;
        item.resolve(file);
        if item.file != file {
            return Err(Error::Mismatch(file.into()));
        }
        Ok(item)
    }

    pub fn create_item(&self, item: &Item) -> Result<()> {
        valid_id(&item.id)?;
        create(&self.path("items", &item.file)?, &ItemRecord(item))
    }

    pub fn update_item(&self, item: &Item) -> Result<()> {
        valid_id(&item.id)?;
        write(&self.path("items", &item.file)?, &ItemRecord(item))
    }

    pub fn remove_item(&self, file: &str) -> Result<()> {
        remove(&self.path("items", file)?)
    }

    pub fn folders(&self) -> Result<Vec<String>> {
        list(&self.metadata.join("folders"))
    }

    pub fn read_folder(&self, stem: &str) -> Result<Folder> {
        let folder: Folder = read(&self.path("folders", stem)?)?;
        valid_id(&folder.id)?;
        Ok(folder)
    }

    pub fn create_folder(&self, stem: &str, folder: &Folder) -> Result<()> {
        valid_id(&folder.id)?;
        create(&self.path("folders", stem)?, folder)
    }

    pub fn update_folder(&self, stem: &str, folder: &Folder) -> Result<()> {
        valid_id(&folder.id)?;
        write(&self.path("folders", stem)?, folder)
    }

    pub fn remove_folder(&self, stem: &str) -> Result<()> {
        remove(&self.path("folders", stem)?)
    }

    pub fn boards(&self) -> Result<Vec<String>> {
        list(&self.metadata.join("boards"))
    }

    pub fn read_board(&self, stem: &str) -> Result<Board> {
        read(&self.path("boards", stem)?)
    }

    pub fn create_board(&self, stem: &str, board: &Board) -> Result<()> {
        create(&self.path("boards", stem)?, board)
    }

    pub fn write_board(&self, stem: &str, board: &Board) -> Result<()> {
        write(&self.path("boards", stem)?, board)
    }

    pub fn remove_board(&self, stem: &str) -> Result<()> {
        remove(&self.path("boards", stem)?)
    }

    pub fn read_settings(&self) -> Result<Settings> {
        let path = self.metadata.join("settings.json");
        if !path.try_exists().map_err(|source| Error::Io { path: path.clone(), source })? {
            return Ok(Settings::new());
        }
        read(&path)
    }

    pub fn write_settings(&self, settings: &Settings) -> Result<()> {
        write(&self.metadata.join("settings.json"), settings)
    }

    pub fn conflicts(&self) -> Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        for dir in [
            self.metadata.clone(),
            self.metadata.join("items"),
            self.metadata.join("folders"),
            self.metadata.join("boards"),
            self.files.clone(),
        ] {
            for entry in read_dir(&dir)? {
                if entry.file_name().to_string_lossy().contains(".sync-conflict-") {
                    found.push(entry.path());
                }
            }
        }
        found.sort();
        Ok(found)
    }

    fn path(&self, kind: &str, stem: &str) -> Result<PathBuf> {
        Ok(self.metadata.join(kind).join(format!("{}.json", valid_name(stem)?)))
    }
}

pub fn is_valid_id(id: &str) -> bool {
    (1..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn valid_id(id: &str) -> Result<()> {
    if is_valid_id(id) { Ok(()) } else { Err(Error::InvalidId(id.into())) }
}

/// Leave room for `.json` on filesystems with a 255-byte component limit.
pub fn is_valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 250
        || name.ends_with(['.', ' '])
        || name.contains(".sync-conflict-")
        || name.chars().any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
    {
        return false;
    }
    let device = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    !matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !["COM", "LPT"].iter().any(|prefix| {
            device
                .strip_prefix(prefix)
                .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
        })
}

fn valid_name(name: &str) -> Result<&str> {
    if is_valid_name(name) { Ok(name) } else { Err(Error::InvalidName(name.into())) }
}

pub fn to_json<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).map_err(|source| Error::Io { path: path.into(), source })?;
    serde_json::from_slice(&bytes).map_err(|source| Error::Json { path: path.into(), source })
}

fn create<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = to_json(value).map_err(|source| Error::Json { path: path.into(), source })?;
    atomic::create(path, &bytes).map_err(|source| Error::Io { path: path.into(), source })
}

fn write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = to_json(value).map_err(|source| Error::Json { path: path.into(), source })?;
    atomic::update(path, &bytes).map_err(|source| Error::Io { path: path.into(), source })
}

fn remove(path: &Path) -> Result<()> {
    atomic::remove(path).map_err(|source| Error::Io { path: path.into(), source })
}

fn list(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in read_dir(dir)? {
        let name = entry.file_name();
        if let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".json"))
            && !stem.contains(".sync-conflict-")
            && entry.file_type().map_err(|source| Error::Io { path: entry.path(), source })?.is_file()
            && !is_appledouble(&entry.path())?
        {
            names.push(valid_name(stem)?.to_string());
        }
    }
    names.sort();
    Ok(names)
}

/// Whether `path` is a `._` companion that macOS writes beside a file on drives without extended attributes. A record
/// whose own name starts with `._` is not one: only the content tells them apart.
pub fn is_appledouble(path: &Path) -> Result<bool> {
    const MAGIC: [u8; 4] = [0x00, 0x05, 0x16, 0x07];
    if !path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"._")) {
        return Ok(false);
    }
    let mut start = [0; MAGIC.len()];
    match fs::File::open(path).and_then(|mut file| file.read_exact(&mut start)) {
        Ok(()) => Ok(start == MAGIC),
        Err(err) if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof) => Ok(false),
        Err(source) => Err(Error::Io { path: path.into(), source }),
    }
}

fn read_dir(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    let listing = match fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(Error::Io { path: dir.into(), source }),
    };
    listing.collect::<io::Result<Vec<_>>>().map_err(|source| Error::Io { path: dir.into(), source })
}
