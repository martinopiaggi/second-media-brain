//! What happens to a folder's board when it can't be saved, changes elsewhere, moves between windows or loses its
//! folder.

use gpui::{AnyWindowHandle, Entity, TestAppContext, VisualTestContext};
use second_media_brain::{
    catalog,
    query::View,
    store::{Media, NewItem, Store},
};
use second_media_brain_core::Library;

use super::{Board, Mode};
use crate::app::{Confirm, Gallery, Root};

/// A library with a picture in each of these folders, which are returned by id.
fn library<const N: usize>(names: [&str; N]) -> (tempfile::TempDir, [String; N]) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path());
    let ids = names.map(|name| {
        let id = store.create_folder(name, None).unwrap().id;
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(4, 3).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let media = Some(Media::Bytes(bytes.into_inner()));
        let picture = NewItem { name: name.into(), ext: "png".into(), source: "upload", media, ..NewItem::default() };
        store.add(picture, Some(&id)).unwrap().unwrap();
        id
    });
    (dir, ids)
}

fn open<'a>(dir: &tempfile::TempDir, cx: &'a mut TestAppContext) -> (Entity<Gallery>, &'a mut VisualTestContext) {
    let catalog = catalog::load(dir.path(), None);
    let (root, cx) = cx.add_window_view(|window, cx| Root::new(Some(catalog), window, cx));
    (root.read_with(cx, |root, _| root.gallery.clone()).unwrap(), cx)
}

fn dock(gallery: &Entity<Gallery>, folder: &str, cx: &mut VisualTestContext) -> Entity<Board> {
    gallery.update(cx, |g, cx| {
        g.set_view(View::Folder(folder.into()), cx);
        g.toggle_board(cx);
    });
    cx.run_until_parked();
    gallery.read_with(cx, |g, _| g.board.clone().expect("a docked board"))
}

fn float(gallery: &Entity<Gallery>, folder: &str, cx: &mut VisualTestContext) -> (AnyWindowHandle, Entity<Board>) {
    gallery.update(cx, |g, cx| {
        g.set_view(View::Folder(folder.into()), cx);
        g.float_board(cx);
    });
    cx.run_until_parked();
    gallery.update(cx, |g, cx| {
        let (window, overlay) = g.floating_for_view(cx).expect("a floating board");
        (window, overlay.read(cx).board.clone())
    })
}

fn set_mode(board: &Entity<Board>, mode: Mode, cx: &mut VisualTestContext) {
    board.update(cx, |board, cx| board.set_mode(mode, cx));
}

/// Makes every read and write of a layout fail until `unblock`.
fn block(dir: &tempfile::TempDir) {
    let boards = dir.path().join("metadata/boards");
    std::fs::create_dir_all(&boards).unwrap();
    std::fs::rename(&boards, dir.path().join("boards-away")).unwrap();
    std::fs::write(&boards, "in the way").unwrap();
}

fn unblock(dir: &tempfile::TempDir) {
    let boards = dir.path().join("metadata/boards");
    std::fs::remove_file(&boards).unwrap();
    std::fs::rename(dir.path().join("boards-away"), &boards).unwrap();
}

fn saved_mode(dir: &tempfile::TempDir, folder: &str) -> String {
    Store::open(dir.path()).read_board(folder).unwrap().expect("a saved board").mode
}

/// Another program or device saves this layout.
fn save_elsewhere(dir: &tempfile::TempDir, stem: &str, mode: &str) {
    let library = Library::open(dir.path());
    let mut layout = library.read_board(stem).unwrap();
    layout.mode = mode.into();
    library.write_board(stem, &layout).unwrap();
}

fn conflicts(dir: &tempfile::TempDir) -> Vec<std::path::PathBuf> {
    Library::open(dir.path()).conflicts().unwrap()
}

fn reload(gallery: &Entity<Gallery>, cx: &mut VisualTestContext) {
    gallery.update(cx, |g, cx| g.reload_metadata(cx));
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(450));
    cx.run_until_parked();
}

