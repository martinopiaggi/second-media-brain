use std::path::{Path, PathBuf};

/// Explorer and the shell thumbnail provider expect backslashes and ordinary Win32 paths.
pub(crate) fn for_shell(path: &Path) -> PathBuf {
    if let Some(ordinary) = path.to_str().and_then(ordinary_path) {
        // Win32 can reinterpret verbatim names (e.g. trailing dots). Only pass a different
        // spelling to the shell if it resolves back to the exact canonical path we checked.
        if ordinary.canonicalize().is_ok_and(|resolved| resolved.as_os_str() == path.as_os_str()) {
            return ordinary;
        }
        return path.to_owned();
    }
    path.components().collect()
}

fn ordinary_path(path: &str) -> Option<PathBuf> {
    let rest = path.strip_prefix(r"\\?\")?;
    if let Some(share) = rest.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{share}").into());
    }
    match rest.as_bytes() {
        [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic() => Some(rest.into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_spelling_handles_drive_and_unc_but_not_devices() {
        for (verbatim, expected) in [
            (r"\\?\D:\My Library\夜.mp4", r"D:\My Library\夜.mp4"),
            (r"\\?\UNC\server\share\manifest.json", r"\\server\share\manifest.json"),
        ] {
            assert_eq!(ordinary_path(verbatim).as_deref(), Some(Path::new(expected)));
        }
        for other in [r"C:\clip.mp4", r"\\?\Volume{abc}\clip.mp4", r"\\.\PhysicalDrive0", r"\\?\C:relative"] {
            assert_eq!(ordinary_path(other), None);
        }
    }

    #[cfg(windows)]
    #[test]
    fn shell_spelling_round_trips_an_existing_export() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("contact sheet.jpg");
        std::fs::write(&file, [])?;
        let canonical = file.canonicalize()?;
        let shell = for_shell(&canonical);
        assert!(!shell.as_os_str().as_encoded_bytes().starts_with(br"\\?\"));
        assert_eq!(shell.canonicalize()?, canonical);
        Ok(())
    }

    #[test]
    fn shell_spelling_requires_the_same_target() {
        let missing = Path::new(r"\\?\C:\nonexistent\clip.mp4.");
        assert_eq!(for_shell(missing), missing);
    }
}
