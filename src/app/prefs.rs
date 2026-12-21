use std::{collections::BTreeSet, path::PathBuf};

use anyhow::Context;
use second_media_brain::{layout::Layout, query::SortKey};
use serde::{Deserialize, Serialize};

pub const DEFAULT_TILE: f32 = 168.0;
pub const MIN_TILE: f32 = 96.0;
pub const MAX_TILE: f32 = 360.0;

/// This device's preferences, in `%LOCALAPPDATA%\Second Media Brain\desktop.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub tile: f32,
    pub size_by_rating: bool,
    pub rating_strength: u8,
    pub sort: SortKey,
    pub descending: bool,
    pub layout: Layout,
    pub captions: bool,
    /// The library opened last, used when none is named on the command line.
    pub library: Option<PathBuf>,
    /// Folders open in the sidebar.
    pub expanded: BTreeSet<String>,
    pub tags_open: bool,
    /// Native blur belongs to this desktop, not the library shared with other devices.
    pub frosted: bool,
    /// Elastic board motion is a display preference, never a change to the saved layout.
    pub wobbly_windows: bool,
    /// How the last floating board was left.
    pub float: Float,
}

/// A floating board's background, whether it stays above other programs, and where it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Float {
    /// Only the empty canvas, never the pictures or controls. Keep the existing desktop.json key.
    pub opacity: f32,
    pub on_top: bool,
    /// Left, top, width and height on the screen.
    pub bounds: Option<[f32; 4]>,
}

impl Default for Float {
    fn default() -> Self {
        Float { opacity: 0., on_top: true, bounds: None }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            tile: DEFAULT_TILE,
            size_by_rating: true,
            rating_strength: 100,
            sort: SortKey::Created,
            descending: true,
            layout: Layout::Masonry,
            captions: true,
            library: None,
            expanded: BTreeSet::new(),
            tags_open: true,
            frosted: true,
            wobbly_windows: true,
            float: Float::default(),
        }
    }
}

/// Where this device keeps its preferences, its crash log and, under `thumbs`, its thumbnails. Tests keep theirs
/// apart, so running them never touches those of the app in use.
pub fn data_dir() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!(
            "second-media-brain-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
    }
    let home_data = if cfg!(target_os = "macos") { "Library/Application Support" } else { ".local/share" };
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()).map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(home_data)))
        .unwrap_or_else(std::env::temp_dir);
    second_media_brain::app_dir(&base)
}

impl Prefs {
    pub fn waterfall_strength(&self) -> u8 {
        if self.size_by_rating { self.rating_strength } else { 0 }
    }

    fn path() -> PathBuf {
        data_dir().join("desktop.json")
    }

    /// Missing or unreadable preferences are the defaults: nothing in them is worth refusing to start over.
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(Self::path()) else { return Prefs::default() };
        let mut prefs: Prefs = serde_json::from_str(&text).unwrap_or_default();
        prefs.tile = prefs.tile.clamp(MIN_TILE, MAX_TILE);
        prefs.rating_strength = prefs.rating_strength.clamp(1, 100);
        prefs.float.opacity = prefs.float.opacity.clamp(0., 1.);
        prefs
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(&path, text + "\n").with_context(|| format!("saving {}", path.display()))
    }
}

/// The library opened last time, if it still exists.
pub fn remembered_library() -> Option<PathBuf> {
    Prefs::load().library.filter(|path| path.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_older_builds_wrote_still_reads() {
        let old = r#"{ "tile": 168.0, "sort": "Random", "descending": true, "layout": "Waterfall", "captions": false,
            "library": "C:\\lib" }"#;
        let prefs: Prefs = serde_json::from_str(old).unwrap();
        assert_eq!(prefs.sort, SortKey::Random);
        assert_eq!(prefs.layout, Layout::Masonry);
        assert!(!prefs.captions);
        assert!(prefs.tags_open);
        assert!(prefs.frosted);
        assert!(prefs.wobbly_windows);
        assert_eq!(prefs.waterfall_strength(), 100);
        assert_eq!(prefs.library, Some(PathBuf::from("C:\\lib")));
        assert_eq!(prefs.float, Float::default(), "a floating board starts with a clear background and on top");
    }
}
