//! Text typed over an item's name or notes or a folder's name, kept from the first keystroke until it is saved or
//! cancelled. A draft that can't be written stays here, to be tried again.

use gpui::Context;
use second_media_brain::{
    catalog::{Folder, Tile},
    query::View,
    store::Field,
};

use super::Gallery;

/// What a draft replaces, by item or folder id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    Name(String),
    Notes(String),
    FolderName(String),
}

#[derive(Debug, Clone)]
pub(super) struct Draft {
    pub target: Target,
    /// The saved text it was typed over. If the disk holds another by now, the store reports a conflict instead of
    /// overwriting it, even when the gallery has reloaded meanwhile.
    pub base: String,
    pub text: String,
}

/// The inspector's drafts, oldest first. One that failed to save outlives the selection it was typed in.
#[derive(Default)]
pub(super) struct Drafts {
    pending: Vec<Draft>,
    /// Whether the last attempt to save left a draft behind.
    pub failed: bool,
}

impl Drafts {
    pub fn text(&self, target: &Target) -> Option<&str> {
        self.pending.iter().find(|draft| draft.target == *target).map(|draft| draft.text.as_str())
    }

    pub fn edit(&mut self, target: Target, base: &str, text: String) {
        match self.pending.iter_mut().find(|draft| draft.target == target) {
            Some(draft) => draft.text = text,
            None => self.pending.push(Draft { target, base: base.to_string(), text }),
        }
    }

    pub fn discard(&mut self, target: &Target) {
        self.pending.retain(|draft| draft.target != *target);
        self.failed &= !self.pending.is_empty();
    }

    /// Whether nothing is left to save for the target.
    pub fn save(&mut self, target: &Target, gallery: &mut Gallery, cx: &mut Context<Gallery>) -> bool {
        let Some(draft) = self.pending.iter().find(|draft| draft.target == *target) else { return true };
        let saved = gallery.save_draft(draft, cx);
        if saved {
            self.discard(target);
        } else {
            self.failed = true;
        }
        saved
    }

    /// Tries every draft, and returns the first that couldn't be saved.
    fn save_all(&mut self, gallery: &mut Gallery, cx: &mut Context<Gallery>) -> Option<Target> {
        self.pending.retain(|draft| !gallery.save_draft(draft, cx));
        self.failed = !self.pending.is_empty();
        self.pending.first().map(|draft| draft.target.clone())
    }
}

fn text_of(tile: &mut Tile, field: Field) -> &mut String {
    if field == Field::Name { &mut tile.name } else { &mut tile.notes }
}

/// Whether nothing would be lost by dropping the draft: the store wrote it to a conflict file, or the disk already
/// holds the same text. Trying again would only make another copy.
fn kept_by_store(err: &anyhow::Error) -> bool {
    let message = err.to_string();
    ["; your draft is in ", "; your version is in ", "; reload metadata before editing again"]
        .iter()
        .any(|kept| message.contains(kept))
}

impl Gallery {
    /// Saves everything typed and not yet saved, wherever the keyboard is. False when something couldn't be written:
    /// it is kept and shown, so whatever would lose it (closing, opening another library) must not go on.
    ///
    /// Must not be called from an update of the inspector or the sidebar, which hold the drafts.
    pub(super) fn flush_edits(&mut self, cx: &mut Context<Self>) -> bool {
        // Saving needs this gallery, already being updated: take the drafts out rather than have the inspector do it.
        let inspector = self.inspector.clone();
        let mut drafts = inspector.update(cx, |inspector, _| std::mem::take(&mut inspector.drafts));
        let unsaved = drafts.save_all(self, cx);
        inspector.update(cx, |inspector, cx| {
            inspector.drafts = drafts;
            cx.notify();
        });
        let mut saved = unsaved.is_none();
        if let Some(target) = unsaved {
            // Closing a board can report a problem of its own; the draft's matters more here.
            let status = self.status.clone();
            self.show_target(&target, cx);
            self.status = status;
        }
        if let Some(rename) = self.sidebar.read(cx).draft(cx)
            && !self.save_draft(&rename, cx)
        {
            self.close_viewer(cx);
            if let Some(folder) = self.renaming.clone() {
                self.reveal_folder(&folder, cx);
            }
            saved = false;
        }
        cx.notify();
        saved
    }

