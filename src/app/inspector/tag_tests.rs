//! The two parts of a tag chip, clicked where they are drawn: its name filters, its × removes.

use gpui::{Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext};
use second_media_brain::{
    catalog,
    query::{View, tag_search},
    store::Store,
};
use second_media_brain_core::Library;

use crate::app::{Confirm, Gallery, board::Mode, input_bindings, tests::color_pictures};

/// Three pictures, item0 to item2, with these tags.
fn tagged(tags: [&[&str]; 3]) -> tempfile::TempDir {
    let dir = color_pictures(&[("Red", [230, 12, 16]), ("Green", [20, 180, 60]), ("Blue", [21, 78, 201])]);
    let library = Library::open(dir.path());
    for (name, tags) in ["Red", "Green", "Blue"].into_iter().zip(tags) {
        let mut item = library.read_item(&format!("{name}.png")).unwrap();
        item.tags = tags.iter().map(|tag| tag.to_string()).collect();
        library.update_item(&item).unwrap();
    }
    dir
}

fn saved_tags(dir: &tempfile::TempDir) -> [Vec<String>; 3] {
    let library = Library::open(dir.path());
    ["Red.png", "Green.png", "Blue.png"].map(|file| library.read_item(file).unwrap().tags)
}

fn open<'a>(dir: &tempfile::TempDir, cx: &'a mut TestAppContext) -> (Entity<Gallery>, &'a mut VisualTestContext) {
    cx.update(|cx| cx.bind_keys(input_bindings()));
    let catalog = catalog::load(dir.path(), None).unwrap();
    let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (gallery, cx)
}

fn select(gallery: &Entity<Gallery>, ids: &[&str], cx: &mut VisualTestContext) {
    gallery.update(cx, |g, cx| g.set_selection(ids.iter().map(|id| id.to_string()).collect(), cx));
    cx.run_until_parked();
}

fn center(selector: &'static str, cx: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
    cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector}")).center()
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let at = center(selector, cx);
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn shown(gallery: &Entity<Gallery>, cx: &mut VisualTestContext) -> Vec<String> {
    let mut ids: Vec<_> =
        gallery.read_with(cx, |g, _| (0..g.shown.len()).map(|place| g.shown_tile(place).id.clone()).collect());
    ids.sort();
    ids
}

fn assert_shows_tag(gallery: &Entity<Gallery>, tag: &str, ids: &[&str], cx: &mut VisualTestContext) {
    gallery.read_with(cx, |g, _| {
        assert_eq!(g.query.view, View::All);
        assert_eq!(g.query.text.to_lowercase(), tag_search(tag).to_lowercase());
        assert!(!g.query.regex);
        assert_eq!(g.query.filters(), 0);
        assert!(!g.selection.is_empty());
        assert!(g.selection.iter().all(|id| g.place(id).is_some()));
    });
    assert_eq!(shown(gallery, cx), ids);
}

fn assert_gallery_has_keyboard(gallery: &Entity<Gallery>, cx: &mut VisualTestContext) {
    gallery.update_in(cx, |g, window, _| assert!(g.focus.is_focused(window)));
}

#[gpui::test]
fn a_chip_name_filters_by_the_exact_tag_and_keeps_it(cx: &mut TestAppContext) {
    // Decomposed and precomposed spellings are one tag; a longer tag is another.
    let dir = tagged([&["Cafe\u{301}"], &["CAF\u{c9}"], &["caf\u{e9} noir"]]);
    let before = saved_tags(&dir);
    let (gallery, cx) = open(&dir, cx);
    select(&gallery, &["item0"], cx);
    let notes = gallery.read_with(cx, |g, cx| g.inspector.read(cx).notes_input());
    notes.update_in(cx, |notes, window, cx| notes.focus(window, cx));
    cx.run_until_parked();
    cx.simulate_input("warm");
    click("tag-show-0", cx);
    assert_shows_tag(&gallery, "caf\u{e9}", &["item0", "item1"], cx);
    assert_gallery_has_keyboard(&gallery, cx);
    assert_eq!(saved_tags(&dir), before);
    assert!(cx.debug_bounds("tag-show-0").is_some(), "search keeps the matching selection's chips visible");
    let notes = ["Red.png", "Green.png"].map(|file| Library::open(dir.path()).read_item(file).unwrap().notes);
    assert_eq!(notes, [Some("warm".into()), None], "the note typed before the click stays with its item");
}

