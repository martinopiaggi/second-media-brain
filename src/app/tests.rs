//! The app driven through GPUI's headless test platform: windows without a screen, clicks and keys simulated.

use gpui::{ClipboardEntry, ClipboardItem, TestAppContext, VisualTestContext};
use second_media_brain::catalog;
use second_media_brain_core::{Item, Library, Millis};

use super::{Gallery, Root};

mod history;
mod release_review;
mod session;

fn item(name: &str, created: i64) -> Item {
    Item {
        id: format!("item{}", created - 1),
        name: name.into(),
        kind: "bookmark".into(),
        file: format!("{name} {created}.jpg"),
        compact: false,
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

pub(super) fn color_pictures(colors: &[(&str, [u8; 3])]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path());
    let folder = root.path().join("files");
    std::fs::create_dir_all(&folder).unwrap();
    for (at, &(name, rgb)) in colors.iter().enumerate() {
        let file = format!("{name}.png");
        image::RgbImage::from_pixel(40, 30, image::Rgb(rgb)).save(folder.join(&file)).unwrap();
        let picture = Item {
            file,
            kind: "image".into(),
            source: "upload".into(),
            width: Some(40),
            height: Some(30),
            ..item(name, at as i64 + 1)
        };
        library.create_item(&picture).unwrap();
    }
    root
}

/// The originals aren't needed in these gallery tests.
fn library(names: &[&str]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path());
    for (at, name) in names.iter().enumerate() {
        library.create_item(&item(name, at as i64 + 1)).unwrap();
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

fn tick_metadata(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(450));
    cx.run_until_parked();
}

#[gpui::test]
fn external_changes_refresh_search_without_losing_selection(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    let library = Library::open(dir.path());
    gallery.update(cx, |g, cx| {
        g.set_search("lighting".into(), cx);
        g.select_only("item0", cx);
    });
    tick_metadata(cx);
    let mut record = library.read_item("Alpha 1.jpg").unwrap();
    record.tags.push("lighting".into());
    library.update_item(&record).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        tick_metadata(cx);
        if gallery.read_with(cx, |g, _| g.shown.len() == 1) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "native metadata watcher missed an atomic edit");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    gallery.read_with(cx, |g, _| {
        assert_eq!(g.single().unwrap().tags, ["lighting"]);
        assert_eq!(g.query.text, "lighting");
    });
    library.remove_item(&record.file).unwrap();
    library.create_item(&item("New", 3)).unwrap();
    cx.simulate_keystrokes("ctrl-r");
    tick_metadata(cx);
    gallery.read_with(cx, |g, _| {
        assert!(g.selection.is_empty());
        assert!(g.tile("item0").is_none());
        assert_eq!(g.tile("item2").unwrap().name, "New");
        assert_eq!(g.query.text, "lighting");
    });
}

#[gpui::test]
fn external_notes_survive_deselection_by_reload_or_delete(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta"]);
    let library = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    for (file, external_trash) in [("Alpha 1.jpg", true), ("Beta 2.jpg", false)] {
        let mut item = library.read_item(file).unwrap();
        gallery.update(cx, |g, cx| g.select_only(&item.id, cx));
        cx.run_until_parked();
        item.name = "Remote title".into();
        item.notes = Some("Remote text".into());
        item.trashed = external_trash.then_some(Millis(456));
        library.update_item(&item).unwrap();
        if external_trash {
            cx.simulate_keystrokes("ctrl-r");
            tick_metadata(cx);
        } else {
            cx.simulate_keystrokes("delete");
            cx.run_until_parked();
        }
        let saved = library.read_item(file).unwrap();
        assert_eq!(saved.name, item.name);
        assert_eq!(saved.notes, item.notes);
        assert!(saved.trashed.is_some());
        assert!(library.conflicts().unwrap().is_empty());
    }
}

#[gpui::test]
fn empty_trash_only_deletes_the_confirmed_set(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta"]);
    let library = Library::open(dir.path());
    let trash = |file| {
        let mut item = library.read_item(file).unwrap();
        item.trashed = Some(Millis(456));
        library.update_item(&item).unwrap();
    };
    trash("Alpha 1.jpg");
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| g.ask_empty_trash(cx));
    trash("Beta 2.jpg");
    gallery.update(cx, |g, cx| g.reload_metadata(cx));
    tick_metadata(cx);
    gallery.read_with(cx, |g, _| assert_eq!(g.stats.trash, 2));
    cx.simulate_keystrokes("enter");
    assert_eq!(library.items().unwrap(), ["Beta 2.jpg"]);
}

#[gpui::test]
fn reload_retains_the_last_good_catalog_and_recovers(cx: &mut TestAppContext) {
    let dir = library(&["Alpha"]);
    let library = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    let path = dir.path().join("metadata/items/Alpha 1.jpg.json");
    std::fs::write(&path, "{").unwrap();
    cx.simulate_keystrokes("ctrl-r");
    tick_metadata(cx);
    assert_eq!(names(&gallery, cx), ["Alpha"]);
    gallery.read_with(cx, |g, _| assert!(g.status.contains("Couldn't reload metadata")));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "{");
    library.update_item(&Item { name: "Edited".into(), ..item("Alpha", 1) }).unwrap();
    cx.simulate_keystrokes("ctrl-r");
    tick_metadata(cx);
    assert_eq!(names(&gallery, cx), ["Edited"]);
}

#[gpui::test]
fn reload_follows_folder_membership_and_open_layouts(cx: &mut TestAppContext) {
    use second_media_brain::{query::View, store::Store};
    let dir = pictures(&["Alpha", "Beta"]);
    let store = Store::open(dir.path());
    let folder = store.create_folder("Lighting", None).unwrap();
    let library = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| {
        g.set_view(View::Folder(folder.id.clone()), cx);
        g.toggle_board(cx);
    });
    let mut saved = board_snapshot(&gallery, cx);
    saved.mode = "grid".into();
    library.write_board("Lighting", &saved).unwrap();
    let mut record = library.read_item("Alpha 1.jpg").unwrap();
    record.folders.push(folder.id);
    library.update_item(&record).unwrap();
    cx.simulate_keystrokes("ctrl-r");
    tick_metadata(cx);
    gallery.read_with(cx, |g, cx| {
        let board = g.board.as_ref().unwrap().read(cx);
        assert_eq!(board.ids(), ["picture0"]);
        assert_eq!(board.mode(), super::board::Mode::Grid);
    });
    cx.simulate_keystrokes("escape");
    assert_eq!(library.read_board("Lighting").unwrap(), saved);
}

