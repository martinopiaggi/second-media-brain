use std::{fs, path::PathBuf};

use second_media_brain_core::{Error, Item, Library, Millis, to_json};

fn example() -> Library {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/library-format/example");
    Library::open(root)
}

fn item(name: &str) -> Item {
    serde_json::from_value(serde_json::json!({
        "name": name,
        "type": "image",
        "file": format!("{name}.jpg"),
        "size": 10,
        "source": "upload",
        "created": "2026-10-29T11:09:27.896Z",
        "updated": "2026-10-29T11:09:27.896Z",
    }))
    .unwrap()
}

#[test]
fn every_example_file_is_written_back_byte_for_byte() {
    let library = example();
    let dir = library.metadata_dir();
    let mut checked = 0;
    for entry in library.items().unwrap() {
        let original = fs::read(dir.join("items").join(format!("{}.json", entry.id))).unwrap();
        assert_eq!(to_json(&library.read_item(&entry.id).unwrap()).unwrap(), original, "item {}", entry.id);
        checked += 1;
    }
    for entry in library.folders().unwrap() {
        let original = fs::read(dir.join("folders").join(format!("{}.json", entry.id))).unwrap();
        assert_eq!(to_json(&library.read_folder(&entry.id).unwrap()).unwrap(), original, "folder {}", entry.id);
        checked += 1;
    }
    for entry in library.boards().unwrap() {
        let original = fs::read(dir.join("boards").join(format!("{}.json", entry.id))).unwrap();
        assert_eq!(to_json(&library.read_board(&entry.id).unwrap()).unwrap(), original, "board {}", entry.id);
        checked += 1;
    }
    let original = fs::read(dir.join("settings.json")).unwrap();
    assert_eq!(to_json(&library.read_settings().unwrap()).unwrap(), original, "settings");
    assert_eq!(checked, 6, "the example library has 3 items, 2 folders and 1 board");
}

#[test]
fn keys_from_a_newer_version_survive_a_rewrite() {
    let post = example().read_item("mw9x1y2z3a4b5c6d7e8f").unwrap();
    assert_eq!(post.extra.get("pinned"), Some(&serde_json::Value::Bool(true)));
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    library.write_item("mw9x1y2z3a4b5c6d7e8f", &post).unwrap();
    assert_eq!(library.read_item("mw9x1y2z3a4b5c6d7e8f").unwrap(), post);
}

#[test]
fn numbers_come_back_exactly_as_written() {
    // a real video length from the library; a lossy float parser reads it back as 22.433333333333337
    let mut clip = item("clip");
    clip.duration = Some(22.433333333333334);
    let text = to_json(&clip).unwrap();
    assert!(String::from_utf8_lossy(&text).contains("\"duration\": 22.433333333333334,"));
    let read: Item = serde_json::from_slice(&text).unwrap();
    assert_eq!(read.duration, clip.duration);
    assert_eq!(to_json(&read).unwrap(), text);
}

#[test]
fn items_are_written_listed_read_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    assert!(library.items().unwrap().is_empty(), "a library without metadata yet is empty, not an error");

    let mut photo = item("photo");
    library.write_item("a1", &photo).unwrap();
    photo.rating = 3;
    photo.updated = Millis(1794868805189);
    library.write_item("a1", &photo).unwrap();

    let entries = library.items().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, "a1");
    assert_eq!(library.read_item("a1").unwrap(), photo);
    assert_eq!(library.media_path("a1", &photo).unwrap(), Some(dir.path().join("files").join("a1").join("photo.jpg")));

    library.remove_item("a1").unwrap();
    assert!(library.items().unwrap().is_empty());
}

#[test]
fn temporary_files_and_conflict_copies_are_not_items() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    library.write_item("a1", &item("photo")).unwrap();
    let items = dir.path().join("metadata").join("items");
    fs::write(items.join("a1.json.4242-0.tmp"), "{").unwrap();
    let conflict = items.join("a1.sync-conflict-20261126-153000-ABCDEFG.json");
    fs::write(&conflict, to_json(&item("photo")).unwrap()).unwrap();

    let ids: Vec<_> = library.items().unwrap().into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["a1"]);
    assert_eq!(library.conflicts().unwrap(), [conflict]);
}

#[test]
fn ids_cannot_reach_outside_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    for id in ["../settings", "a/b", "", "a.json", &"x".repeat(81)] {
        assert!(matches!(library.read_item(id), Err(Error::InvalidId(_))), "{id:?}");
        assert!(matches!(library.write_item(id, &item("photo")), Err(Error::InvalidId(_))), "{id:?}");
    }
}

#[test]
fn a_damaged_file_names_itself() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    let items = dir.path().join("metadata").join("items");
    fs::create_dir_all(&items).unwrap();
    fs::write(items.join("a1.json"), "{\"name\": ").unwrap();
    let message = library.read_item("a1").unwrap_err().to_string();
    assert!(message.contains("a1.json"), "{message}");
}
