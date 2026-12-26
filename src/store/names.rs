use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::Path,
};

use anyhow::{Context, bail};
use second_media_brain_core::{Error, Library, is_valid_name};
use tempfile::NamedTempFile;
use unicode_normalization::UnicodeNormalization;

use super::{InTrash, Media};

fn key(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

fn candidates(stem: &str, ext: &str) -> impl Iterator<Item = String> {
    let stem = stem
        .replace(".sync-conflict-", "-conflict-")
        .replace(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c), "_");
    let stem = if stem.trim().is_empty() { "untitled".to_string() } else { stem };
    let extension = if ext.is_empty() { String::new() } else { format!(".{ext}") };
    (1u64..).map(move |n| {
        let suffix = if n == 1 { extension.clone() } else { format!(" ({n}){extension}") };
        let end = stem.floor_char_boundary(250 - suffix.len());
        let mut name = format!("{}{suffix}", &stem[..end]);
        if name.ends_with([' ', '.']) {
            name = name.trim_end_matches([' ', '.']).to_owned();
        }
        if !is_valid_name(&name) {
            let end = stem.floor_char_boundary(249 - suffix.len());
            name = format!("_{}{suffix}", stem[..end].trim_end_matches([' ', '.']));
        }
        name
    })
}

pub(super) fn folder_stem(library: &Library, name: &str) -> anyhow::Result<String> {
    let mut names = library.folders()?;
    names.extend(library.boards()?);
    let taken: HashSet<_> = names.iter().map(|name| key(name)).collect();
    for stem in candidates(name, "") {
        if !taken.contains(&key(&stem)) {
            return Ok(stem);
        }
    }
    bail!("no available name for {name}")
}

pub(super) fn stage(dir: &Path, media: Media) -> io::Result<NamedTempFile> {
    fs::create_dir_all(dir)?;
    let mut staged = match media {
        Media::Download(file) => file,
        Media::Bytes(bytes) => {
            let mut file = NamedTempFile::new_in(dir)?;
            file.write_all(&bytes)?;
            file
        }
        Media::Copy(path) => {
            let mut file = NamedTempFile::new_in(dir)?;
            io::copy(&mut fs::File::open(path)?, &mut file)?;
            file
        }
    };
    staged.flush()?;
    staged.as_file().sync_all()?;
    Ok(staged)
}

fn identical(a: &Path, b: &Path) -> io::Result<bool> {
    let mut left = fs::File::open(a)?;
    let mut right = fs::File::open(b)?;
    if left.metadata()?.len() != right.metadata()?.len() {
        return Ok(false);
    }
    let (mut x, mut y) = ([0; 16384], [0; 16384]);
    loop {
        let n = left.read(&mut x)?;
        if n == 0 {
            return Ok(right.read(&mut y)? == 0);
        }
        right.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// Media whose record is still syncing counts as active.
fn reject_trashed(library: &Library, file: &str) -> anyhow::Result<()> {
    match library.read_item(file) {
        Ok(item) if item.trashed.is_some() => Err(InTrash { name: item.name }.into()),
        Err(Error::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        found => found.map(drop).map_err(Into::into),
    }
}

/// None means the same media is already filed under this name; if it is in the trash, that is an `InTrash` error.
/// The directory listing protects case-insensitive peers. The no-clobber publish also protects against concurrent imports.
pub(super) fn place(
    library: &Library,
    mut staged: NamedTempFile,
    stem: &str,
    ext: &str,
) -> anyhow::Result<Option<String>> {
    if ext.len() > 16 || !ext.bytes().all(|c| c.is_ascii_alphanumeric()) {
        bail!("invalid media extension");
    }
    let dir = library.files_dir();
    let mut taken = HashMap::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        taken.insert(key(&name), name);
    }
    let records: HashMap<_, _> = library.items()?.into_iter().map(|name| (key(&name), name)).collect();
    for name in candidates(stem, ext) {
        let folded = key(&name);
        if let Some(existing) = taken.get(&folded) {
            let path = dir.join(existing);
            if let Some(record) = records.get(&folded)
                && path.symlink_metadata()?.is_file()
                && identical(&path, staged.path())?
            {
                reject_trashed(library, record)?;
                return Ok(None);
            }
            continue;
        }
        if records.contains_key(&folded) {
            continue;
        }
        let path = library.media_path(&name)?;
        match staged.persist_noclobber(&path) {
            Ok(_) => return Ok(Some(name)),
            Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {
                staged = err.file;
                if path.symlink_metadata()?.is_file() && identical(&path, staged.path())? {
                    reject_trashed(library, &name)?;
                    return Ok(None);
                }
            }
            Err(err) => return Err(err.error).with_context(|| format!("writing {}", path.display())),
        }
    }
    bail!("no available name for {stem}")
}