    /// Brings the inspector field that holds a draft on screen, to correct it, try again or press Escape.
    fn show_target(&mut self, target: &Target, cx: &mut Context<Self>) {
        self.close_viewer(cx);
        self.details_hidden = false;
        match target {
            Target::Name(id) | Target::Notes(id) if self.tile(id).is_some() => self.select_only(id, cx),
            Target::FolderName(id) if self.folder(id).is_some() => {
                let view = View::Folder(id.clone());
                if self.query.view == view {
                    self.clear_selection(cx);
                } else {
                    self.set_view(view, cx);
                }
            }
            _ => {}
        }
    }

    /// Opens the sidebar and the folders around this one, so that its row is there.
    pub(super) fn reveal_folder(&mut self, folder: &str, cx: &mut Context<Self>) {
        self.sidebar_hidden = false;
        if let Some(at) = self.tree.find(folder) {
            let before = self.prefs.expanded.len();
            let ancestors = self.tree.ancestors(at);
            self.prefs.expanded.extend(ancestors.into_iter().map(|at| self.folders[at].id.clone()));
            if self.prefs.expanded.len() != before {
                self.save_prefs();
            }
        }
        cx.notify();
    }

    pub(super) fn saved_text(&self, target: &Target) -> Option<&str> {
        match target {
            Target::Name(id) => self.tile(id).map(|tile| tile.name.as_str()),
            Target::Notes(id) => self.tile(id).map(|tile| tile.notes.as_str()),
            Target::FolderName(id) => self.folder(id).map(|folder| folder.name.as_str()),
        }
    }

    /// False when the draft couldn't be written and must be kept.
    pub(super) fn save_draft(&mut self, draft: &Draft, cx: &mut Context<Self>) -> bool {
        let Draft { target, base, text } = draft;
        match target {
            Target::Name(id) => self.set_name(id, base, text, cx),
            Target::Notes(id) => self.set_notes(id, base, text, cx),
            Target::FolderName(id) => self.rename_folder(id, base, text, cx),
        }
    }

    pub(super) fn save_text(
        &mut self,
        id: &str,
        field: Field,
        base: &str,
        text: String,
        done: &'static str,
        cx: &mut Context<Self>,
    ) -> bool {
        cx.notify();
        let Some(mut before) = self.tile(id).cloned() else { return self.target_deleted() };
        let shown = text_of(&mut before, field);
        if text == base || text == *shown {
            return true;
        }
        *shown = base.to_string();
        match self.store.save(&[&before], field, |tile| text_of(tile, field).clone_from(&text)) {
            Ok(changed) => {
                for tile in changed {
                    if let Some(&at) = self.index.get(&tile.id) {
                        self.tiles[at] = tile;
                    }
                }
                self.status = done.into();
                // The click that ended the edit may be the first of a double click.
                let click = self.last_tile_click.take();
                self.refresh();
                self.last_tile_click = click;
                true
            }
            Err(err) => self.settle_failure(&err),
        }
    }

