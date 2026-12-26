use gpui::{Modifiers, MouseButton};
use second_media_brain::{query::View, store::Store};

use super::*;

#[gpui::test]
fn undo_restores_each_rating_not_the_later_selection_and_new_edits_cut_off_redo(cx: &mut TestAppContext) {
    let dir = library(&["First", "Other"]);
    let disk = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| g.select_only("item0", cx));
    cx.simulate_keystrokes("2 ctrl-a 5");
    gallery.update(cx, |g, cx| g.set_search("Other".into(), cx));
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(disk.read_item("First 1.jpg").unwrap().rating, 2);
    assert_eq!(disk.read_item("Other 2.jpg").unwrap().rating, 0);
    cx.simulate_keystrokes("ctrl-shift-z");
    assert_eq!(disk.read_item("First 1.jpg").unwrap().rating, 5);
    cx.simulate_keystrokes("ctrl-z 3 ctrl-y");
    assert_eq!(disk.read_item("First 1.jpg").unwrap().rating, 2);
    assert_eq!(disk.read_item("Other 2.jpg").unwrap().rating, 3);
}

#[gpui::test]
fn undo_saves_text_and_tags_without_replacing_external_fields_or_recording_no_ops(cx: &mut TestAppContext) {
    let dir = library(&["Notes"]);
    let disk = Library::open(dir.path());
    let read = || disk.read_item("Notes 1.jpg").unwrap();
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| {
        g.select_only("item0", cx);
        assert!(g.set_notes("item0", "", "for lunch", cx));
        assert!(g.set_name("item0", "Notes", "List", cx));
        g.add_tag(g.selected_ids(), "Apple", cx);
        g.add_tag(g.selected_ids(), "apple", cx);
        g.remove_tag("APPLE", cx);
    });
    let mut external = read();
    external.rating = 3;
    disk.update_item(&external).unwrap();
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(read().tags, ["Apple"]);
    cx.simulate_keystrokes("ctrl-z ctrl-z ctrl-z");
    let before = read();
    assert!(before.tags.is_empty());
    assert!(before.notes.is_none());
    assert_eq!(before.name, "Notes");
    assert_eq!(before.rating, 3);
    cx.simulate_keystrokes("ctrl-y ctrl-y ctrl-y");
    assert_eq!(read().name, "List");
    assert_eq!(read().notes.as_deref(), Some("for lunch"));
    assert_eq!(read().tags, ["Apple"]);
}

#[gpui::test]
fn undo_rejects_a_stale_batch_before_writing_and_never_follows_ids_to_another_library(cx: &mut TestAppContext) {
    let dir = library(&["First", "Other"]);
    let other = library(&["First", "Other"]);
    let disk = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a 5");
    let mut external = disk.read_item("Other 2.jpg").unwrap();
    external.rating = 1;
    disk.update_item(&external).unwrap();
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(disk.read_item("First 1.jpg").unwrap().rating, 5);
    assert_eq!(disk.read_item("Other 2.jpg").unwrap().rating, 1);
    gallery.read_with(cx, |g, _| assert!(g.status.contains("changed on disk")));
    for mut item in [disk.read_item("First 1.jpg").unwrap(), external] {
        item.rating = 5;
        Library::open(other.path()).update_item(&item).unwrap();
    }
    gallery.update_in(cx, |g, window, cx| g.switch_library(catalog::load(other.path(), None).unwrap(), window, cx));
    cx.simulate_keystrokes("ctrl-z ctrl-y");
    assert!(catalog::load(other.path(), None).unwrap().tiles.iter().all(|tile| tile.rating == 5));
}

