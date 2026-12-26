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
