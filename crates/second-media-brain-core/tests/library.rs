use std::{fs, path::PathBuf};

use second_media_brain_core::{Error, Item, Library, Millis, to_json};

fn example() -> Library {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/library-format/example");
    Library::open(root)
}

fn item(name: &str) -> Item {
    serde_json::from_value(serde_json::json!({
        "id": "a1",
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
        let original = fs::read(dir.join("items").join(format!("{}.json", entry))).unwrap();
        assert_eq!(to_json(&library.read_item(&entry).unwrap()).unwrap(), original, "item {}", entry);
        checked += 1;
    }
    for entry in library.folders().unwrap() {
        let original = fs::read(dir.join("folders").join(format!("{}.json", entry))).unwrap();
        assert_eq!(to_json(&library.read_folder(&entry).unwrap()).unwrap(), original, "folder {}", entry);
        checked += 1;
    }
    for entry in library.boards().unwrap() {
        let original = fs::read(dir.join("boards").join(format!("{}.json", entry))).unwrap();
        assert_eq!(to_json(&library.read_board(&entry).unwrap()).unwrap(), original, "board {}", entry);
        checked += 1;
    }
    let original = fs::read(dir.join("settings.json")).unwrap();
    assert_eq!(to_json(&library.read_settings().unwrap()).unwrap(), original, "settings");
    assert_eq!(checked, 6, "the example library has 3 items, 2 folders and 1 board");
}

#[test]
fn keys_from_a_newer_version_survive_a_rewrite() {
    let post = example().read_item("Ship small things often.jpg").unwrap();
    assert_eq!(post.extra.get("pinned"), Some(&serde_json::Value::Bool(true)));
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    library.create_item(&post).unwrap();
    assert_eq!(library.read_item(&post.file).unwrap(), post);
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
    library.create_item(&photo).unwrap();
    photo.rating = 3;
    photo.updated = Millis(1794868805189);
    assert!(library.create_item(&photo).is_err());
    assert_eq!(library.read_item("photo.jpg").unwrap().rating, 0);
    library.update_item(&photo).unwrap();
    assert_eq!(library.items().unwrap(), ["photo.jpg"]);
    assert_eq!(library.read_item("photo.jpg").unwrap(), photo);
    assert_eq!(library.media_path("photo.jpg").unwrap(), dir.path().join("files/photo.jpg"));
    library.remove_item("photo.jpg").unwrap();
    assert!(library.items().unwrap().is_empty());
}

#[test]
fn temporary_files_and_conflict_copies_are_not_items() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    library.create_item(&item("photo")).unwrap();
    let items = dir.path().join("metadata").join("items");
    fs::write(items.join("a1.json.4242-0.tmp"), "{").unwrap();
    let conflict = items.join("a1.sync-conflict-20261126-153000-ABCDEFG.json");
    fs::write(&conflict, to_json(&item("photo")).unwrap()).unwrap();

    assert_eq!(library.items().unwrap(), ["photo.jpg"]);
    assert_eq!(library.conflicts().unwrap(), [conflict]);
}

#[test]
fn appledouble_companions_are_skipped_but_dotfile_records_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    library.create_item(&item("Red")).unwrap();
    library.create_item(&item("._Blue")).unwrap();
    library.create_item(&item(".hidden")).unwrap();
    let companion = [0x00, 0x05, 0x16, 0x07, 0x00, 0x02, 0x00, 0x00];
    for kind in ["items", "folders", "boards"] {
        let dir = library.metadata_dir().join(kind);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("._Red.jpg.json"), companion).unwrap();
    }
    assert_eq!(library.items().unwrap(), ["._Blue.jpg", ".hidden.jpg", "Red.jpg"]);
    assert_eq!(library.read_item("._Blue.jpg").unwrap(), item("._Blue"));
    assert!(library.folders().unwrap().is_empty());
    assert!(library.boards().unwrap().is_empty());

    // Damage is still reported: the name alone doesn't make it a companion, nor the content alone.
    fs::write(library.metadata_dir().join("items/._Green.jpg.json"), "{").unwrap();
    fs::write(library.metadata_dir().join("items/Grey.jpg.json"), companion).unwrap();
    let items = library.items().unwrap();
    assert!(items.contains(&"._Green.jpg".to_string()) && items.contains(&"Grey.jpg".to_string()));
    assert!(library.read_item("Grey.jpg").is_err());
}

#[test]
fn paths_and_ids_cannot_escape_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    for name in ["../settings", "a/b", r"a\b", "C:foo", "..", "", "NUL.jpg", "cOn.txt", "a.", &"x".repeat(251)] {
        assert!(matches!(library.read_item(name), Err(Error::InvalidName(_))), "{name:?}");
        assert!(library.media_path(name).is_err());
        assert!(library.remove_board(name).is_err());
    }
    let mut photo = item("photo");
    photo.id = "../bad".into();
    assert!(matches!(library.create_item(&photo), Err(Error::InvalidId(_))));
}

#[test]
fn metadata_cannot_point_to_another_original() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    library.create_item(&item("photo")).unwrap();
    let items = dir.path().join("metadata/items");
    fs::rename(items.join("photo.jpg.json"), items.join("other.jpg.json")).unwrap();
    assert!(matches!(library.read_item("other.jpg"), Err(Error::Mismatch(_))));
}

#[test]
fn compact_records_require_both_dates_and_never_redirect_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path());
    let items = dir.path().join("metadata/items");
    fs::create_dir_all(&items).unwrap();
    let path = items.join("loop.mp4.json");
    let date = "2026-01-01T00:00:00.000Z";
    let record = serde_json::json!({"id":"clip", "created":date, "updated":date});
    for key in ["id", "created", "updated"] {
        let mut incomplete = record.clone();
        incomplete.as_object_mut().unwrap().remove(key);
        fs::write(&path, incomplete.to_string()).unwrap();
        assert!(library.read_item("loop.mp4").is_err(), "missing {key}");
    }
    for file in ["", "../loop.mp4", "other.mp4"] {
        let mut wrong = record.clone();
        wrong["file"] = file.into();
        fs::write(&path, wrong.to_string()).unwrap();
        assert!(library.read_item("loop.mp4").is_err(), "{file:?}");
    }
    fs::write(&path, record.to_string()).unwrap();
    let mut clip = library.read_item("loop.mp4").unwrap();
    assert_eq!(clip.kind, "video");
    clip.kind = "gif".into();
    clip.source = "x".into();
    clip.extra.insert("future".into(), serde_json::json!({"nested": true}));
    library.update_item(&clip).unwrap();
    assert_eq!(library.read_item("loop.mp4").unwrap(), clip);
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