#[gpui::test]
fn export_captures_the_board_selection_not_the_folder_or_later_clicks(cx: &mut TestAppContext) {
    let dir = color_pictures(&[("Red", [255, 0, 0]), ("Blue", [0, 0, 255]), ("Private", [0, 255, 0])]);
    let out = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    let mut red = library.read_item("Red.png").unwrap();
    red.notes = Some("a private note".into());
    red.url = Some("https://example.org/private".into());
    red.extra.insert("hidden".into(), true.into());
    library.update_item(&red).unwrap();
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a b");
    gallery.update(cx, |g, cx| g.set_selection(["item0".into(), "item1".into()].into(), cx));
    cx.simulate_keystrokes("ctrl-e");
    assert!(cx.did_prompt_for_paths());
    gallery.update(cx, |g, cx| g.select_only("item2", cx));
    cx.simulate_path_prompt_response(|_| Some(vec![out.path().to_owned()]));
    cx.run_until_parked();
    let path = std::fs::read_dir(out.path()).unwrap().next().unwrap().unwrap().path();
    let text = std::fs::read_to_string(path.join("manifest.json")).unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(manifest["context"], "board");
    assert!(manifest.get("labels").is_none());
    assert_eq!(manifest["items"].as_array().unwrap().len(), 2);
    for key in ["item2", "Private", "private", "hidden", "Red.png", "url", "notes", "\"path\""] {
        assert!(!text.contains(key), "leaked {key}");
    }
    let first = &manifest["items"][0];
    assert_eq!(first["number"], 1);
    assert_eq!(first["id"], "item1");
    assert!(first["spot"]["w"].as_f64().unwrap() > 0.);
    assert_eq!(first["preview"], true);
    let picture = image::open(path.join(first["sheet"].as_str().unwrap())).unwrap().into_rgb8();
    assert!(picture.get_pixel(picture.width() / 4, 168)[2] > 240);
    assert!(picture.get_pixel(3 * picture.width() / 4, 168)[0] > 240);
    assert_eq!(library.read_item("Red.png").unwrap(), red);
    assert!(library.boards().unwrap().is_empty());
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn export_options_are_independent_and_persist_across_reopens(cx: &mut TestAppContext) {
    let dir = color_pictures(&[("Red 夜", [255, 0, 0]), ("Missing", [0, 0, 255])]);
    let missing = dir.path().join("files/Missing.png");
    std::fs::remove_file(&missing).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("files/Red 夜.png"), missing).unwrap();
    for (toggle, include, names) in [
        (None, false, false),
        (Some("export-include-paths"), true, false),
        (Some("export-use-names"), true, true),
        (None, true, true),
        (Some("export-include-paths"), false, true),
        (Some("export-use-names"), false, false),
    ] {
        let (root, cx) = open(&dir, cx);
        let gallery = gallery(&root, cx);
        if let Some(selector) = toggle {
            gallery.update_in(cx, |g, window, cx| g.open_settings(window, cx));
            cx.run_until_parked();
            click_on(cx, selector);
            cx.simulate_keystrokes("escape");
        }
        let prefs = super::Prefs::load();
        assert_eq!(prefs.include_export_paths, include);
        assert_eq!(prefs.use_export_names, names);
        let out = tempfile::tempdir().unwrap();
        cx.simulate_keystrokes("ctrl-a ctrl-e");
        assert!(cx.did_prompt_for_paths());
        gallery.read_with(cx, |g, _| assert!(g.confirmation().is_none()));
        cx.simulate_path_prompt_response(|_| Some(vec![out.path().to_owned()]));
        cx.run_until_parked();
        let folder = std::fs::read_dir(out.path()).unwrap().next().unwrap().unwrap().path();
        let text = std::fs::read_to_string(folder.join("manifest.json")).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(manifest["labels"].as_str(), names.then_some("name"));
        let items = manifest["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let missing = items.iter().find(|item| item["name"] == "Missing").unwrap();
        assert_eq!(missing["preview"], false);
        assert!(missing.get("path").is_none());
        let red = items.iter().find(|item| item["name"] == "Red 夜").unwrap();
        if include {
            let path = std::path::Path::new(red["path"].as_str().unwrap());
            assert!(path.is_absolute());
            assert_eq!(path.canonicalize().unwrap(), dir.path().join("files/Red 夜.png").canonicalize().unwrap());
            #[cfg(windows)]
            assert!(!path.to_str().unwrap().starts_with(r"\\?\"));
        } else {
            assert!(red.get("path").is_none());
            assert!(!text.contains("Red 夜.png"));
        }
    }
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn named_sheets_print_display_names_and_keep_manifest_numbers(cx: &mut TestAppContext) {
    let dir = color_pictures(&[
        ("Blank", [0, 255, 0]),
        ("First", [255, 0, 0]),
        ("Second", [255, 0, 0]),
        ("Third", [0, 0, 255]),
    ]);
    let library = Library::open(dir.path());
    let title = "Café du matin";
    let long = "DéjàVu".repeat(20);
    let blank = " \u{a0}";
    for (file, name) in
        [("Blank.png", blank), ("First.png", title), ("Second.png", title), ("Third.png", long.as_str())]
    {
        let mut item = library.read_item(file).unwrap();
        item.name = name.to_string();
        library.update_item(&item).unwrap();
    }
    let out = tempfile::tempdir().unwrap();
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update_in(cx, |g, window, cx| g.open_settings(window, cx));
    cx.run_until_parked();
    click_on(cx, "export-use-names");
    assert!(super::Prefs::load().use_export_names);
    assert!(!super::Prefs::load().include_export_paths);
    cx.simulate_keystrokes("escape ctrl-a ctrl-e");
    cx.simulate_path_prompt_response(|_| Some(vec![out.path().to_owned()]));
    cx.run_until_parked();
    let folder = std::fs::read_dir(out.path()).unwrap().next().unwrap().unwrap().path();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["labels"], "name");
    for (index, name) in [long.as_str(), title, title, blank].into_iter().enumerate() {
        let item = &manifest["items"][index];
        assert_eq!(item["number"], index + 1);
        assert_eq!(item["name"], name);
        assert!(item.get("path").is_none());
    }
    let sheet = image::open(folder.join("sheet-001.jpg")).unwrap().into_rgb8();
    let caption = |slot: u32| image::imageops::crop_imm(&sheet, slot * 336 + 8, 328, 320, 40).to_image();
    assert_eq!(caption(1), caption(2), "same title, different file names and numbers");
    let text_width = |slot, rows: std::ops::Range<u32>| {
        let label = caption(slot);
        (0..label.width()).filter(|&x| rows.clone().any(|y| label.get_pixel(x, y)[0] > 128)).count()
    };
    assert!(text_width(1, 0..40) > 40, "expected a name, not a digit");
    assert!(text_width(0, 0..20) > 100 && text_width(0, 20..40) > 100, "expected two lines of text");
    assert!((1..=15).contains(&text_width(3, 0..40)), "blank names fall back to a number");
}

#[gpui::test]
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn export_uses_a_real_video_frame_and_marks_unavailable_videos(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    std::fs::create_dir_all(library.files_dir()).unwrap();
    let clip = include_bytes!("../../tests/fixtures/red.mp4");
    for (index, name) in ["Red clip", "Broken", "Missing"].into_iter().enumerate() {
        let file = format!("{name}.mp4");
        let path = library.media_path(&file).unwrap();
        match name {
            "Red clip" => std::fs::write(path, clip).unwrap(),
            "Broken" => std::fs::write(path, &clip[..32]).unwrap(),
            _ => {}
        }
        library.create_item(&Item { file, kind: "video".into(), ..item(name, index as i64 + 1) }).unwrap();
    }
    let out = tempfile::tempdir().unwrap();
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a ctrl-e");
    cx.simulate_path_prompt_response(|_| Some(vec![out.path().to_owned()]));
    cx.run_until_parked();
    let folder = std::fs::read_dir(out.path()).unwrap().next().unwrap().unwrap().path();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).unwrap()).unwrap();
    let items = manifest["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    for (slot, item) in items.iter().enumerate() {
        assert_eq!(item["number"], slot + 1);
        assert!(item.get("path").is_none());
        assert_eq!(item["preview"], item["name"] == "Red clip", "{item}");
        if item["preview"] == true {
            let sheet = image::open(folder.join(item["sheet"].as_str().unwrap())).unwrap().into_rgb8();
            let x = slot as u32 * 336 + 168;
            let [r, g, b] = sheet.get_pixel(x, 168).0;
            assert!(r > 225 && g < 30 && b < 30, "expected a red video frame, got {r}, {g}, {b}");
            assert!(sheet.get_pixel(x, 48)[0] < 80, "the wide frame should be letterboxed");
        }
    }
    gallery.read_with(cx, |g, _| assert!(g.status.contains("2 unavailable")));
}

#[gpui::test]
fn export_rejects_library_destinations_and_newly_trashed_items(cx: &mut TestAppContext) {
    let dir = color_pictures(&[("Red", [255, 0, 0])]);
    let out = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a ctrl-e");
    cx.simulate_path_prompt_response(|_| Some(vec![dir.path().join("files")]));
    cx.run_until_parked();
    gallery.read_with(cx, |g, _| assert!(g.status.contains("outside the library")));
    assert_eq!(std::fs::read_dir(dir.path().join("files")).unwrap().count(), 1);
    cx.simulate_keystrokes("ctrl-e");
    let mut red = library.read_item("Red.png").unwrap();
    red.trashed = Some(Millis(456));
    library.update_item(&red).unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![out.path().to_owned()]));
    cx.run_until_parked();
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    gallery.read_with(cx, |g, _| assert!(g.status.contains("selection changed")));
}