#[gpui::test]
fn boards_that_cannot_be_saved_stay_open_until_a_retry_succeeds(cx: &mut TestAppContext) {
    let (dir, [first, second]) = library(["First", "Second"]);
    let (gallery, cx) = open(&dir, cx);
    let (_, floating) = float(&gallery, &first, cx);
    let docked = dock(&gallery, &second, cx);
    block(&dir);
    set_mode(&floating, Mode::Grid, cx);
    set_mode(&docked, Mode::Waterfall, cx);
    gallery.update(cx, |g, cx| {
        g.close_board(cx);
        assert!(g.board_open());
        g.set_view(View::All, cx);
        assert_eq!(g.query.view, View::Folder(second.clone()), "the view waits for its board");
        assert!(!g.finish_boards(cx));
        assert!(g.status.contains("Couldn't save board"), "{}", g.status);
        assert_eq!(g.live_boards(cx).len(), 2);
    });
    unblock(&dir);
    assert!(gallery.update(cx, |g, cx| g.finish_boards(cx)));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    gallery.read_with(cx, |g, _| assert!(!g.board_open() && g.floating.is_empty()));
    assert_eq!(saved_mode(&dir, &first), "grid");
    assert_eq!(saved_mode(&dir, &second), "masonry");
    assert!(conflicts(&dir).is_empty());
}

#[gpui::test]
fn finishing_closes_no_board_while_another_is_unsaved(cx: &mut TestAppContext) {
    let (dir, [first, second]) = library(["First", "Second"]);
    let (gallery, cx) = open(&dir, cx);
    float(&gallery, &first, cx);
    let docked = dock(&gallery, &second, cx);
    block(&dir);
    set_mode(&docked, Mode::Grid, cx);
    assert!(!gallery.update(cx, |g, cx| g.finish_boards(cx)));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2, "the floating board had nothing to save, but the user is staying");
}

#[gpui::test]
fn a_floating_window_does_not_close_over_unsaved_changes(cx: &mut TestAppContext) {
    let (dir, [folder]) = library(["Folder"]);
    let (gallery, cx) = open(&dir, cx);
    let (window, board) = float(&gallery, &folder, cx);
    block(&dir);
    set_mode(&board, Mode::Grid, cx);
    let mut floating = VisualTestContext::from_window(window, cx);
    assert!(!floating.simulate_close());
    floating.simulate_keystrokes("ctrl-w");
    assert_eq!(cx.windows().len(), 2);
    board.read_with(cx, |board, _| assert!(board.save_error().is_some(), "the window's bar says why"));
    unblock(&dir);
    floating.simulate_keystrokes("ctrl-w");
    assert_eq!(cx.windows().len(), 1);
    assert_eq!(saved_mode(&dir, &folder), "grid");
}

#[gpui::test]
fn a_layout_changed_elsewhere_wins_and_the_draft_is_kept_once(cx: &mut TestAppContext) {
    let (dir, [folder]) = library(["Folder"]);
    let (gallery, cx) = open(&dir, cx);
    let board = dock(&gallery, &folder, cx);
    set_mode(&board, Mode::Grid, cx);
    save_elsewhere(&dir, "Folder", "free");
    set_mode(&board, Mode::Waterfall, cx);
    board.read_with(cx, |board, _| assert_eq!(board.mode(), Mode::Free, "the board shows what is on disk"));
    gallery.read_with(cx, |g, _| assert!(g.status.contains("your version is in"), "{}", g.status));
    assert!(gallery.update(cx, |g, cx| g.finish_boards(cx)), "a draft kept in a copy isn't lost");
    let copies = conflicts(&dir);
    assert_eq!(copies.len(), 1);
    assert!(std::fs::read_to_string(&copies[0]).unwrap().contains("masonry"));
    assert_eq!(saved_mode(&dir, &folder), "free");
}

#[cfg(unix)]
#[gpui::test]
fn a_conflicting_draft_that_cannot_be_kept_stays_on_the_board(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;

    let (dir, [folder]) = library(["Folder"]);
    let (gallery, cx) = open(&dir, cx);
    let board = dock(&gallery, &folder, cx);
    set_mode(&board, Mode::Grid, cx);
    save_elsewhere(&dir, "Folder", "free");
    let boards = dir.path().join("metadata/boards");
    let permit = |mode| std::fs::set_permissions(&boards, std::fs::Permissions::from_mode(mode)).unwrap();
    permit(0o555);
    if std::fs::write(boards.join("probe"), "").is_ok() {
        return; // Root writes regardless.
    }
    set_mode(&board, Mode::Waterfall, cx);
    reload(&gallery, cx);
    board.read_with(cx, |board, _| assert_eq!(board.mode(), Mode::Waterfall, "a reload doesn't discard it either"));
    assert!(!gallery.update(cx, |g, cx| g.finish_boards(cx)));
    permit(0o755);
    assert!(gallery.update(cx, |g, cx| g.finish_boards(cx)));
    assert_eq!(conflicts(&dir).len(), 1);
    assert_eq!(saved_mode(&dir, &folder), "free");
}