#[gpui::test]
fn clicking_a_branch_starts_a_fresh_editable_search_and_x_only_removes_the_explicit_tag(cx: &mut TestAppContext) {
    let dir = tagged([&["Art/Soft light", "Art/Soft light/Sky"], &["art/soft light/Sea"], &["Art/Soft lights"]]);
    let (gallery, cx) = open(&dir, cx);
    gallery.update(cx, |g, cx| {
        g.set_query(
            |q| {
                q.view = View::Tag("Art".into());
                q.regex = true;
                q.text = "^Red".into();
                q.kinds.push("image".into());
            },
            cx,
        );
    });
    select(&gallery, &["item0"], cx);
    click("tag-show-0", cx);
    assert_shows_tag(&gallery, "Art/Soft light", &["item0", "item1"], cx);
    gallery.read_with(cx, |g, _| assert_eq!(g.query.text, r#"#"Art/Soft light""#));
    click("tag-remove-0", cx);
    assert_eq!(saved_tags(&dir)[0], ["Art/Soft light/Sky"]);
    assert_eq!(shown(&gallery, cx), ["item0", "item1"]);
    cx.simulate_keystrokes("ctrl-f escape");
    cx.run_until_parked();
    assert_eq!(shown(&gallery, cx), ["item0", "item1", "item2"]);
}

#[gpui::test]
fn nested_tag_rows_collapse_independently_and_select_the_whole_path(cx: &mut TestAppContext) {
    let dir = tagged([&["Art/Red"], &["art/Blue"], &["Artist"]]);
    let (gallery, cx) = open(&dir, cx);
    assert!(center("tag-row-1", cx).y > center("tag-row-0", cx).y);
    click("tag-toggle-0", cx);
    assert!(cx.debug_bounds("tag-row-1").is_none());
    assert!(cx.debug_bounds("tag-row-3").is_some());
    assert_eq!(shown(&gallery, cx).len(), 3);
    click("tag-row-0", cx);
    assert_eq!(shown(&gallery, cx), ["item0", "item1"]);
    click("tag-toggle-0", cx);
    click("tag-row-1", cx);
    assert_eq!(shown(&gallery, cx), ["item1"]);
    gallery.read_with(cx, |g, _| assert_eq!(g.query.view, View::Tag("art/Blue".into())));
}

#[gpui::test]
fn entering_a_nested_tag_saves_one_path_and_rejects_an_overlong_draft(cx: &mut TestAppContext) {
    let dir = tagged([&[], &[], &[]]);
    let (gallery, cx) = open(&dir, cx);
    select(&gallery, &["item0"], cx);
    let input = gallery.read_with(cx, |g, cx| g.inspector.read(cx).tag.clone());
    input.update_in(cx, |field, window, cx| field.focus(window, cx));
    cx.simulate_input("#Art / Color / Blue");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(saved_tags(&dir)[0], ["Art/Color/Blue"]);
    gallery.read_with(cx, |g, _| assert_eq!(g.tag_tree.rows(|_| true), [(0, 0), (1, 1), (2, 2)]));
    let long = format!("Art/{}", "x".repeat(256));
    input.update_in(cx, |field, window, cx| field.focus(window, cx));
    cx.simulate_input(&long);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    input.read_with(cx, |field, _| assert_eq!(field.text(), long));
    assert_eq!(saved_tags(&dir)[0], ["Art/Color/Blue"]);
}

#[gpui::test]
fn a_chip_x_removes_only_its_tag_from_the_one_item(cx: &mut TestAppContext) {
    let dir = tagged([&["one", "two"], &["one"], &[]]);
    let (gallery, cx) = open(&dir, cx);
    select(&gallery, &["item0"], cx);
    click("tag-remove-0", cx);
    assert_eq!(saved_tags(&dir), [vec!["two".to_string()], vec!["one".into()], vec![]]);
    gallery.read_with(cx, |g, _| {
        assert_eq!(g.query.view, View::All);
        assert_eq!(g.single().unwrap().id, "item0");
    });
    assert_gallery_has_keyboard(&gallery, cx);
}

#[gpui::test]
fn with_several_items_the_name_filters_and_the_x_removes_from_all_selected(cx: &mut TestAppContext) {
    let dir = tagged([&["one", "two"], &["ONE"], &["one"]]);
    let before = saved_tags(&dir);
    let (gallery, cx) = open(&dir, cx);
    select(&gallery, &["item0", "item1"], cx);
    let chips = ["tag-show-0", "tag-show-1", "tag-show-2"].map(|chip| cx.debug_bounds(chip).is_some());
    assert_eq!(chips, [true, true, false], "one chip per tag");
    // The order of a set's chips isn't fixed: these two share the only one.
    select(&gallery, &["item1", "item2"], cx);
    click("tag-show-0", cx);
    assert_shows_tag(&gallery, "one", &["item0", "item1", "item2"], cx);
    assert_gallery_has_keyboard(&gallery, cx);
    assert_eq!(saved_tags(&dir), before);

    select(&gallery, &["item1", "item2"], cx);
    click("tag-remove-0", cx);
    assert_eq!(saved_tags(&dir), [vec!["one".to_string(), "two".into()], vec![], vec![]]);
    assert_gallery_has_keyboard(&gallery, cx);
}

#[gpui::test]
fn a_long_tag_leaves_its_x_in_reach(cx: &mut TestAppContext) {
    let long = "a very long tag ".repeat(12);
    let dir = tagged([&[&long, "one"], &[], &[]]);
    let (gallery, cx) = open(&dir, cx);
    select(&gallery, &["item0"], cx);
    let [show, remove, next] =
        ["tag-show-0", "tag-remove-0", "tag-show-1"].map(|selector| cx.debug_bounds(selector).unwrap());
    let window = cx.update(|window, _| window.viewport_size().width);
    assert!(show.right() <= remove.left() && remove.right() < window, "{show:?} {remove:?}");
    assert_eq!(show.size.height, next.size.height, "a chip is one line");
    click("tag-remove-0", cx);
    assert_eq!(saved_tags(&dir)[0], ["one"]);
}

#[gpui::test]
fn a_double_click_on_an_x_removes_one_tag(cx: &mut TestAppContext) {
    let dir = tagged([&["one", "two", "six"], &[], &[]]);
    let (gallery, cx) = open(&dir, cx);
    select(&gallery, &["item0"], cx);
    let position = center("tag-remove-0", cx);
    for click_count in [1, 2] {
        let (button, modifiers) = (MouseButton::Left, Modifiers::none());
        cx.simulate_event(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false });
        cx.simulate_event(MouseUpEvent { button, position, modifiers, click_count });
        cx.run_until_parked();
        assert!(cx.debug_bounds("tag-remove-0").unwrap().contains(&position), "the next × is under the pointer");
    }
    assert_eq!(saved_tags(&dir)[0], ["two", "six"]);
}

#[gpui::test]
fn an_x_released_over_a_new_selection_removes_nothing(cx: &mut TestAppContext) {
    let dir = tagged([&["one"], &["one"], &["two"]]);
    let before = saved_tags(&dir);
    let (gallery, cx) = open(&dir, cx);
    for next in ["item1", "item2"] {
        select(&gallery, &["item0"], cx);
        let at = center("tag-remove-0", cx);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        select(&gallery, &[next], cx);
        assert!(cx.debug_bounds("tag-remove-0").unwrap().contains(&at));
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(saved_tags(&dir), before);
    }
}

#[gpui::test]
fn filtering_closes_the_preview(cx: &mut TestAppContext) {
    let dir = tagged([&["one"], &["one"], &[]]);
    let (gallery, cx) = open(&dir, cx);
    gallery.update_in(cx, |g, window, cx| g.open_viewer("item0", window, cx));
    cx.run_until_parked();
    // The preview covers the inspector, so there is no chip to click.
    let inspector = gallery.read_with(cx, |g, _| g.inspector.clone());
    inspector.update_in(cx, |inspector, window, cx| inspector.show_tag("one", window, cx));
    cx.run_until_parked();
    gallery.read_with(cx, |g, _| assert!(g.viewer.is_none()));
    assert_shows_tag(&gallery, "one", &["item0", "item1"], cx);
    assert_gallery_has_keyboard(&gallery, cx);
}

#[gpui::test]
fn filtering_saves_and_closes_a_board_but_never_loses_one_that_cannot_be_saved(cx: &mut TestAppContext) {
    let dir = tagged([&["one"], &["one"], &[]]);
    let folder = Store::open(dir.path()).create_folder("Lighting", None).unwrap().id;
    let library = Library::open(dir.path());
    let mut item = library.read_item("Red.png").unwrap();
    item.folders.push(folder.clone());
    library.update_item(&item).unwrap();
    let before = saved_tags(&dir);
    let (gallery, cx) = open(&dir, cx);
    let view = View::Folder(folder.clone());
    gallery.update(cx, |g, cx| {
        g.set_view(view.clone(), cx);
        g.toggle_board(cx);
    });
    cx.run_until_parked();
    let board = gallery.read_with(cx, |g, _| g.board.clone().unwrap());
    select(&gallery, &["item0"], cx);
    // A file where the layouts go makes every write of one fail.
    let (boards, away) = (dir.path().join("metadata/boards"), dir.path().join("boards-away"));
    std::fs::create_dir_all(&boards).unwrap();
    std::fs::rename(&boards, &away).unwrap();
    std::fs::write(&boards, "in the way").unwrap();
    board.update(cx, |board, cx| board.set_mode(Mode::Grid, cx));
    click("tag-show-0", cx);
    gallery.read_with(cx, |g, _| {
        assert!(g.board.as_ref() == Some(&board));
        assert!(matches!(g.confirmation(), Some(Confirm::DiscardBoards(_))));
        assert_eq!(g.query.view, view);
        assert_eq!(g.single().unwrap().id, "item0");
    });
    assert_gallery_has_keyboard(&gallery, cx);
    cx.simulate_keystrokes("escape");
    gallery.read_with(cx, |g, _| assert!(g.board_open() && g.confirmation().is_none()));

    std::fs::remove_file(&boards).unwrap();
    std::fs::rename(&away, &boards).unwrap();
    click("tag-show-0", cx);
    gallery.read_with(cx, |g, _| assert!(!g.board_open()));
    assert_shows_tag(&gallery, "one", &["item0", "item1"], cx);
    assert_gallery_has_keyboard(&gallery, cx);
    assert_eq!(Store::open(dir.path()).read_board(&folder).unwrap().unwrap().mode, "grid");
    assert_eq!(saved_tags(&dir), before);
}
