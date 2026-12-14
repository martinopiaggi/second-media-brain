pub mod api;
pub mod appearance;
pub mod arena;
pub mod catalog;
pub mod color;
pub mod decode;
pub mod layout;
pub mod links;
pub mod multipart;
pub mod query;
pub mod store;
pub mod thumbs;
pub mod video;
pub mod zoom;

mod shell;

/// Keep existing preferences, extension tokens and thumbnails in place across the rename.
pub fn app_dir(base: &std::path::Path) -> std::path::PathBuf {
    let dir = base.join("Second Media Brain");
    let legacy = base.join("Abacus");
    if !dir.exists() && legacy.is_dir() { legacy } else { dir }
}

#[cfg(test)]
mod tests {
    use super::app_dir;

    #[test]
    fn only_existing_installations_reuse_the_old_directory() {
        let base = tempfile::tempdir().unwrap();
        let current = base.path().join("Second Media Brain");
        let legacy = base.path().join("Abacus");
        assert_eq!(app_dir(base.path()), current);
        std::fs::create_dir(&legacy).unwrap();
        assert_eq!(app_dir(base.path()), legacy);
        std::fs::create_dir(&current).unwrap();
        assert_eq!(app_dir(base.path()), current);
    }
}
