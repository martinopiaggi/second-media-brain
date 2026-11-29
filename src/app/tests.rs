//! The app driven through GPUI's headless test platform: windows without a screen, clicks and keys simulated.

use abacus_core::{Item, Library, Millis};
use abacus_desktop::catalog;
use gpui::{TestAppContext, VisualTestContext};

use super::{Gallery, Root};

fn item(name: &str, created: i64) -> Item {
    Item {
        name: name.into(),
        kind: "bookmark".into(),
        file: None,
        mime: None,
        width: None,
        height: None,
        duration: None,
        size: 0,
        source: "web".into(),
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

/// A library of posts without media, so no thumbnail is ever made: the loader's threads stay idle.
fn library(names: &[&str]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path());
    for (at, name) in names.iter().enumerate() {
        library.write_item(&format!("item{at}"), &item(name, at as i64 + 1)).unwrap();
    }
    root
}

fn open<'a>(root: &tempfile::TempDir, cx: &'a mut TestAppContext) -> (gpui::Entity<Root>, &'a mut VisualTestContext) {
    cx.update(|cx| cx.bind_keys(super::input_bindings()));
    let catalog = catalog::load(root.path(), None);
    cx.add_window_view(|window, cx| Root::new(Some(catalog), window, cx))
}

fn gallery(root: &gpui::Entity<Root>, cx: &mut VisualTestContext) -> gpui::Entity<Gallery> {
    root.read_with(cx, |root, _| root.gallery.clone()).expect("a library is open")
}

#[gpui::test]
fn without_a_library_the_window_asks_for_one(cx: &mut TestAppContext) {
    let (root, cx) = cx.add_window_view(|window, cx| Root::new(None, window, cx));
    root.read_with(cx, |root, _| {
        assert!(root.gallery.is_none());
        assert!(root.problem.is_none());
    });
    let missing = std::env::temp_dir().join("abacus-desktop-test-missing-library");
    let (root, cx) = cx.add_window_view(|window, cx| Root::new(Some(catalog::load(&missing, None)), window, cx));
    root.read_with(cx, |root, _| assert!(root.problem.as_ref().is_some_and(|problem| problem.contains("isn't there"))));
}

#[gpui::test]
fn a_library_opens_in_the_gallery(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta", "Gamma"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.read_with(cx, |gallery, _| assert_eq!(gallery.shown.len(), 3));
    cx.simulate_keystrokes("ctrl-a");
    gallery.read_with(cx, |gallery, _| assert_eq!(gallery.selection.len(), 3));
    cx.simulate_keystrokes("escape");
    gallery.read_with(cx, |gallery, _| assert!(gallery.selection.is_empty()));
}
