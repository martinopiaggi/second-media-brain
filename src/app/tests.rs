//! The app driven through GPUI's headless test platform: windows without a screen, clicks and keys simulated.

use gpui::{ClipboardEntry, ClipboardItem, TestAppContext, VisualTestContext};
use second_media_brain::catalog;
use second_media_brain_core::{Item, Library, Millis};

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
    let missing = std::env::temp_dir().join("second-media-brain-test-missing-library");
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

fn png() -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(6, 4, image::Rgba([200, 30, 30, 255]))
        .write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes))
        .unwrap();
    bytes
}

fn names(gallery: &gpui::Entity<Gallery>, cx: &mut VisualTestContext) -> Vec<String> {
    gallery.read_with(cx, |gallery, _| gallery.tiles.iter().map(|tile| tile.name.clone()).collect())
}

#[gpui::test]
fn pasting_imports_files_and_pictures_and_says_when_there_is_nothing(cx: &mut TestAppContext) {
    let dir = library(&["Alpha"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);

    cx.write_to_clipboard(ClipboardItem::new_string("just words".into()));
    cx.simulate_keystrokes("ctrl-v");
    gallery.read_with(cx, |gallery, _| assert_eq!(gallery.status.as_ref(), "No links in what was pasted"));

    let picture = gpui::Image::from_bytes(gpui::ImageFormat::Png, png());
    cx.write_to_clipboard(ClipboardItem::new_image(&picture));
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    assert!(names(&gallery, cx).contains(&"Pasted image".to_string()));

    let copied = dir.path().join("copied photo.png");
    std::fs::write(&copied, png()).unwrap();
    let paths = gpui::ExternalPaths(vec![copied].into());
    cx.write_to_clipboard(ClipboardItem { entries: vec![ClipboardEntry::ExternalPaths(paths)] });
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    let tiles = gallery.read_with(cx, |gallery, _| gallery.tiles.clone());
    let imported = tiles.iter().find(|tile| tile.name == "copied photo").expect("the file was imported");
    assert_eq!((imported.kind.as_str(), imported.width, imported.height), ("image", Some(6), Some(4)));
    assert_eq!(catalog::load(dir.path(), None).unwrap().tiles.len(), 3, "both are in the library on disk");
}

#[gpui::test]
fn the_appearance_is_worn_and_kept_in_the_library(cx: &mut TestAppContext) {
    use second_media_brain::appearance::{Change, Corners, Scheme};

    let dir = library(&["Alpha"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    assert!(super::theme::is_dark(), "a library without an appearance wears the default, dark");

    cx.update(|window, cx| gallery.update(cx, |gallery, cx| gallery.open_settings(window, cx)));
    cx.update(|window, cx| {
        gallery.update(cx, |gallery, cx| {
            gallery.change_appearance(Change::Scheme(Scheme::Light), window, cx);
            gallery.change_appearance(Change::Corners(Corners::Squared), window, cx);
        })
    });
    assert!(!super::theme::is_dark());
    let stored = second_media_brain::store::Store::open(dir.path()).read_appearance().unwrap().unwrap();
    assert_eq!((stored["scheme"].as_str(), stored["corners"].as_str()), (Some("light"), Some("squared")));

    gallery.read_with(cx, |gallery, _| assert!(gallery.dialog.is_some()));
    cx.simulate_keystrokes("escape");
    gallery.read_with(cx, |gallery, _| assert!(gallery.dialog.is_none(), "Esc closes Settings"));
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "GPUI records where elements are only in builds with debug assertions")]
fn a_narrow_window_folds_the_view_buttons_into_a_menu(cx: &mut TestAppContext) {
    let dir = library(&["Alpha"]);
    let (_root, cx) = open(&dir, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("view-buttons").is_some() && cx.debug_bounds("view-menu").is_none());
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(700.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("view-menu").is_some() && cx.debug_bounds("view-buttons").is_none());
    let menu = cx.debug_bounds("view-menu").unwrap();
    assert!(menu.right() <= gpui::px(960.), "the menu button is inside the window: {menu:?}");
}

#[gpui::test]
fn an_are_na_export_becomes_a_folder_of_items(cx: &mut TestAppContext) {
    use std::io::Write;

    let dir = library(&["Alpha"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    let export = dir.path().join("channel.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&export).unwrap());
    zip.start_file("trips-a1b2c3d4e5.csv", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"ID,Filename,Title,Description,Created At,Updated At,Source\n7,,A page,,,,https://example.com\n")
        .unwrap();
    zip.finish().unwrap();

    let paths = gpui::ExternalPaths(vec![export].into());
    cx.write_to_clipboard(ClipboardItem { entries: vec![ClipboardEntry::ExternalPaths(paths)] });
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    gallery.read_with(cx, |gallery, _| {
        let folder = gallery.folders.iter().find(|folder| folder.name == "trips").expect("the channel's folder");
        let page = gallery.tiles.iter().find(|tile| tile.name == "A page").expect("the block's item");
        assert_eq!((page.kind.as_str(), page.source.as_str()), ("bookmark", "arena"));
        assert_eq!(page.folders, std::slice::from_ref(&folder.id));
        assert_eq!(gallery.status.as_ref(), "Imported 1 item into a new folder");
    });
}

/// Pictures whose files aren't there: a board takes them, and no thumbnail is ever made of them.
fn pictures(names: &[&str]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path());
    for (at, name) in names.iter().enumerate() {
        let picture = Item { kind: "image".into(), width: Some(400), height: Some(300), ..item(name, at as i64 + 1) };
        library.write_item(&format!("picture{at}"), &picture).unwrap();
    }
    root
}

/// Does `run` to the floating board in `window`.
fn with_overlay<R>(
    window: gpui::AnyWindowHandle,
    cx: &mut VisualTestContext,
    run: impl FnOnce(&mut super::overlay::Overlay, &mut gpui::Window, &mut gpui::Context<super::overlay::Overlay>) -> R,
) -> R {
    window
        .update(cx, |view, window, cx| {
            let overlay = view.downcast::<super::overlay::Overlay>().expect("a floating board");
            overlay.update(cx, |overlay, cx| run(overlay, window, cx))
        })
        .expect("the floating board's window is open")
}

#[gpui::test]
fn a_board_floats_in_a_window_of_its_own_and_comes_back(cx: &mut TestAppContext) {
    let dir = pictures(&["One", "Two", "Three"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);

    cx.simulate_keystrokes("ctrl-a shift-b");
    let floating = gallery.read_with(cx, |gallery, _| {
        assert!(!gallery.board_open(), "the board left the gallery's window");
        gallery.floating.clone()
    });
    assert_eq!(floating.len(), 1);
    assert_eq!(cx.windows().len(), 2, "the board has a window of its own");

    let mut board = VisualTestContext::from_window(floating[0], cx);
    board.simulate_keystrokes("[ [");
    let opacity = with_overlay(floating[0], cx, |overlay, _, _| overlay.look().opacity);
    assert!((opacity - 0.8).abs() < 1e-3, "two steps fainter: {opacity}");

    with_overlay(floating[0], cx, |overlay, window, cx| overlay.dock(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "docking closes the floating window");
    gallery.read_with(cx, |gallery, _| assert!(gallery.board_open(), "and brings the board back"));

    cx.simulate_keystrokes("shift-b");
    let floating = gallery.read_with(cx, |gallery, _| gallery.floating.clone());
    assert_eq!(floating.len(), 1, "a closed floating board is forgotten");
    with_overlay(floating[0], cx, |overlay, window, cx| overlay.close(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    gallery.read_with(cx, |gallery, _| {
        assert!(!gallery.board_open());
        assert!((gallery.prefs.float.opacity - 0.8).abs() < 1e-3, "the next floating board looks the same");
    });
}

#[gpui::test]
fn the_gallery_takes_clicks_back_from_a_floating_board(cx: &mut TestAppContext) {
    let dir = pictures(&["One", "Two"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a shift-b");
    let floating = gallery.read_with(cx, |gallery, _| gallery.floating.clone());
    let mut board = VisualTestContext::from_window(floating[0], cx);
    board.simulate_keystrokes("ctrl-shift-t");
    assert!(with_overlay(floating[0], cx, |overlay, _, _| overlay.lets_clicks_through()));
    gallery.read_with(cx, |gallery, _| assert!(gallery.status.contains("Ctrl+Shift+T"), "it says how to undo it"));

    gallery.update(cx, |gallery, cx| gallery.take_clicks_back(cx));
    assert!(!with_overlay(floating[0], cx, |overlay, _, _| overlay.lets_clicks_through()));
    gallery.read_with(cx, |gallery, _| assert_eq!(gallery.status.as_ref(), "The floating board takes clicks again"));
}

#[gpui::test]
fn a_folder_s_floating_board_shows_what_is_dropped_or_pasted_on_it(cx: &mut TestAppContext) {
    let dir = pictures(&["One"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |gallery, cx| gallery.new_folder(None, cx));
    cx.run_until_parked();
    let folder = gallery.read_with(cx, |gallery, _| gallery.folders[0].id.clone());
    gallery.update(cx, |gallery, cx| {
        gallery.add_to_folder(vec!["picture0".into()], &folder, cx);
        gallery.set_view(second_media_brain::query::View::Folder(folder.clone()), cx);
        gallery.float_board(cx);
    });
    cx.run_until_parked();
    let floating = gallery.read_with(cx, |gallery, _| gallery.floating.clone());
    assert_eq!(floating.len(), 1);
    let members = |cx: &mut VisualTestContext| with_overlay(floating[0], cx, |overlay, _, cx| overlay.board_ids(cx));
    assert_eq!(members(cx), ["picture0"]);

    let dropped = dir.path().join("dropped.png");
    image::RgbaImage::from_pixel(4, 3, image::Rgba([9, 9, 9, 255])).save(&dropped).unwrap();
    let paths = gpui::ExternalPaths(vec![dropped].into());
    with_overlay(floating[0], cx, |overlay, _, cx| overlay.drop_files(&paths, cx));
    cx.run_until_parked();
    let after = members(cx);
    assert_eq!(after.len(), 2, "the dropped picture joined the folder and its board: {after:?}");
    gallery.read_with(cx, |gallery, _| {
        let added = gallery.tile(&after[1]).expect("the dropped picture is in the library");
        assert_eq!(added.folders, std::slice::from_ref(&folder));
    });

    let picture = gpui::Image::from_bytes(gpui::ImageFormat::Png, png());
    cx.write_to_clipboard(ClipboardItem::new_image(&picture));
    let mut board = VisualTestContext::from_window(floating[0], cx);
    board.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    assert_eq!(members(cx).len(), 3, "a picture pasted on the board joins it too");
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "GPUI records where elements are only in builds with debug assertions")]
fn the_browser_extension_is_answered_from_the_library_on_screen(cx: &mut TestAppContext) {
    use std::sync::mpsc::sync_channel;

    use second_media_brain::{
        api::{Ask, Destination},
        store::{NewItem, Store},
    };

    let dir = library(&["Alpha"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    let (answer, answered) = sync_channel(1);
    let destination = Destination { id: None, path: "Inbox / Web".into() };
    gallery.update(cx, |gallery, cx| gallery.answer(Ask::Prepare(destination, answer), cx));
    let ready = answered.recv().unwrap().unwrap();
    gallery.read_with(cx, |gallery, _| {
        let web = gallery.folders.iter().find(|folder| folder.name == "Web").expect("the folder named is made");
        let inbox = gallery.folders.iter().find(|folder| folder.name == "Inbox").expect("and the one it is in");
        assert_eq!((ready.folder.as_ref(), web.parent.as_ref()), (Some(&web.id), Some(&inbox.id)));
    });
    let (answer, answered) = sync_channel(1);
    gallery.update(cx, |gallery, cx| gallery.answer(Ask::Library(answer), cx));
    assert_eq!(answered.recv().unwrap().expect("a library is open").folders.len(), 2);

    let saved = NewItem { name: "From Chrome".into(), ..NewItem::default() };
    let tile = Store::open(&ready.root).add(saved, ready.folder.as_deref()).unwrap();
    let elsewhere = Ask::Added { root: dir.path().join("another library"), tiles: vec![tile.clone()] };
    gallery.update(cx, |gallery, cx| gallery.answer(elsewhere, cx));
    gallery.read_with(cx, |gallery, _| assert_eq!(gallery.tiles.len(), 1, "another library's items stay out"));
    gallery.update(cx, |gallery, cx| gallery.answer(Ask::Added { root: ready.root.clone(), tiles: vec![tile] }, cx));
    gallery.read_with(cx, |gallery, _| {
        assert_eq!(gallery.tiles.len(), 2);
        assert_eq!(gallery.status.as_ref(), "Saved \u{201c}From Chrome\u{201d} from the browser");
    });

    gallery.update(cx, |gallery, cx| gallery.open_extension(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("extension-dialog").is_some(), "the dialog shows how to connect the extension");
    cx.simulate_keystrokes("escape");
    gallery.read_with(cx, |gallery, _| assert!(gallery.dialog.is_none(), "Esc closes it"));

    let (empty, cx) = cx.add_window_view(|window, cx| Root::new(None, window, cx));
    let (answer, answered) = sync_channel(1);
    empty.update_in(cx, |root, window, cx| root.answer(Ask::Library(answer), window, cx));
    assert!(answered.recv().is_err(), "without a library, the question goes unanswered");
}