#[gpui::test]
fn paginated_sheets_keep_numbers_when_originals_are_missing(cx: &mut TestAppContext) {
    let dir = pictures(&["Unsynced"; 17]);
    let out = tempfile::tempdir().unwrap();
    let (_root, cx) = open(&dir, cx);
    cx.simulate_keystrokes("ctrl-a ctrl-e");
    cx.simulate_path_prompt_response(|_| Some(vec![out.path().to_owned()]));
    cx.run_until_parked();
    let path = std::fs::read_dir(out.path()).unwrap().next().unwrap().unwrap().path();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path.join("manifest.json")).unwrap()).unwrap();
    let last = &manifest["items"][16];
    assert_eq!(last["number"], 17);
    assert_eq!(last["preview"], false);
    assert_eq!(last["sheet"], "sheet-002.jpg");
    for name in ["sheet-001.jpg", "sheet-002.jpg"] {
        let sheet = image::open(path.join(name)).unwrap().into_rgb8();
        assert!(sheet.rows().skip(328).take(32).flatten().any(|pixel| pixel[0] > 225));
    }
}

#[gpui::test]
fn delete_keeps_the_grid_slot_until_the_view_is_empty(cx: &mut TestAppContext) {
    let dir = library(&["Photo A", "Photo B", "Hidden", "Photo C", "Photo D"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    let ids = gallery.update(cx, |gallery, cx| {
        gallery.set_search("Photo".into(), cx);
        assert_eq!(gallery.shown.len(), 4);
        let ids: Vec<_> = (0..4).map(|place| gallery.shown_tile(place).id.clone()).collect();
        gallery.select_only(&ids[1], cx);
        ids
    });
    for next in [2, 3, 0] {
        cx.simulate_keystrokes("delete");
        gallery.read_with(cx, |gallery, _| {
            assert_eq!(gallery.single().unwrap().id, ids[next]);
            assert_eq!(gallery.anchor.as_ref(), Some(&ids[next]));
        });
    }
    cx.simulate_keystrokes("delete");
    gallery.read_with(cx, |gallery, _| {
        assert!(gallery.shown.is_empty());
        assert!(gallery.selection.is_empty());
        assert!(gallery.anchor.is_none());
    });
}

#[gpui::test]
fn deleting_a_range_and_confirming_permanent_deletion_keep_the_first_slot(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta", "Gamma", "Delta"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |gallery, cx| {
        let ids = (1..=2).map(|place| gallery.shown_tile(place).id.clone()).collect();
        gallery.set_selection(ids, cx);
    });
    cx.simulate_keystrokes("delete");
    let next = gallery.update(cx, |gallery, cx| {
        assert_eq!(gallery.single().unwrap().id, gallery.shown_tile(1).id);
        gallery.set_view(super::View::Trash, cx);
        let first = gallery.shown_tile(0).id.clone();
        gallery.select_only(&first, cx);
        gallery.shown_tile(1).id.clone()
    });
    cx.simulate_keystrokes("delete escape");
    gallery.read_with(cx, |gallery, _| assert_eq!(gallery.single().unwrap().id, gallery.shown_tile(0).id));
    cx.simulate_keystrokes("delete enter");
    gallery.read_with(cx, |gallery, _| {
        assert_eq!(gallery.shown.len(), 1);
        assert_eq!(gallery.single().unwrap().id, next);
    });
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
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    gallery.read_with(cx, |gallery, _| assert_eq!(gallery.status.as_ref(), "Already in the library"));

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
fn pasting_an_image_updates_the_active_colour_filter(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = color_pictures(&[("Blue", [0, 0, 255])]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    let picture = gpui::Image::from_bytes(gpui::ImageFormat::Png, png());
    cx.write_to_clipboard(ClipboardItem::new_image(&picture));
    gallery.update(cx, |gallery, cx| {
        gallery.set_color(Some([200, 30, 30]), cx);
        gallery.paste(cx);
    });
    cx.run_until_parked();
    gallery.read_with(cx, |gallery, _| {
        assert_eq!(gallery.shown.len(), 1);
        assert_eq!(gallery.shown_tile(0).name, "Pasted image");
    });
}

#[gpui::test]
fn switching_libraries_during_import_keeps_the_results_in_the_original_library(cx: &mut TestAppContext) {
    let first = library(&["First"]);
    let second = library(&["Second"]);
    let (root, cx) = open(&first, cx);
    let gallery = gallery(&root, cx);
    let path = first.path().join("photo.png");
    std::fs::write(&path, png()).unwrap();
    gallery.update_in(cx, |gallery, window, cx| {
        gallery.import(vec![path], cx);
        gallery.switch_library(catalog::load(second.path(), None).unwrap(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(names(&gallery, cx), ["Second"]);
    assert_eq!(catalog::load(first.path(), None).unwrap().tiles.len(), 2);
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

fn click_on(cx: &mut VisualTestContext, selector: &'static str) {
    let point = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}")).center();
    cx.simulate_click(point, gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn frost_is_local_and_oled_overrides_it(cx: &mut TestAppContext) {
    use second_media_brain::appearance::Change;

    let dir = library(&["Alpha"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update_in(cx, |g, window, cx| g.open_settings(window, cx));
    cx.run_until_parked();
    let before = gallery.read_with(cx, |g, _| g.frosted());
    click_on(cx, "frosted");
    gallery.read_with(cx, |g, _| assert_eq!(g.frosted(), !before));
    if before {
        click_on(cx, "frosted");
    }
    gallery.update_in(cx, |g, window, cx| {
        g.change_appearance(Change::Oled(true), window, cx);
        assert!(g.prefs.frosted && !g.frosted());
        g.change_appearance(Change::Oled(false), window, cx);
        assert!(g.frosted());
        assert!(g.store.read_appearance().unwrap().unwrap().get("frosted").is_none());
    });
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn panes_reflow_without_changing_the_double_click_target(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, px, size};
    let dir = library(&["A", "B", "C", "D", "E", "F", "G", "H"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_resize(size(px(960.), px(560.)));
    cx.run_until_parked();
    let grid = cx.debug_bounds("gallery-grid").unwrap();
    // At this width the inspector will open over the last column of tiles.
    let target = cx.debug_bounds("tile-3").unwrap().center();
    let id = gallery.read_with(cx, |g, _| g.shown_tile(3).id.clone());
    cx.simulate_click(target, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("gallery-grid").unwrap().right() < target.x);
    cx.simulate_event(MouseDownEvent {
        position: target,
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    gallery.read_with(cx, |g, cx| assert_eq!(g.viewer.as_ref().unwrap().read(cx).id(), id));
    click_on(cx, "viewer-next");
    gallery.read_with(cx, |g, cx| assert_eq!(g.viewer.as_ref().unwrap().read(cx).id(), g.shown_tile(4).id));
    cx.simulate_keystrokes("escape i ctrl-b");
    cx.run_until_parked();
    let wide = cx.debug_bounds("gallery-grid").unwrap();
    assert!(wide.size.width > grid.size.width);
    click_on(cx, "tile-0");
    gallery.read_with(cx, |g, _| assert_eq!(g.single().unwrap().id, g.shown_tile(0).id));
    click_on(cx, "toggle-sidebar");
    click_on(cx, "toggle-details");
    gallery.read_with(cx, |g, _| assert!(g.inspector_open()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("gallery-grid").unwrap(), grid);
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn search_clear_and_empty_state_recovery(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("alpha");
    cx.run_until_parked();
    gallery.read_with(cx, |g, _| assert_eq!(g.shown.len(), 1));
    click_on(cx, "clear-search");
    gallery.read_with(cx, |g, _| assert_eq!(g.shown.len(), 2));
    cx.simulate_input("missing");
    gallery.update(cx, |g, cx| g.set_query(|q| q.min_rating = 5, cx));
    cx.run_until_parked();
    click_on(cx, "empty-action");
    gallery.read_with(cx, |g, _| {
        assert_eq!(g.shown.len(), 2);
        assert!(!g.query.is_filtered());
    });
    assert!(cx.debug_bounds("clear-search").is_none());
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn regex_toggle_preserves_input_and_reports_unfinished_patterns(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta", "Alpha beta"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("^alpha$");
    gallery.read_with(cx, |g, _| assert!(g.shown.is_empty(), "ordinary search is literal"));
    click_on(cx, "regex-toggle");
    gallery.read_with(cx, |g, _| {
        assert!(g.query.regex);
        assert_eq!(g.query.text, "^alpha$");
        assert_eq!(g.shown.len(), 1);
    });
    cx.simulate_input("[");
    cx.run_until_parked();
    gallery.read_with(cx, |g, _| assert!(g.search_error.is_some() && g.shown.is_empty()));
    cx.simulate_keystrokes("backspace");
    gallery.read_with(cx, |g, _| assert!(g.search_error.is_none() && g.shown.len() == 1));
    cx.simulate_keystrokes("alt-r");
    gallery.read_with(cx, |g, _| assert!(!g.query.regex && g.shown.is_empty()));
    click_on(cx, "clear-search");
    gallery.read_with(cx, |g, _| assert_eq!(g.shown.len(), 3));
}

/// Pictures whose files aren't there: a board takes them, and no thumbnail is ever made of them.
fn pictures(names: &[&str]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path());
    for (at, name) in names.iter().enumerate() {
        let picture = Item {
            id: format!("picture{at}"),
            kind: "image".into(),
            width: Some(400),
            height: Some(300),
            ..item(name, at as i64 + 1)
        };
        library.create_item(&picture).unwrap();
    }
    root
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn shortcuts_filter_keys_and_actions_without_searching_the_library(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("shift-/");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shortcut-search").is_some());
    let position = cx.debug_bounds("gallery-grid").unwrap().center();
    cx.simulate_event(gpui::PinchEvent { position, delta: 0.5, ..Default::default() });
    gallery.read_with(cx, |g, _| assert_eq!(g.prefs.tile, super::prefs::DEFAULT_TILE));
    cx.simulate_input("sIDebar");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shortcut-Ctrl+B").is_some());
    assert!(cx.debug_bounds("shortcut-Ctrl+O").is_none());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Ctrl+O");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shortcut-Ctrl+O").is_some());
    assert!(cx.debug_bounds("shortcut-Ctrl+B").is_none());
    cx.simulate_input("xyz");
    cx.run_until_parked();
    assert!(cx.debug_bounds("no-shortcuts").is_some());
    click_on(cx, "clear-search");
    assert!(cx.debug_bounds("shortcut-Ctrl+B").is_some());
    assert!(cx.debug_bounds("shortcut-Ctrl+O").is_some());
    cx.simulate_keystrokes("escape ctrl-a");
    gallery.read_with(cx, |g, _| {
        assert!(g.dialog.is_none());
        assert!(g.query.text.is_empty());
        assert_eq!(g.selection.len(), 2);
    });
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn all_gallery_layouts_zoom_with_keys_wheel_and_pinch(cx: &mut TestAppContext) {
    use gpui::{Modifiers, PinchEvent, ScrollDelta, ScrollEvent, point, px, size};

    let dir = pictures(&["One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    for layout in super::Layout::ALL {
        gallery.update(cx, |g, cx| g.set_layout(layout, cx));
        cx.run_until_parked();
        let tile = cx.debug_bounds("tile-0").unwrap();
        let wheel = |modifiers| ScrollEvent {
            position: tile.center(),
            delta: ScrollDelta::Lines(point(0., 3.)),
            modifiers,
            ..Default::default()
        };
        cx.simulate_event(wheel(Modifiers::none()));
        assert_eq!(cx.debug_bounds("tile-0").unwrap(), tile);
        cx.simulate_event(wheel(Modifiers::control()));
        let enlarged = cx.debug_bounds("tile-0").unwrap().size;
        assert!(enlarged.width > tile.size.width, "{layout:?}");
        cx.simulate_keystrokes("ctrl--");
        assert_eq!(cx.debug_bounds("tile-0").unwrap().size, tile.size);
        cx.simulate_keystrokes("ctrl-=");
        assert_eq!(cx.debug_bounds("tile-0").unwrap().size, enlarged);
        cx.simulate_keystrokes("ctrl-0");
        assert_eq!(cx.debug_bounds("tile-0").unwrap().size, tile.size);
        cx.simulate_event(PinchEvent { position: tile.center(), delta: -0.3, ..Default::default() });
        assert!(cx.debug_bounds("tile-0").unwrap().size.width < tile.size.width);
        cx.simulate_keystrokes("ctrl-0");
        assert_eq!(cx.debug_bounds("tile-0").unwrap().size, tile.size);
    }
}

#[gpui::test]
fn gallery_zoom_is_saved_after_the_gesture_settles(cx: &mut TestAppContext) {
    let dir = pictures(&["One", "Two"]);
    let size = {
        let (root, cx) = open(&dir, cx);
        cx.simulate_keystrokes("ctrl-= ctrl-=");
        let size = gallery(&root, cx).read_with(cx, |g, _| g.prefs.tile);
        assert!(size > super::prefs::DEFAULT_TILE);
        cx.executor().advance_clock(std::time::Duration::from_millis(250));
        cx.run_until_parked();
        size
    };
    let (root, cx) = open(&dir, cx);
    gallery(&root, cx).read_with(cx, |g, _| assert_eq!(g.prefs.tile, size));
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn star_strength_updates_waterfalls_live_and_only_saves_device_preferences(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left, point, px, size};

    let dir = pictures(&["One", "Two", "Three", "Four", "Five", "Six"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.run_until_parked();
    click_on(cx, "tile-0");
    cx.simulate_keystrokes("5");
    let library = Library::open(dir.path());
    let saved = library.read_item("Six 6.jpg").unwrap();
    assert_eq!(saved.rating, 5);
    let full = cx.debug_bounds("tile-0").unwrap().size.width;
    let normal = cx.debug_bounds("tile-1").unwrap().size.width;
    gallery.update_in(cx, |g, window, cx| g.open_settings(window, cx));
    cx.run_until_parked();
    let slider = cx.debug_bounds("rating-slider").unwrap();
    let at = slider.center();
    cx.simulate_mouse_down(point(slider.right() - px(2.), at.y), Left, Modifiers::none());
    cx.simulate_mouse_move(at, Left, Modifiers::none());
    cx.run_until_parked();
    let halfway = cx.debug_bounds("tile-0").unwrap().size.width;
    assert!(normal < halfway && halfway < full);
    cx.simulate_mouse_up(at, Left, Modifiers::none());
    assert_eq!(super::Prefs::load().waterfall_strength(), 50);
    click_on(cx, "size-by-rating");
    assert_eq!(cx.debug_bounds("tile-0").unwrap().size.width, normal);
    assert_eq!(super::Prefs::load().waterfall_strength(), 0);
    click_on(cx, "size-by-rating");
    assert_eq!(cx.debug_bounds("tile-0").unwrap().size.width, halfway);
    cx.simulate_keystrokes("escape ctrl-a b");
    cx.run_until_parked();
    let width = |cx: &mut VisualTestContext, id| cx.debug_bounds(id).unwrap().size.width;
    assert!(width(cx, "board-item-0") > width(cx, "board-item-1"));
    gallery.update_in(cx, |g, window, cx| g.open_settings(window, cx));
    cx.run_until_parked();
    cx.simulate_click(point(slider.left() + px(1.), at.y), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(width(cx, "board-item-0"), width(cx, "board-item-1"));
    assert!(board_snapshot(&gallery, cx).spots.is_empty());
    assert_eq!(library.read_item("Six 6.jpg").unwrap(), saved);
    assert_eq!(super::Prefs::load().waterfall_strength(), 0);
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn waterfall_resizes_when_stars_change_and_resets_when_cleared(cx: &mut TestAppContext) {
    use gpui::{px, size};

    let dir = pictures(&["One", "Two", "Three", "Four"]);
    let (root, cx) = open(&dir, cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.run_until_parked();
    click_on(cx, "tile-0");
    let normal = cx.debug_bounds("tile-0").unwrap().size;
    let [one, two, three, four, five, cleared] = ["1", "2", "3", "4", "5", "0"].map(|key| {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("tile-1").unwrap().size, normal);
        cx.debug_bounds("tile-0").unwrap().size
    });
    assert_eq!(three, normal);
    assert_eq!(cleared, normal);
    assert!([one, two, three, four, five].windows(2).all(|s| s[0].width < s[1].width && s[0].height < s[1].height));
    assert!(five.width > normal.width * 2. && five.height > normal.height * 2.);

    cx.simulate_keystrokes("ctrl-a b");
    cx.run_until_parked();
    click_on(cx, "board-item-0");
    cx.simulate_keystrokes("5");
    cx.run_until_parked();
    assert!(cx.debug_bounds("board-item-0").unwrap().size.width > cx.debug_bounds("board-item-1").unwrap().size.width);
    assert!(board_snapshot(&gallery(&root, cx), cx).spots.is_empty());
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn waterfall_rebuilds_from_the_rating_without_storing_display_sizes(cx: &mut TestAppContext) {
    let dir = pictures(&["One", "Two"]);
    let library = Library::open(dir.path());
    let mut expected = library.read_item("Two 2.jpg").unwrap();
    {
        let (_root, cx) = open(&dir, cx);
        cx.run_until_parked();
        click_on(cx, "tile-0");
        cx.simulate_keystrokes("5");
        cx.run_until_parked();
    }
    let saved = library.read_item(&expected.file).unwrap();
    expected.rating = 5;
    expected.updated = saved.updated;
    assert_eq!(saved, expected);

    let (_root, cx) = open(&dir, cx);
    cx.run_until_parked();
    let regular = cx.debug_bounds("tile-1").unwrap().size;
    assert!(cx.debug_bounds("tile-0").unwrap().size.width > regular.width * 2.);
    click_on(cx, "tile-0");
    cx.simulate_keystrokes("5");
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("tile-0").unwrap().size, cx.debug_bounds("tile-1").unwrap().size);
    assert_eq!(library.read_item(&expected.file).unwrap().rating, 0);
}

fn board_snapshot(gallery: &gpui::Entity<Gallery>, cx: &mut VisualTestContext) -> second_media_brain_core::Board {
    gallery.read_with(cx, |g, cx| g.board.as_ref().unwrap().read(cx).snapshot())
}

fn drag_on_board(
    cx: &mut VisualTestContext,
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
    button: gpui::MouseButton,
    modifiers: gpui::Modifiers,
) {
    cx.simulate_mouse_down(from, button, modifiers);
    cx.simulate_mouse_move(to, button, modifiers);
    cx.simulate_mouse_up(to, button, modifiers);
    cx.run_until_parked();
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn wobbly_windows_can_be_disabled_live_and_never_change_the_layout(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left, point, px};

    let dir = pictures(&["One", "Two"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a b");
    cx.run_until_parked();
    let at = cx.debug_bounds("board-item-0").unwrap().center();
    let to = at + point(px(34.), px(12.));
    let before = board_snapshot(&gallery, cx);
    for enabled in [true, false] {
        cx.simulate_mouse_down(at, Left, Modifiers::none());
        cx.simulate_mouse_move(to, Left, Modifiers::none());
        gallery.read_with(cx, |g, cx| {
            assert_eq!(g.prefs.wobbly_windows, enabled);
            assert_eq!(g.board.as_ref().unwrap().read(cx).is_wobbling(), enabled);
        });
        assert_eq!(board_snapshot(&gallery, cx), before);
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_up(to, Left, Modifiers::none());
        assert_eq!(board_snapshot(&gallery, cx), before);
        gallery.update_in(cx, |g, window, cx| g.open_settings(window, cx));
        cx.run_until_parked();
        click_on(cx, "wobbly-windows");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn board_pan_is_not_a_context_click_or_an_image_move(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};

    let dir = pictures(&["One", "Two", "Three"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a b");
    cx.run_until_parked();
    click_on(cx, "board-item-0");
    let selection = gallery.read_with(cx, |g, _| g.selection.clone());
    let image = cx.debug_bounds("board-item-1").unwrap().center();
    let delta = point(px(43.), px(-31.));
    let before = board_snapshot(&gallery, cx);
    cx.simulate_mouse_down(image, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_move(image + delta, MouseButton::Right, Modifiers::none());
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(image + delta, MouseButton::Right, Modifiers::none());
    assert_eq!(board_snapshot(&gallery, cx), before, "Esc rolls back a right-drag");
    drag_on_board(cx, image, image + delta, MouseButton::Right, Modifiers::none());
    gallery.read_with(cx, |g, _| {
        assert_eq!(g.selection, selection);
        assert!(g.menu.is_none());
    });
    let after = board_snapshot(&gallery, cx);
    assert_eq!(before.mode, after.mode);
    assert_eq!(before.spots, after.spots);
    assert!((after.view.unwrap().x - before.view.unwrap().x - 43.).abs() < 0.1);
    assert!((after.view.unwrap().y - before.view.unwrap().y + 31.).abs() < 0.1);

    click_on(cx, "board-hand");
    drag_on_board(cx, image + delta, image, MouseButton::Left, Modifiers::none());
    assert_eq!(board_snapshot(&gallery, cx), before);
    drag_on_board(cx, image, image + delta, MouseButton::Middle, Modifiers::none());
    assert_eq!(board_snapshot(&gallery, cx), after);

    cx.simulate_mouse_down(image + delta, MouseButton::Right, Modifiers::none());
    gallery.read_with(cx, |g, _| assert!(g.menu.is_none(), "wait for release before showing the menu"));
    cx.simulate_mouse_up(image + delta + point(px(1.), px(1.)), MouseButton::Right, Modifiers::none());
    gallery.read_with(cx, |g, _| {
        assert!(g.menu.is_some(), "a two-pixel wobble still counts as a click");
        assert_ne!(g.selection, selection);
    });
    assert_eq!(board_snapshot(&gallery, cx), after);
    cx.simulate_keystrokes("escape v");
    let empty = cx.debug_bounds("board-stage").unwrap().origin + point(px(8.), px(8.));
    drag_on_board(cx, empty, empty, MouseButton::Right, Modifiers::none());
    gallery.read_with(cx, |g, _| assert!(g.menu.is_some()));
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn board_marquee_group_edit_undo_and_cancel(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left, point, px};

    let dir = pictures(&["One", "Two", "Three", "Four"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a b");
    cx.run_until_parked();
    let stage = cx.debug_bounds("board-stage").unwrap();
    let first = cx.debug_bounds("board-item-0").unwrap();
    let second = cx.debug_bounds("board-item-1").unwrap();
    let last = cx.debug_bounds("board-item-3").unwrap();
    let before = board_snapshot(&gallery, cx);
    cx.simulate_click(stage.origin + point(px(6.), px(6.)), Modifiers::none());
    gallery.read_with(cx, |g, _| assert!(g.selection.is_empty()));
    assert_eq!(cx.debug_bounds("board-stage").unwrap(), stage, "clearing selection should not reflow the board");
    drag_on_board(cx, stage.origin + point(px(6.), px(6.)), first.center(), Left, Modifiers::none());
    gallery.read_with(cx, |g, _| assert_eq!(g.selection.len(), 1, "Select can start a marquee in empty space"));
    click_on(cx, "board-box");
    drag_on_board(cx, second.center(), first.center(), Left, Modifiers::none());
    gallery.read_with(cx, |g, _| assert_eq!(g.selection.len(), 2));
    let small = point(px(10.), px(10.));
    drag_on_board(cx, last.center(), last.center() + small, Left, Modifiers::shift());
    gallery.read_with(cx, |g, _| assert_eq!(g.selection.len(), 3));
    drag_on_board(cx, last.center(), last.center() + small, Left, Modifiers::control());
    gallery.read_with(cx, |g, _| assert_eq!(g.selection.len(), 2));
    assert_eq!(board_snapshot(&gallery, cx), before);

    cx.simulate_keystrokes("v");
    let end = first.center() + point(px(39.), px(23.));
    cx.simulate_mouse_down(first.center(), Left, Modifiers::none());
    cx.simulate_mouse_move(end, Left, Modifiers::none());
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(end, Left, Modifiers::none());
    assert_eq!(board_snapshot(&gallery, cx), before, "Esc cancels just the gesture");
    drag_on_board(cx, first.center(), end, Left, Modifiers::none());
    let moved = board_snapshot(&gallery, cx);
    assert_eq!(moved.mode, "free");
    assert_eq!(moved.spots.len(), 4);
    assert_eq!(moved.z_order.len(), 2);
    assert_eq!(moved.view, before.view);
    let view = moved.view.unwrap();
    for (n, original) in [first, second].iter().enumerate() {
        let spot = moved.spots[&moved.z_order[n]];
        let x = original.origin.x - stage.origin.x;
        let y = original.origin.y - stage.origin.y;
        assert!((view.x + spot.x * view.s - x.as_f32() as f64 - 39.).abs() < 1.);
        assert!((view.y + spot.y * view.s - y.as_f32() as f64 - 23.).abs() < 1.);
    }
    assert_eq!(cx.debug_bounds("board-item-1").unwrap(), last, "unselected images stay in place");
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(board_snapshot(&gallery, cx), before);
    click_on(cx, "board-redo");
    assert_eq!(board_snapshot(&gallery, cx), moved);
    cx.simulate_keystrokes("shift-right");
    let nudged = board_snapshot(&gallery, cx);
    for (id, spot) in &moved.spots {
        let dx = if moved.z_order.contains(id) { 10. } else { 0. };
        assert_eq!(nudged.spots[id].x, spot.x + dx);
    }
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn board_tools_zoom_snap_and_resize_only_the_board_selection(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left, point, px};

    let dir = pictures(&["One", "Two", "Three"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| {
        g.set_selection(["picture0".into(), "picture1".into()].into(), cx);
        g.toggle_board(cx);
    });
    cx.run_until_parked();
    click_on(cx, "board-item-0");
    let id = gallery.read_with(cx, |g, _| g.single().unwrap().id.clone());
    let start = board_snapshot(&gallery, cx);
    let at = cx.debug_bounds("board-item-0").unwrap().center();
    cx.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Lines(point(0., 3.)),
        ..Default::default()
    });
    let zoomed = cx.debug_bounds("board-item-0").unwrap();
    let scale = board_snapshot(&gallery, cx).view.unwrap().s;
    assert!((scale - 1.1 * start.view.unwrap().s).abs() < 0.002, "one wheel notch zooms one step");
    assert!((zoomed.center().x - at.x).abs() <= px(1.) && (zoomed.center().y - at.y).abs() <= px(1.));
    cx.simulate_keystrokes("ctrl-=");
    assert!(board_snapshot(&gallery, cx).view.unwrap().s > scale);
    cx.simulate_keystrokes("ctrl--");
    assert_eq!(board_snapshot(&gallery, cx).view.unwrap().s, scale);
    cx.simulate_event(gpui::PinchEvent { position: at, delta: 0.1, ..Default::default() });
    assert!(board_snapshot(&gallery, cx).view.unwrap().s > scale);
    gallery.read_with(cx, |g, _| assert_eq!(g.prefs.tile, super::prefs::DEFAULT_TILE));
    cx.simulate_keystrokes("f");
    assert!(board_snapshot(&gallery, cx).view.unwrap().s > start.view.unwrap().s);
    cx.simulate_keystrokes("home");
    assert_eq!(board_snapshot(&gallery, cx), start);
    cx.simulate_keystrokes("z");
    let at = cx.debug_bounds("board-item-0").unwrap().center();
    drag_on_board(cx, at, at + point(px(30.), px(40.)), Left, Modifiers::none());
    assert_eq!(board_snapshot(&gallery, cx).view.unwrap().s, 4.);
    cx.simulate_keystrokes("ctrl-0");
    assert_eq!(board_snapshot(&gallery, cx).view.unwrap().s, 1.);
    cx.simulate_keystrokes("home v g");
    let end = at + point(px(23.), px(34.));
    drag_on_board(cx, at, end, Left, Modifiers::none());
    let moved = board_snapshot(&gallery, cx).spots[&id];
    assert_eq!(moved.x % 16., 0.);
    assert_eq!(moved.y % 16., 0.);
    let handle = cx.debug_bounds("board-resize-1").unwrap().center();
    drag_on_board(cx, handle, handle + point(px(32.), px(4.)), Left, Modifiers::shift());
    let resized = board_snapshot(&gallery, cx).spots[&id];
    assert!(resized.w > moved.w);
    assert!((resized.w / resized.h - moved.w / moved.h).abs() < 0.002);
    cx.simulate_keystrokes("ctrl-z ctrl-a");
    assert_eq!(board_snapshot(&gallery, cx).spots[&id], moved);
    gallery.read_with(cx, |g, _| assert_eq!(g.selection.len(), 2, "Ctrl+A excludes pictures outside the board"));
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
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn floating_board_gestures_save_only_on_release_and_survive_docking(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};

    let dir = pictures(&["One", "Two"]);
    let library = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| g.new_folder(None, cx));
    cx.run_until_parked();
    let folder = gallery.read_with(cx, |g, _| g.folders[0].id.clone());
    gallery.update(cx, |g, cx| {
        g.add_to_folder(vec!["picture0".into(), "picture1".into()], &folder, cx);
        g.set_view(second_media_brain::query::View::Folder(folder.clone()), cx);
        g.float_board(cx);
    });
    cx.run_until_parked();
    let floating = gallery.read_with(cx, |g, _| g.floating[0]);
    let folder = library.folders().unwrap().remove(0);
    let mut board = VisualTestContext::from_window(floating, cx);
    let at = board.debug_bounds("board-item-0").unwrap().center();
    let moved = at + point(px(21.), px(16.));
    board.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    board.simulate_mouse_move(moved, MouseButton::Left, Modifiers::none());
    assert!(library.read_board(&folder).is_err(), "don't write preview positions to the folder");
    board.simulate_mouse_up(moved, MouseButton::Left, Modifiers::none());
    let first = library.read_board(&folder).unwrap();
    assert_eq!(first.z_order, ["picture0"]);
    board.simulate_keystrokes("ctrl-z");
    assert_ne!(library.read_board(&folder).unwrap().spots, first.spots);
    board.simulate_keystrokes("ctrl-shift-z");
    assert_eq!(library.read_board(&folder).unwrap(), first);

    // Releasing over the title strip must still finish the pan, not move the image or open a menu.
    let to = point(moved.x + px(22.), px(12.));
    drag_on_board(&mut board, moved, to, MouseButton::Right, Modifiers::none());
    let panned = library.read_board(&folder).unwrap();
    assert_eq!(panned.spots, first.spots);
    assert!((panned.view.unwrap().x - first.view.unwrap().x - 22.).abs() < 0.1);
    with_overlay(floating, cx, |overlay, window, cx| overlay.dock(window, cx));
    cx.run_until_parked();
    assert_eq!(board_snapshot(&gallery, cx), panned);
    // Creating the folder left keyboard focus in its name field. A tool click must take it back.
    click_on(cx, "board-select");
    cx.simulate_keystrokes("home");
    let fitted = board_snapshot(&gallery, cx);
    assert_ne!(fitted.view, panned.view);
    assert!(cx.simulate_close());
    assert_eq!(library.read_board(&folder).unwrap(), fitted);
}

#[gpui::test]
fn a_board_floats_in_a_window_of_its_own_and_comes_back(cx: &mut TestAppContext) {
    let dir = pictures(&["One", "Two", "Three"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |gallery, _| gallery.prefs.float.opacity = 1.);

    cx.simulate_keystrokes("ctrl-a shift-b");
    let floating = gallery.read_with(cx, |gallery, _| {
        assert!(!gallery.board_open(), "the board left the gallery's window");
        gallery.floating.clone()
    });
    assert_eq!(floating.len(), 1);
    assert_eq!(cx.windows().len(), 2, "the board has a window of its own");

    let mut board = VisualTestContext::from_window(floating[0], cx);
    board.simulate_keystrokes("] [ [");
    let opacity = with_overlay(floating[0], cx, |overlay, _, _| overlay.look().opacity);
    assert!((opacity - 0.8).abs() < 1e-3, "two steps down from a solid background: {opacity}");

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
fn only_the_floating_canvas_changes_opacity(cx: &mut TestAppContext) {
    use super::theme::{RAISED, STAGE, fade, paint};

    let dir = pictures(&["One", "Two"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |gallery, _| gallery.prefs.float = super::Float::default());
    cx.simulate_keystrokes("ctrl-a shift-b");
    let window = gallery.read_with(cx, |gallery, _| gallery.floating[0]);
    let mut board = VisualTestContext::from_window(window, cx);
    let check = |cx: &mut VisualTestContext, background: f32| {
        with_overlay(window, cx, |overlay, window, _| {
            assert_eq!(overlay.look().opacity, background);
            let fills: Vec<_> = window.painted_quads().iter().filter_map(|quad| quad.background.as_solid()).collect();
            // The test pictures have no files. The two opaque image placeholders must not inherit canvas alpha.
            assert_eq!(fills.iter().filter(|&&color| color == paint(RAISED)).count(), 2);
            assert!(!fills.contains(&paint(STAGE)), "no opaque canvas behind the floating board");
            if background > 0. {
                assert!(fills.contains(&fade(STAGE, background)));
            }
        });
    };
    check(cx, 0.);
    board.simulate_keystrokes("] ] ] ] ]");
    check(cx, 0.5);
    board.simulate_keystrokes("[ [ [ [ [ [");
    check(cx, 0.);
    with_overlay(window, cx, |overlay, window, cx| overlay.dock(window, cx));
    cx.run_until_parked();
    cx.update(|window, _| {
        assert!(
            window.painted_quads().iter().any(|quad| quad.background.as_solid() == Some(paint(STAGE))),
            "the docked board has its usual opaque canvas"
        );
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

    cx.simulate_keystrokes("ctrl-shift-t");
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
        api::Ask,
        store::{Media, NewItem, Store},
    };

    let dir = library(&["Alpha"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    let (answer, answered) = sync_channel(1);
    gallery.update(cx, |gallery, cx| gallery.answer(Ask::Prepare("Inbox / Web".into(), answer), cx));
    let ready = answered.recv().unwrap().unwrap();
    gallery.read_with(cx, |gallery, _| {
        let web = gallery.folders.iter().find(|folder| folder.name == "Web").expect("the folder named is made");
        let inbox = gallery.folders.iter().find(|folder| folder.name == "Inbox").expect("and the one it is in");
        assert_eq!((ready.folder.as_ref(), web.parent.as_ref()), (Some(&web.id), Some(&inbox.id)));
    });
    let (answer, answered) = sync_channel(1);
    gallery.update(cx, |gallery, cx| gallery.answer(Ask::Library(answer), cx));
    assert_eq!(answered.recv().unwrap().expect("a library is open").folders.len(), 2);

    let saved = NewItem {
        name: "From Chrome".into(),
        ext: "png".into(),
        media: Some(Media::Bytes(png())),
        ..NewItem::default()
    };
    let tile = Store::open(&ready.root).add(saved, ready.folder.as_deref()).unwrap().unwrap();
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
    empty.update(cx, |root, cx| root.answer(Ask::Library(answer), cx));
    assert!(answered.recv().unwrap().is_none());
    let (answer, answered) = sync_channel(1);
    empty.update(cx, |root, cx| root.answer(Ask::Prepare(String::new(), answer), cx));
    assert!(answered.recv().unwrap().is_err());
}
