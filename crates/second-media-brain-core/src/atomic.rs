use std::{fs, io, io::Write, path::Path, thread, time::Duration};

const RENAME_ATTEMPTS: u32 = 8;
const FIRST_RETRY_DELAY: Duration = Duration::from_millis(5);

pub fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = stage(path, bytes)?;
    temporary.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = stage(path, bytes)?;
    rename_with_retry(temporary.path(), path)
}

fn stage(path: &Path, bytes: &[u8]) -> io::Result<tempfile::NamedTempFile> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    Ok(temporary)
}

/// Like `write`, but a file that is already there keeps its permissions, so people sharing a library can still read it.
pub fn update(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = stage(path, bytes)?;
    #[cfg(unix)]
    keep_access(path, temporary.as_file())?;
    rename_with_retry(temporary.path(), path)
}

#[cfg(unix)]
fn keep_access(path: &Path, staged: &fs::File) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
    let existing = match fs::metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        found => found?,
    };
    let created = staged.metadata()?;
    let mut mode = existing.mode() & 0o777;
    // The group's permissions belong to the old group: never hand them to a different one.
    if existing.gid() != created.gid() && fchown(staged, None, Some(existing.gid())).is_err() {
        mode &= !0o070;
    }
    if mode != created.mode() & 0o777 {
        staged.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// Remove `path`; a file that is already gone counts as removed.
pub fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

// On Windows a sync tool or a virus scanner may hold the target open for a moment, and the rename fails.
fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut delay = FIRST_RETRY_DELAY;
    let mut attempt = 1;
    loop {
        match fs::rename(from, to) {
            Err(err) if attempt < RENAME_ATTEMPTS && held_by_another_program(&err) => {
                thread::sleep(delay);
                delay *= 2;
                attempt += 1;
            }
            result => return result,
        }
    }
}

fn held_by_another_program(err: &io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    cfg!(windows)
        && matches!(err.raw_os_error(), Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_file_and_leaves_nothing_else_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("a.json");
        write(&path, b"one").unwrap();
        write(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["a.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_update_keeps_permissions_but_new_and_private_files_stay_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        update(&path, b"one").unwrap();
        assert_eq!(mode(), 0o600);
        for shared in [0o644, 0o664, 0o640] {
            fs::set_permissions(&path, fs::Permissions::from_mode(shared)).unwrap();
            update(&path, b"two").unwrap();
            assert_eq!(mode(), shared);
        }
        write(&path, b"secret").unwrap();
        assert_eq!(mode(), 0o600);
    }

    #[test]
    fn removing_a_missing_file_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        remove(&dir.path().join("gone.json")).unwrap();
    }
}
