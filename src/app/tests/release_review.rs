use super::*;
use crate::app::{Confirm, board::Mode};
use second_media_brain::query::View;

fn finish_switch(gallery: &gpui::Entity<Gallery>, next: &tempfile::TempDir, cx: &mut VisualTestContext) {
    let loaded = catalog::load(next.path(), None).unwrap();
    gallery.update_in(cx, |g, window, cx| {
        g.switch_library(loaded, window, cx);
        cx.notify();
    });
    cx.run_until_parked();
}

fn type_note(gallery: &gpui::Entity<Gallery>, cx: &mut VisualTestContext) {
    gallery.update(cx, |g, cx| g.select_only("item0", cx));
    cx.run_until_parked();
    let notes = gallery.read_with(cx, |g, cx| g.inspector.read(cx).notes_input());
    notes.update_in(cx, |n, window, cx| n.focus(window, cx));
    cx.run_until_parked();
    cx.simulate_input("for A only");
    cx.run_until_parked();
    notes.read_with(cx, |n, _| assert_eq!(n.text(), "for A only"));
}

#[gpui::test]
fn a_trash_confirmation_cannot_follow_a_library_switch(cx: &mut TestAppContext) {
    let first = color_pictures(&[("Original", [230, 12, 16])]);
    let second = color_pictures(&[("Backup", [21, 78, 201])]);
    for (dir, filename) in [(&first, "Original.png"), (&second, "Backup.png")] {
        let library = Library::open(dir.path());
        let mut record = library.read_item(filename).unwrap();
        assert_eq!(record.id, "item0");
        record.trashed = Some(Millis(456));
        library.update_item(&record).unwrap();
    }
    let (root, cx) = open(&first, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| g.ask_empty_trash(cx));
    cx.run_until_parked();
    finish_switch(&gallery, &second, cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(first.path().join("files/Original.png").exists());
    assert!(second.path().join("files/Backup.png").exists(), "confirmation deleted a different library's original");
}

#[gpui::test]
fn a_note_cannot_follow_an_id_into_a_different_library(cx: &mut TestAppContext) {
    let first = color_pictures(&[("Original", [230, 12, 16])]);
    let second = color_pictures(&[("Backup", [21, 78, 201])]);
    let (root, cx) = open(&first, cx);
    let gallery = gallery(&root, cx);
    type_note(&gallery, cx);
    finish_switch(&gallery, &second, cx);
    let original = Library::open(first.path()).read_item("Original.png").unwrap();
    let backup = Library::open(second.path()).read_item("Backup.png").unwrap();
    assert_eq!((original.notes, backup.notes), (Some("for A only".into()), None));
}

#[gpui::test]
fn closing_with_a_focused_note_preserves_the_edit(cx: &mut TestAppContext) {
    let dir = color_pictures(&[("Original", [230, 12, 16])]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    type_note(&gallery, cx);
    assert!(cx.simulate_close());
    let item = Library::open(dir.path()).read_item("Original.png").unwrap();
    assert_eq!(item.notes.as_deref(), Some("for A only"));
}

#[gpui::test]
fn a_failed_note_save_blocks_switch_and_close_until_the_original_can_be_updated(cx: &mut TestAppContext) {
    let first = color_pictures(&[("Original", [230, 12, 16])]);
    let second = pictures(&["Another"]);
    let (root, cx) = open(&first, cx);
    let gallery = gallery(&root, cx);
    type_note(&gallery, cx);
    let file = first.path().join("metadata/items/Original.png.json");
    let held = first.path().join("held.json");
    std::fs::rename(&file, &held).unwrap();
    finish_switch(&gallery, &second, cx);
    gallery.read_with(cx, |g, _| {
        assert_eq!(g.library_path(), first.path());
        assert!(g.status.contains("Not saved"));
    });
    assert!(!cx.simulate_close());
    std::fs::rename(held, file).unwrap();
    finish_switch(&gallery, &second, cx);
    assert_eq!(names(&gallery, cx), ["Another"]);
    let original = Library::open(first.path()).read_item("Original.png").unwrap();
    assert_eq!(original.notes.as_deref(), Some("for A only"));
}

#[gpui::test]
fn a_filtered_rating_does_not_change_hidden_items(cx: &mut TestAppContext) {
    let dir = library(&["Alpha", "Beta"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a ctrl-f");
    cx.simulate_input("Alpha");
    cx.simulate_keystrokes("enter");
    gallery.read_with(cx, |g, _| assert_eq!(g.shown.len(), 1));
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    let library = Library::open(dir.path());
    assert_eq!(library.read_item("Alpha 1.jpg").unwrap().rating, 4);
    assert_eq!(library.read_item("Beta 2.jpg").unwrap().rating, 0);
}

fn open_folder_board(gallery: &gpui::Entity<Gallery>, floating: bool, cx: &mut VisualTestContext) -> String {
    gallery.update(cx, |g, cx| g.new_folder(None, cx));
    cx.run_until_parked();
    let folder = gallery.read_with(cx, |g, _| g.folders[0].id.clone());
    gallery.update(cx, |g, cx| {
        g.add_to_folder(vec!["picture0".into()], &folder, cx);
        g.set_view(View::Folder(folder.clone()), cx);
        if floating {
            g.float_board(cx);
        } else {
            g.toggle_board(cx);
        }
    });
    cx.run_until_parked();
    folder
}

#[gpui::test]
fn a_deleted_folder_board_cannot_import_with_a_dangling_id(cx: &mut TestAppContext) {
    let dir = pictures(&["One"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    let folder = open_folder_board(&gallery, true, cx);
    let floating = gallery.read_with(cx, |g, _| g.floating[0]);
    gallery.update(cx, |g, cx| {
        g.ask(Confirm::DeleteFolder(folder.clone()), cx);
        g.run_confirmed(cx);
    });
    tick_metadata(cx);
    let library = Library::open(dir.path());
    assert!(library.folders().unwrap().is_empty());
    if gallery.read_with(cx, |g, _| g.floating.is_empty()) {
        return;
    }
    let dropped = dir.path().join("dropped.png");
    image::RgbaImage::from_pixel(4, 3, image::Rgba([9, 9, 9, 255])).save(&dropped).unwrap();
    let paths = gpui::ExternalPaths(vec![dropped].into());
    with_overlay(floating, cx, |overlay, _, cx| overlay.drop_files(&paths, cx));
    cx.run_until_parked();
    if library.items().unwrap().contains(&"dropped.png".to_string()) {
        let item = library.read_item("dropped.png").unwrap();
        assert!(!item.folders.contains(&folder), "import points to a deleted folder");
    }
}

#[gpui::test]
fn closing_retries_a_transient_board_save_failure(cx: &mut TestAppContext) {
    let dir = pictures(&["One"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    open_folder_board(&gallery, false, cx);
    let library = Library::open(dir.path());
    let stem = library.folders().unwrap().remove(0);
    let board = gallery.read_with(cx, |g, _| g.board.clone().unwrap());
    let path = library.metadata_dir().join("boards");
    if path.is_dir() {
        std::fs::remove_dir(&path).unwrap();
    }
    std::fs::write(&path, "block writes temporarily").unwrap();
    board.update(cx, |board, cx| board.set_mode(Mode::Grid, cx));
    gallery.read_with(cx, |g, _| assert!(g.status.contains("Couldn't save board")));
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    gallery.update(cx, |g, cx| g.close_board(cx));
    assert_eq!(library.read_board(&stem).expect("lost the board after write access returned").mode, "grid");
}
