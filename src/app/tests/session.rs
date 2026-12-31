use super::*;
use second_media_brain::query::View;

#[gpui::test]
fn a_filter_scopes_exports_and_trash_even_when_nothing_matches(cx: &mut TestAppContext) {
    let dir = color_pictures(&[("Red", [255, 0, 0]), ("Blue", [0, 0, 255])]);
    let library = Library::open(dir.path());
    let out = tempfile::tempdir().unwrap();
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("ctrl-a ctrl-f");
    cx.simulate_input("Red");
    cx.simulate_keystrokes("enter ctrl-e");
    cx.simulate_path_prompt_response(|_| Some(vec![out.path().to_owned()]));
    cx.run_until_parked();
    let folder = std::fs::read_dir(out.path()).unwrap().next().unwrap().unwrap().path();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["items"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["items"][0]["name"], "Red");
    cx.simulate_keystrokes("delete");
    assert!(library.read_item("Red.png").unwrap().trashed.is_some());
    assert!(library.read_item("Blue.png").unwrap().trashed.is_none());
    gallery.update(cx, |g, cx| {
        g.set_view(View::Trash, cx);
        g.select_only("item0", cx);
        g.set_search("no match".into(), cx);
    });
    cx.simulate_keystrokes("delete enter");
    gallery.read_with(cx, |g, _| {
        assert!(g.confirm.is_none());
        assert!(g.selection.is_empty());
        assert!(g.anchor.is_none());
    });
    assert!(dir.path().join("files/Red.png").exists());
}

#[gpui::test]
fn switching_libraries_rejects_a_late_export_destination(cx: &mut TestAppContext) {
    let first = color_pictures(&[("First", [255, 0, 0])]);
    let second = color_pictures(&[("Second", [0, 255, 0])]);
    let out = tempfile::tempdir().unwrap();
    let (root, cx) = open(&first, cx);
    let gallery = gallery(&root, cx);
    gallery.update(cx, |g, _| g.session.opening = true);
    cx.simulate_keystrokes("ctrl-a ctrl-e");
    assert!(!cx.did_prompt_for_paths());
    gallery.update(cx, |g, _| g.session.opening = false);
    cx.simulate_keystrokes("ctrl-e");
    assert!(cx.did_prompt_for_paths());
    gallery.update_in(cx, |g, window, cx| g.switch_library(catalog::load(second.path(), None).unwrap(), window, cx));
    cx.simulate_path_prompt_response(|_| Some(vec![out.path().to_owned()]));
    cx.run_until_parked();
    assert_eq!(names(&gallery, cx), ["Second"]);
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
}

#[gpui::test]
fn switching_resets_filters_and_rejects_late_import_dialogs(cx: &mut TestAppContext) {
    let first = library(&["First"]);
    let second = library(&["Second"]);
    let (root, cx) = open(&first, cx);
    let gallery = gallery(&root, cx);
    let image = first.path().join("test.png");
    std::fs::write(&image, png()).unwrap();
    gallery.update(cx, |g, cx| {
        g.set_query(
            |q| {
                q.min_rating = 5;
                q.kinds.push("image".into());
            },
            cx,
        );
        g.import_dialog(cx);
    });
    assert!(cx.did_prompt_for_paths());
    gallery.update_in(cx, |g, window, cx| g.switch_library(catalog::load(second.path(), None).unwrap(), window, cx));
    cx.simulate_path_prompt_response(|_| Some(vec![image]));
    cx.run_until_parked();
    assert_eq!(names(&gallery, cx), ["Second"]);
    assert_eq!(Library::open(second.path()).items().unwrap().len(), 1);
    gallery.read_with(cx, |g, _| assert!(!g.query.is_filtered()));
}

#[gpui::test]
fn a_bulk_rating_keeps_its_targets_while_browsing_and_blocks_overlapping_writes(cx: &mut TestAppContext) {
    let labels: Vec<_> = (0..70).map(|i| format!("Study {i}")).collect();
    let dir = library(&labels.iter().map(String::as_str).collect::<Vec<_>>());
    let other = library(&["Other"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    gallery.update_in(cx, |g, window, cx| {
        g.select_all(cx);
        g.rate(3, cx);
        assert!(g.session.saving_items);
        g.set_search("Study 28".into(), cx);
        g.trash_selection(cx);
        g.switch_library(catalog::load(other.path(), None).unwrap(), window, cx);
        assert_eq!(g.library_path(), dir.path());
        assert_eq!(g.shown.len(), 1);
    });
    cx.run_until_parked();
    gallery.read_with(cx, |g, _| {
        assert!(!g.session.saving_items);
        assert_eq!(g.single().unwrap().name, "Study 28");
    });
    let items = catalog::load(dir.path(), None).unwrap().tiles;
    assert_eq!(items.len(), 70);
    assert!(items.iter().all(|tile| tile.rating == 3 && tile.trashed.is_none()));
}

#[gpui::test]
fn closing_shortcuts_from_the_backdrop_returns_keyboard_focus(cx: &mut TestAppContext) {
    let dir = library(&["First", "Second"]);
    let (root, cx) = open(&dir, cx);
    let gallery = gallery(&root, cx);
    cx.simulate_keystrokes("shift-/");
    cx.run_until_parked();
    gallery.read_with(cx, |g, _| assert!(g.dialog.is_some()));
    cx.simulate_click(gpui::point(gpui::px(12.), gpui::px(12.)), gpui::Modifiers::none());
    cx.simulate_keystrokes("ctrl-a");
    gallery.read_with(cx, |g, _| {
        assert!(g.dialog.is_none());
        assert_eq!(g.selection.len(), 2);
    });
}