    pub(super) fn save_folder_name(&mut self, id: &str, base: &str, name: &str) -> bool {
        let Some(folder) = self.folder(id) else { return self.target_deleted() };
        if name == base || name == folder.name {
            return true;
        }
        let before = Folder { name: base.to_string(), ..folder.clone() };
        match self.store.rename_folder(&before, name) {
            Ok(name) => {
                if let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id) {
                    folder.name = name;
                }
                self.status = "Folder renamed".into();
                true
            }
            Err(err) => self.settle_failure(&err),
        }
    }

    /// Reports a failed save, and returns whether the draft is safe elsewhere.
    fn settle_failure(&mut self, err: &anyhow::Error) -> bool {
        let kept = kept_by_store(err);
        self.status = if kept {
            format!("{err:#}").into()
        } else {
            format!("Not saved, your text is kept: press Enter in its field to retry ({err:#})").into()
        };
        kept
    }

    /// An item or folder deleted for good takes its draft with it. A library that can't be reached is not this case:
    /// it fails to reload, and the gallery keeps the items it had.
    fn target_deleted(&mut self) -> bool {
        self.status = "What you were editing was deleted; its unsaved text is gone".into();
        true
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use second_media_brain::{catalog, query::View, store::Store};
    use second_media_brain_core::{Item, Library};

    use super::super::{Gallery, input::TextInput, input_bindings, tests::color_pictures};

    fn two_pictures() -> (tempfile::TempDir, Library) {
        let dir = color_pictures(&[("Red", [230, 12, 16]), ("Blue", [21, 78, 201])]);
        let library = Library::open(dir.path());
        (dir, library)
    }

    fn open<'a>(dir: &tempfile::TempDir, cx: &'a mut TestAppContext) -> (Entity<Gallery>, &'a mut VisualTestContext) {
        cx.update(|cx| cx.bind_keys(input_bindings()));
        let catalog = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(catalog, window, cx));
        // Fields only lose the keyboard in an active window.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        (gallery, cx)
    }

    fn select(gallery: &Entity<Gallery>, id: &str, cx: &mut VisualTestContext) {
        gallery.update(cx, |g, cx| g.select_only(id, cx));
        cx.run_until_parked();
    }

    fn notes(gallery: &Entity<Gallery>, cx: &mut VisualTestContext) -> Entity<TextInput> {
        gallery.read_with(cx, |g, cx| g.inspector.read(cx).notes_input())
    }

    fn name(gallery: &Entity<Gallery>, cx: &mut VisualTestContext) -> Entity<TextInput> {
        gallery.read_with(cx, |g, cx| g.inspector.read(cx).name_input())
    }

    fn rename_row(gallery: &Entity<Gallery>, cx: &mut VisualTestContext) -> Option<Entity<TextInput>> {
        gallery.read_with(cx, |g, cx| g.sidebar.read(cx).rename_input())
    }

    fn type_over(input: &Entity<TextInput>, text: &str, cx: &mut VisualTestContext) {
        input.update_in(cx, |input, window, cx| input.focus(window, cx));
        cx.run_until_parked();
        cx.simulate_input(text);
        cx.run_until_parked();
        assert_eq!(shown(input, cx), text);
    }

    fn shown(input: &Entity<TextInput>, cx: &mut VisualTestContext) -> String {
        input.read_with(cx, |input, _| input.text().to_string())
    }

    fn flush(gallery: &Entity<Gallery>, cx: &mut VisualTestContext) -> bool {
        let saved = gallery.update(cx, |g, cx| g.flush_edits(cx));
        cx.run_until_parked();
        saved
    }

    fn blur(gallery: &Entity<Gallery>, cx: &mut VisualTestContext) {
        gallery.update_in(cx, |g, window, cx| window.focus(&g.focus, cx));
        cx.run_until_parked();
    }

    fn reload(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(450));
        cx.run_until_parked();
    }

    /// Makes a record unreadable, which fails every edit of it, and returns what puts it back.
    fn break_record(dir: &tempfile::TempDir, record: &str) -> impl FnOnce() + use<> {
        let path = dir.path().join("metadata").join(record);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, "{").unwrap();
        move || std::fs::write(path, bytes).unwrap()
    }

    #[gpui::test]
    fn clicking_the_selected_tile_again_saves_the_draft(cx: &mut TestAppContext) {
        let (dir, library) = two_pictures();
        let (gallery, cx) = open(&dir, cx);
        select(&gallery, "item0", cx);
        let notes = notes(&gallery, cx);
        type_over(&notes, "warm light", cx);
        gallery.update_in(cx, |g, window, cx| {
            window.focus(&g.focus, cx);
            g.click_tile("item0", Modifiers::default(), cx);
        });
        cx.run_until_parked();
        assert_eq!(library.read_item("Red.png").unwrap().notes.as_deref(), Some("warm light"));
        assert_eq!(shown(&notes, cx), "warm light");
    }

    #[gpui::test]
    fn enter_saves_and_escape_restores_the_saved_text(cx: &mut TestAppContext) {
        let (dir, library) = two_pictures();
        let (gallery, cx) = open(&dir, cx);
        select(&gallery, "item0", cx);
        let (name, notes) = (name(&gallery, cx), notes(&gallery, cx));
        for (input, kept) in [(&name, "Sunset"), (&notes, "Keep this")] {
            type_over(input, kept, cx);
            cx.simulate_keystrokes("enter");
            type_over(input, "Changed my mind", cx);
            cx.simulate_keystrokes("escape");
            assert_eq!(shown(input, cx), kept);
        }
        type_over(&name, "   ", cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(shown(&name, cx), "Sunset", "a blank name is no name");
        assert!(flush(&gallery, cx));
        let saved = library.read_item("Red.png").unwrap();
        assert_eq!((saved.name.as_str(), saved.notes.as_deref()), ("Sunset", Some("Keep this")));
        cx.simulate_keystrokes("ctrl-a");
        gallery.read_with(cx, |g, _| assert_eq!(g.selection.len(), 2, "the gallery has the keyboard back"));
    }

    #[gpui::test]
    fn changing_the_selection_saves_to_the_item_that_was_edited(cx: &mut TestAppContext) {
        let (dir, library) = two_pictures();
        let (gallery, cx) = open(&dir, cx);
        select(&gallery, "item0", cx);
        let notes = notes(&gallery, cx);
        type_over(&notes, "about red", cx);
        select(&gallery, "item1", cx);
        assert_eq!(shown(&notes, cx), "", "a focused field still follows the selection");
        cx.simulate_input("about blue");
        gallery.update(cx, |g, cx| g.clear_selection(cx));
        cx.run_until_parked();
        assert_eq!(library.read_item("Red.png").unwrap().notes.as_deref(), Some("about red"));
        assert_eq!(library.read_item("Blue.png").unwrap().notes.as_deref(), Some("about blue"));
    }

    #[gpui::test]
    fn a_failed_save_keeps_the_draft_until_a_retry_works(cx: &mut TestAppContext) {
        let (dir, library) = two_pictures();
        let (gallery, cx) = open(&dir, cx);
        select(&gallery, "item0", cx);
        let notes = notes(&gallery, cx);
        let repair = break_record(&dir, "items/Red.png.json");
        type_over(&notes, "precious", cx);
        cx.simulate_keystrokes("enter");
        gallery.read_with(cx, |g, _| assert!(g.status.contains("Not saved"), "{}", g.status));
        select(&gallery, "item1", cx);
        assert_eq!(shown(&notes, cx), "");
        assert!(!flush(&gallery, cx));
        gallery.read_with(cx, |g, cx| {
            assert_eq!(g.single().unwrap().id, "item0", "the unsaved item is shown");
            assert!(g.inspector.read(cx).drafts.failed);
        });
        assert_eq!(shown(&notes, cx), "precious");
        repair();
        assert!(flush(&gallery, cx));
        assert_eq!(library.read_item("Red.png").unwrap().notes.as_deref(), Some("precious"));
        gallery.read_with(cx, |g, cx| assert!(!g.inspector.read(cx).drafts.failed));
    }

    #[gpui::test]
    fn escape_gives_up_a_draft_that_cannot_be_saved(cx: &mut TestAppContext) {
        let (dir, _) = two_pictures();
        let (gallery, cx) = open(&dir, cx);
        select(&gallery, "item0", cx);
        let notes = notes(&gallery, cx);
        let _repair = break_record(&dir, "items/Red.png.json");
        type_over(&notes, "never mind", cx);
        cx.simulate_keystrokes("enter escape");
        assert_eq!(shown(&notes, cx), "");
        assert!(flush(&gallery, cx));
    }

    #[gpui::test]
    fn a_draft_never_overwrites_a_change_reloaded_meanwhile(cx: &mut TestAppContext) {
        let (dir, library) = two_pictures();
        let original = library.read_item("Red.png").unwrap();
        let (gallery, cx) = open(&dir, cx);
        select(&gallery, "item0", cx);
        let notes = notes(&gallery, cx);
        let _repair = break_record(&dir, "items/Red.png.json");
        type_over(&notes, "mine", cx);
        blur(&gallery, cx);
        library.update_item(&Item { notes: Some("theirs".into()), ..original }).unwrap();
        gallery.update(cx, |g, cx| g.reload_metadata(cx));
        reload(cx);
        gallery.read_with(cx, |g, _| assert_eq!(g.tile("item0").unwrap().notes, "theirs"));
        assert_eq!(shown(&notes, cx), "mine");
        assert!(flush(&gallery, cx), "a conflict copy keeps the draft");
        assert!(flush(&gallery, cx));
        assert_eq!(shown(&notes, cx), "theirs");
        assert_eq!(library.read_item("Red.png").unwrap().notes.as_deref(), Some("theirs"));
        let copies = library.conflicts().unwrap();
        assert_eq!(copies.len(), 1, "one copy, however often it is flushed");
        let copy: Item = serde_json::from_slice(&std::fs::read(&copies[0]).unwrap()).unwrap();
        assert_eq!(copy.notes.as_deref(), Some("mine"));
    }

    #[gpui::test]
    fn the_folder_field_saves_and_a_folder_conflict_keeps_one_copy(cx: &mut TestAppContext) {
        let (dir, library) = two_pictures();
        let store = Store::open(dir.path());
        let folder = store.create_folder("Ideas", None).unwrap();
        let (gallery, cx) = open(&dir, cx);
        gallery.update(cx, |g, cx| g.set_view(View::Folder(folder.id.clone()), cx));
        cx.run_until_parked();
        let field = gallery.read_with(cx, |g, cx| g.inspector.read(cx).folder_name_input());
        type_over(&field, "Dropped", cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(&field, cx), "Ideas");
        type_over(&field, "Light", cx);
        assert!(flush(&gallery, cx), "the field still has the keyboard");
        assert_eq!(library.folders().unwrap(), ["Light"]);

        type_over(&field, "Mine", cx);
        let renamed = catalog::load(dir.path(), None).unwrap().folders.remove(0);
        store.rename_folder(&renamed, "Theirs").unwrap();
        assert!(flush(&gallery, cx));
        assert!(flush(&gallery, cx));
        assert_eq!(library.folders().unwrap(), ["Theirs"]);
        assert_eq!(library.conflicts().unwrap().len(), 1);
    }

    #[gpui::test]
    fn a_sidebar_rename_saves_on_blur_and_flush_and_escape_drops_it(cx: &mut TestAppContext) {
        let (dir, library) = two_pictures();
        let folder = Store::open(dir.path()).create_folder("Ideas", None).unwrap();
        let (gallery, cx) = open(&dir, cx);
        for (typed, saved) in [("Blurred", "Blurred"), ("Flushed", "Flushed"), ("Escaped", "Flushed")] {
            gallery.update(cx, |g, cx| g.start_rename(&folder.id, cx));
            cx.run_until_parked();
            let row = rename_row(&gallery, cx).unwrap();
            type_over(&row, typed, cx);
            match typed {
                "Blurred" => blur(&gallery, cx),
                "Flushed" => assert!(flush(&gallery, cx)),
                _ => cx.simulate_keystrokes("escape"),
            }
            assert_eq!(library.folders().unwrap(), [saved]);
            assert!(rename_row(&gallery, cx).is_none());
            gallery.update_in(cx, |g, window, _| {
                assert!(g.renaming.is_none());
                assert_eq!(g.folder(&folder.id).unwrap().name, saved);
                assert!(g.focus.is_focused(window), "the gallery has the keyboard back");
            });
        }
    }

    #[gpui::test]
    fn a_failed_sidebar_rename_stays_open_until_saved(cx: &mut TestAppContext) {
        let (dir, library) = two_pictures();
        let store = Store::open(dir.path());
        let ideas = store.create_folder("Ideas", None).unwrap();
        let other = store.create_folder("Other", None).unwrap();
        let (gallery, cx) = open(&dir, cx);
        gallery.update(cx, |g, cx| g.start_rename(&ideas.id, cx));
        cx.run_until_parked();
        let row = rename_row(&gallery, cx).unwrap();
        type_over(&row, "Light", cx);
        let repair = break_record(&dir, "folders/Ideas.json");
        blur(&gallery, cx);
        assert!(!flush(&gallery, cx));
        gallery.update(cx, |g, cx| g.start_rename(&other.id, cx));
        cx.run_until_parked();
        gallery.read_with(cx, |g, _| assert_eq!(g.renaming.as_ref(), Some(&ideas.id)));
        assert_eq!(rename_row(&gallery, cx).as_ref(), Some(&row));
        assert_eq!(shown(&row, cx), "Light");
        repair();
        gallery.update(cx, |g, cx| g.start_rename(&other.id, cx));
        cx.run_until_parked();
        assert_eq!(library.folders().unwrap(), ["Light", "Other"]);
        gallery.read_with(cx, |g, _| assert_eq!(g.renaming.as_ref(), Some(&other.id)));
    }

    #[gpui::test]
    fn renaming_a_collapsed_subfolder_opens_the_folders_around_it(cx: &mut TestAppContext) {
        let (dir, _) = two_pictures();
        let store = Store::open(dir.path());
        let top = store.create_folder("Top", None).unwrap();
        let middle = store.create_folder("Middle", Some(&top.id)).unwrap();
        let leaf = store.create_folder("Leaf", Some(&middle.id)).unwrap();
        let (gallery, cx) = open(&dir, cx);
        gallery.update(cx, |g, cx| {
            g.sidebar_hidden = true;
            g.start_rename(&leaf.id, cx);
        });
        cx.run_until_parked();
        gallery.read_with(cx, |g, _| {
            assert!(!g.sidebar_hidden);
            assert!(g.prefs.expanded.contains(&top.id) && g.prefs.expanded.contains(&middle.id));
        });
        let row = rename_row(&gallery, cx).unwrap();
        type_over(&row, "Leaves", cx);
        cx.simulate_keystrokes("enter");
        gallery.read_with(cx, |g, _| assert_eq!(g.folder(&leaf.id).unwrap().name, "Leaves"));
    }

    #[gpui::test]
    fn deleting_what_a_draft_belongs_to_does_not_block_closing(cx: &mut TestAppContext) {
        let (dir, _) = two_pictures();
        let folder = Store::open(dir.path()).create_folder("Ideas", None).unwrap();
        let (gallery, cx) = open(&dir, cx);
        select(&gallery, "item0", cx);
        let _repair = break_record(&dir, "items/Red.png.json");
        type_over(&notes(&gallery, cx), "too late", cx);
        cx.simulate_keystrokes("enter");
        gallery.update(cx, |g, cx| g.start_rename(&folder.id, cx));
        cx.run_until_parked();
        type_over(&rename_row(&gallery, cx).unwrap(), "Too late", cx);
        assert!(!flush(&gallery, cx));
        gallery.update(cx, |g, cx| {
            g.tiles.retain(|tile| tile.id != "item0");
            g.folders.clear();
            g.refresh();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(flush(&gallery, cx));
        assert!(rename_row(&gallery, cx).is_none());
        gallery.read_with(cx, |g, _| assert!(g.renaming.is_none(), "a rename left open stops metadata reloads"));
    }
}