#[gpui::test]
fn bulk_undo_and_redo_finish_in_the_background(cx: &mut TestAppContext) {
    let dir = library(&["Study"; 70]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a 4");
    cx.run_until_parked();
    gallery.update(cx, |g, cx| {
        g.history_step(false, None, cx);
        assert!(g.session.saving_items);
        g.clear_selection(cx);
        g.history_step(false, None, cx);
    });
    cx.run_until_parked();
    assert!(catalog::load(dir.path(), None).unwrap().tiles.iter().all(|tile| tile.rating == 0));
    cx.simulate_keystrokes("ctrl-y");
    cx.run_until_parked();
    assert!(catalog::load(dir.path(), None).unwrap().tiles.iter().all(|tile| tile.rating == 4));
}

#[gpui::test]
fn undo_restores_folder_membership_dates_names_parent_and_colour(cx: &mut TestAppContext) {
    let dir = library(&["Notes"]);
    let store = Store::open(dir.path());
    let disk = Library::open(dir.path());
    let a = store.create_folder("A", None).unwrap().id;
    let b = store.create_folder("B", None).unwrap().id;
    let mut item = disk.read_item("Notes 1.jpg").unwrap();
    item.folders.push(a.clone());
    item.extra.insert("folderAdded".into(), serde_json::json!({a.clone(): "yesterday"}));
    disk.update_item(&item).unwrap();
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| {
        g.move_to_folder(vec!["item0".into()], &b, cx);
        g.move_folder(&a, Some(b.clone()), cx);
        g.set_folder_color(&a, Some("#ff6b6b"), cx);
        assert!(g.rename_folder(&a, "A", "Art", cx));
    });
    cx.simulate_keystrokes("ctrl-z ctrl-z ctrl-z ctrl-z");
    let folder = disk.read_folder("A").unwrap();
    assert_eq!(folder.name, "A");
    assert!(folder.color.is_none() && folder.parent.is_none());
    let restored = disk.read_item(&item.file).unwrap();
    assert_eq!(restored.folders, item.folders);
    assert_eq!(restored.extra, item.extra);
    cx.simulate_keystrokes("ctrl-y ctrl-y ctrl-y ctrl-y");
    assert_eq!(disk.read_folder("A").unwrap().name, "Art");
    assert_eq!(disk.read_item(&item.file).unwrap().folders, [b]);
}

#[gpui::test]
fn undo_paste_trash_and_restore_never_deletes_the_original(cx: &mut TestAppContext) {
    let dir = library(&["Existing"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.write_to_clipboard(ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, png())));
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    let imported =
        || catalog::load(dir.path(), None).unwrap().tiles.into_iter().find(|t| t.name == "Pasted image").unwrap();
    cx.simulate_keystrokes("ctrl-z");
    assert!(imported().trashed.is_some() && imported().file.unwrap().is_file());
    cx.simulate_keystrokes("ctrl-y");
    assert!(imported().trashed.is_none());
    gallery.update(cx, |g, cx| g.select_only(&imported().id, cx));
    cx.simulate_keystrokes("delete ctrl-z");
    assert!(imported().trashed.is_none());
    cx.simulate_keystrokes("ctrl-y");
    let stamp = imported().trashed.unwrap();
    gallery.update(cx, |g, cx| {
        g.set_view(View::Trash, cx);
        g.select_all(cx);
        g.restore_selection(cx);
    });
    assert!(imported().trashed.is_none());
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(imported().trashed, Some(stamp));
}

#[gpui::test]
fn undo_never_puts_back_a_deleted_folder_or_consumes_a_failed_step(cx: &mut TestAppContext) {
    let dir = library(&["First"]);
    let store = Store::open(dir.path());
    let folder = store.create_folder("Lighting", None).unwrap();
    let disk = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| {
        g.add_to_folder(vec!["item0".into()], &folder.id, cx);
        g.remove_from_folder(vec!["item0".into()], &folder.id, cx);
    });
    let record = disk.read_folder("Lighting").unwrap();
    disk.remove_folder("Lighting").unwrap();
    cx.simulate_keystrokes("ctrl-z");
    assert!(disk.read_item("First 1.jpg").unwrap().folders.is_empty());
    disk.create_folder("Lighting", &record).unwrap();
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(disk.read_item("First 1.jpg").unwrap().folders, [folder.id]);
}