#[gpui::test]
fn reloading_keeps_unsaved_changes_that_conflict(cx: &mut TestAppContext) {
    let (dir, [folder]) = library(["Folder"]);
    let (gallery, cx) = open(&dir, cx);
    let board = dock(&gallery, &folder, cx);
    set_mode(&board, Mode::Grid, cx);
    block(&dir);
    set_mode(&board, Mode::Waterfall, cx);
    unblock(&dir);
    save_elsewhere(&dir, "Folder", "free");
    reload(&gallery, cx);
    board.read_with(cx, |board, _| assert_eq!(board.mode(), Mode::Free));
    let copies = conflicts(&dir);
    assert_eq!(copies.len(), 1);
    assert!(std::fs::read_to_string(&copies[0]).unwrap().contains("masonry"));
}

#[gpui::test]
fn a_folder_has_one_board_wherever_it_is_opened(cx: &mut TestAppContext) {
    let (dir, [folder]) = library(["Folder"]);
    let (gallery, cx) = open(&dir, cx);
    let (_, board) = float(&gallery, &folder, cx);
    let (_, again) = float(&gallery, &folder, cx);
    assert_eq!(board, again);
    assert_eq!(cx.windows().len(), 2, "floating it again only raises its window");
    block(&dir);
    set_mode(&board, Mode::Grid, cx);
    let docked = dock(&gallery, &folder, cx);
    assert_eq!(board, docked, "opening it in the gallery brings the floating one back");
    assert_eq!(cx.windows().len(), 1);
    docked.read_with(cx, |board, _| assert_eq!(board.mode(), Mode::Grid, "with what wasn't saved yet"));
    gallery.update(cx, |g, cx| g.float_board(cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    gallery.read_with(cx, |g, _| assert!(g.status.contains("Couldn't save board"), "{}", g.status));
    unblock(&dir);
    assert!(gallery.update(cx, |g, cx| g.finish_boards(cx)));
    assert_eq!(saved_mode(&dir, &folder), "grid");
    assert!(conflicts(&dir).is_empty());
}

#[gpui::test]
fn docking_does_not_replace_a_board_that_cannot_be_saved(cx: &mut TestAppContext) {
    let (dir, [first, second]) = library(["First", "Second"]);
    let (gallery, cx) = open(&dir, cx);
    let (window, floating) = float(&gallery, &first, cx);
    let docked = dock(&gallery, &second, cx);
    block(&dir);
    set_mode(&docked, Mode::Grid, cx);
    let dock_floating = |cx: &mut VisualTestContext| {
        window
            .update(cx, |view, window, cx| {
                let overlay = view.downcast::<crate::app::overlay::Overlay>().unwrap();
                overlay.update(cx, |overlay, cx| overlay.dock(window, cx));
            })
            .unwrap();
        cx.run_until_parked();
    };
    dock_floating(cx);
    assert_eq!(cx.windows().len(), 2);
    gallery.read_with(cx, |g, _| assert_eq!(g.board.as_ref(), Some(&docked)));
    unblock(&dir);
    dock_floating(cx);
    assert_eq!(cx.windows().len(), 1);
    gallery.read_with(cx, |g, _| {
        assert_eq!(g.board.as_ref(), Some(&floating));
        assert_eq!(g.query.view, View::Folder(first.clone()));
    });
    assert_eq!(saved_mode(&dir, &second), "grid");
}

#[gpui::test]
fn deleting_a_folder_closes_the_boards_in_it_and_no_others(cx: &mut TestAppContext) {
    let (dir, [parent, child, other]) = library(["Parent", "Child", "Other"]);
    let store = Store::open(dir.path());
    let folders = catalog::load(dir.path(), None).unwrap().folders;
    store.set_folder_parent(folders.iter().find(|f| f.id == child).unwrap(), Some(&parent)).unwrap();
    let (gallery, cx) = open(&dir, cx);
    let (_, kept) = float(&gallery, &other, cx);
    let (_, unsaved) = float(&gallery, &child, cx);
    dock(&gallery, &parent, cx);
    block(&dir);
    set_mode(&unsaved, Mode::Grid, cx);
    unblock(&dir);
    gallery.update(cx, |g, cx| {
        g.ask(Confirm::DeleteFolder(parent.clone()), cx);
        g.run_confirmed(cx);
        assert_eq!(g.status.as_ref(), "Folder deleted");
        assert_eq!(g.live_boards(cx), [kept]);
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);

    // The same when another program deletes the folder.
    store.delete_folders(&[other]).unwrap();
    reload(&gallery, cx);
    assert_eq!(cx.windows().len(), 1);
    gallery.update(cx, |g, cx| assert!(g.live_boards(cx).is_empty() && g.finish_boards(cx)));
}

#[gpui::test]
fn finishing_from_within_a_floating_window_does_not_skip_its_board(cx: &mut TestAppContext) {
    let (dir, [folder]) = library(["Folder"]);
    let (gallery, cx) = open(&dir, cx);
    let (window, _) = float(&gallery, &folder, cx);
    let finish = |cx: &mut gpui::App| gallery.update(cx, |g, cx| g.finish_boards(cx));
    assert!(!window.update(cx, |_, _, cx| finish(cx)).unwrap());
    assert_eq!(cx.windows().len(), 2);
    assert!(cx.update(|_, cx| finish(cx)));
    assert_eq!(cx.windows().len(), 1);
}

#[gpui::test]
fn changes_that_can_never_be_saved_are_lost_only_on_request(cx: &mut TestAppContext) {
    let (dir, [first, second, third]) = library(["First", "Second", "Third"]);
    let (gallery, cx) = open(&dir, cx);
    let (_, saved) = float(&gallery, &first, cx);
    let (window, floating) = float(&gallery, &second, cx);
    let docked = dock(&gallery, &third, cx);
    let asked = |cx: &mut VisualTestContext| {
        gallery.read_with(cx, |g, _| match g.confirmation() {
            Some(Confirm::DiscardBoards(boards)) => boards.clone(),
            _ => Vec::new(),
        })
    };
    block(&dir);
    set_mode(&floating, Mode::Grid, cx);
    set_mode(&docked, Mode::Grid, cx);

    // Closing asks, and neither key that dismisses the question discards anything.
    for key in ["enter", "escape"] {
        cx.simulate_keystrokes("escape");
        assert_eq!(asked(cx), std::slice::from_ref(&docked));
        cx.simulate_keystrokes(key);
        assert!(asked(cx).is_empty());
        docked.read_with(cx, |board, _| assert!(board.is_changed()));
        gallery.read_with(cx, |g, _| assert_eq!(g.board.as_ref(), Some(&docked)));
    }
    VisualTestContext::from_window(window, cx).simulate_keystrokes("ctrl-w");
    assert_eq!(asked(cx), std::slice::from_ref(&floating));

    // Leaving asks about both, and discarding them leaves the saved board alone.
    assert!(!gallery.update(cx, |g, cx| g.finish_boards(cx)));
    assert_eq!(asked(cx), [docked, floating]);
    gallery.update(cx, |g, cx| {
        g.run_confirmed(cx);
        assert_eq!(g.live_boards(cx), [saved]);
        assert_eq!(g.status.as_ref(), "Unsaved board changes discarded");
        assert!(g.finish_boards(cx), "nothing is in the way of leaving any more");
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
}

#[gpui::test]
fn discarding_saves_what_can_be_saved_by_then(cx: &mut TestAppContext) {
    let (dir, [folder]) = library(["Folder"]);
    let (gallery, cx) = open(&dir, cx);
    let board = dock(&gallery, &folder, cx);
    block(&dir);
    set_mode(&board, Mode::Grid, cx);
    gallery.update(cx, |g, cx| g.close_board(cx));
    unblock(&dir);
    gallery.update(cx, |g, cx| g.run_confirmed(cx));
    gallery.read_with(cx, |g, _| assert!(g.board_open()));
    assert_eq!(saved_mode(&dir, &folder), "grid");
}