#[gpui::test]
fn delete_in_a_board_preview_removes_only_the_previewed_item_from_the_board(cx: &mut TestAppContext) {
    let dir = color_pictures(&[("Red", [255, 0, 0]), ("Green", [0, 255, 0]), ("Blue", [0, 0, 255])]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update_in(cx, |g, window, cx| {
        g.set_selection(["item0".into(), "item2".into()].into(), cx);
        g.toggle_board(cx);
        let first = g.board.as_ref().unwrap().read(cx).ids()[0].clone();
        g.open_viewer(&first, window, cx);
    });
    cx.simulate_keystrokes("right delete");
    gallery.read_with(cx, |g, cx| {
        assert!(g.viewer.is_none());
        assert_eq!(g.board.as_ref().unwrap().read(cx).ids().len(), 1);
        assert_eq!(g.stats.trash, 0);
    });
    cx.simulate_keystrokes("ctrl-z");
    gallery.read_with(cx, |g, cx| assert_eq!(g.board.as_ref().unwrap().read(cx).ids().len(), 2));
}

fn right_click(cx: &mut VisualTestContext, item: &'static str) {
    let at = cx.debug_bounds(item).unwrap().center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn board_delete_only_changes_the_layout_and_interleaves_with_ratings_and_trash(cx: &mut TestAppContext) {
    let dir = pictures(&["One", "Two"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a b right 3 delete");
    gallery.read_with(cx, |g, cx| {
        assert!(g.board.as_ref().unwrap().read(cx).ids().is_empty());
        assert_eq!(g.stats.trash, 0);
        assert!(g.selection.is_empty());
    });
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    gallery.read_with(cx, |g, cx| {
        assert_eq!(g.board.as_ref().unwrap().read(cx).ids().len(), 2);
        assert!(g.tiles.iter().all(|tile| tile.rating == 0));
    });
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(board_snapshot(&gallery, cx).mode, "masonry");
    cx.simulate_keystrokes("ctrl-y ctrl-y ctrl-y");
    assert_eq!(board_snapshot(&gallery, cx).hidden.len(), 2);
    cx.simulate_keystrokes("ctrl-z ctrl-a shift-delete");
    gallery.read_with(cx, |g, _| assert_eq!(g.stats.trash, 2));
    cx.simulate_keystrokes("ctrl-z");
    gallery.read_with(cx, |g, cx| assert_eq!(g.board.as_ref().unwrap().read(cx).ids().len(), 2));
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn saved_board_menu_removal_preserves_folders_original_and_position_across_reopen(cx: &mut TestAppContext) {
    let dir = color_pictures(&[("Red", [255, 0, 0]), ("Blue", [0, 0, 255])]);
    let store = Store::open(dir.path());
    let folder = store.create_folder("Art", None).unwrap().id;
    let disk = Library::open(dir.path());
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| {
        g.add_to_folder(vec!["item0".into(), "item1".into()], &folder, cx);
        g.set_view(View::Folder(folder.clone()), cx);
        g.toggle_board(cx);
    });
    cx.run_until_parked();
    click_on(cx, "board-item-0");
    cx.simulate_keystrokes("shift-right");
    let before = board_snapshot(&gallery, cx);
    let original = disk.read_item("Red.png").unwrap();
    right_click(cx, "board-item-0");
    assert!(cx.debug_bounds("menu-Move to trash").is_some());
    click_on(cx, "menu-Remove from board");
    assert_eq!(disk.read_item("Red.png").unwrap(), original);
    assert!(dir.path().join("files/Red.png").is_file());
    assert!(disk.read_board("Art").unwrap().hidden.contains("item0"));
    cx.simulate_keystrokes("escape b ctrl-a");
    gallery.read_with(cx, |g, _| assert_eq!(g.single().unwrap().id, "item1"));
    let at = cx.debug_bounds("board-stage").unwrap().origin + gpui::point(gpui::px(4.), gpui::px(4.));
    drag_on_board(cx, at, at, MouseButton::Right, Modifiers::none());
    click_on(cx, "menu-Show removed items");
    assert_eq!(board_snapshot(&gallery, cx).spots, before.spots);
    assert!(disk.read_board("Art").unwrap().hidden.is_empty());
    right_click(cx, "board-item-0");
    click_on(cx, "menu-Move to trash");
    assert!(disk.read_item("Red.png").unwrap().trashed.is_some());
    cx.simulate_keystrokes("ctrl-z");
    assert!(disk.read_item("Red.png").unwrap().trashed.is_none());
}

#[gpui::test]
#[cfg_attr(not(debug_assertions), ignore = "Needs GPUI debug bounds")]
fn floating_board_remove_and_trash_are_distinct_and_never_touch_off_board_items(cx: &mut TestAppContext) {
    let dir = pictures(&["One", "Two", "Three"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, cx| {
        g.set_selection(["picture0".into(), "picture1".into()].into(), cx);
        g.float_board(cx);
    });
    cx.run_until_parked();
    let window = gallery.read_with(cx, |g, _| g.floating[0]);
    let mut board = VisualTestContext::from_window(window, cx);
    gallery.update(cx, |g, cx| g.select_all(cx));
    right_click(&mut board, "board-item-0");
    click_on(&mut board, "overlay-Remove from board");
    gallery.read_with(cx, |g, _| assert_eq!(g.stats.trash, 0));
    board.simulate_keystrokes("ctrl-z ctrl-a");
    right_click(&mut board, "board-item-0");
    click_on(&mut board, "overlay-Move to trash");
    gallery.read_with(cx, |g, _| {
        assert_eq!(g.stats.trash, 2);
        assert!(g.tile("picture2").unwrap().trashed.is_none());
    });
    board.simulate_keystrokes("ctrl-z");
    gallery.read_with(cx, |g, _| assert_eq!(g.stats.trash, 0));
}
