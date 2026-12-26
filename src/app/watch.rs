use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui::{AppContext, AsyncWindowContext, Context, Entity, WeakEntity, Window};
use notify::{RecursiveMode, Watcher};
use second_media_brain::{
    appearance::Appearance,
    catalog::{self, Catalog, Tile},
    query::View,
    store::Store,
};
use second_media_brain_core::{Board as Layout, Library, is_appledouble};

use super::{Gallery, board::Board};

pub(super) struct Watch {
    pending: Arc<Mutex<Batch>>,
    _task: gpui::Task<()>,
}

#[derive(Default)]
struct Batch {
    manual: bool,
    all: bool,
    items: HashSet<String>,
    layouts: bool,
    settings: bool,
}

impl Batch {
    fn empty(&self) -> bool {
        !self.all && self.items.is_empty() && !self.layouts && !self.settings
    }

    fn add(&mut self, event: notify::Event) {
        if event.need_rescan() || event.paths.is_empty() {
            self.all = true;
        }
        for path in event.paths {
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
            if matches!(name, "items" | "folders" | "boards" | "metadata") {
                self.all = true;
            }
            let Some(stem) = name.strip_suffix(".json") else { continue };
            if stem.contains(".sync-conflict-") {
                continue;
            }
            match path.parent().and_then(Path::file_name).and_then(|s| s.to_str()) {
                Some("items") => {
                    self.items.insert(stem.to_owned());
                }
                Some("boards") => self.layouts = true,
                Some("folders") => self.all = true,
                Some("metadata") if name == "settings.json" => self.settings = true,
                _ => {}
            }
        }
    }

    fn read(self, root: &Path, open: Vec<String>) -> anyhow::Result<Update> {
        let mut update = Update::default();
        let library = Library::open(root);
        if !self.all {
            for name in self.items {
                let path = library.metadata_dir().join("items").join(format!("{name}.json"));
                if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    update.catalog = Some(catalog::load(root, None)?);
                    update.items.clear();
                    break;
                }
                if is_appledouble(&path)? {
                    continue;
                }
                let item = library.read_item(&name)?;
                update.items.push(Tile::from_item(item, Some(library.media_path(&name)?), None));
            }
        } else {
            update.catalog = Some(catalog::load(root, None)?);
        }
        let store = Store::open(root);
        if self.all || self.settings {
            update.appearance = Some(Appearance::from_stored(store.read_appearance()?.as_ref()));
        }
        for id in open {
            let deleted = update.catalog.as_ref().is_some_and(|c| !c.folders.iter().any(|folder| folder.id == id));
            update.layouts.push(if deleted { None } else { store.read_board(&id)? });
        }
        Ok(update)
    }
}

#[derive(Default)]
struct Update {
    catalog: Option<Catalog>,
    items: Vec<Tile>,
    layouts: Vec<Option<Layout>>,
    appearance: Option<Appearance>,
}

/// Updates the gallery in the window the task was spawned in. `WeakEntity::update_in` would pick whichever window
/// drew the gallery's state last, and that can be a floating board's.
pub(super) fn update_in_own_window<R>(
    gallery: &WeakEntity<Gallery>,
    cx: &mut AsyncWindowContext,
    update: impl FnOnce(&mut Gallery, &mut Window, &mut Context<Gallery>) -> R,
) -> anyhow::Result<R> {
    cx.update(|window, cx| gallery.update(cx, |gallery, cx| update(gallery, window, cx)))?
}

impl Gallery {
    pub(super) fn watch_metadata(&mut self, window: &Window, cx: &mut Context<Self>) {
        let root = self.library_path();
        let pending = Arc::new(Mutex::new(Batch::default()));
        let changes = pending.clone();
        let config = notify::Config::default().with_follow_symlinks(false);
        let watcher = notify::RecommendedWatcher::new(
            move |result: notify::Result<notify::Event>| {
                let mut batch = changes.lock().unwrap();
                match result {
                    Ok(event) if event.kind.is_access() => {}
                    Ok(event) => batch.add(event),
                    Err(_) => batch.all = true,
                }
            },
            config,
        )
        .and_then(|mut watcher| {
            watcher.watch(&root.join("metadata"), RecursiveMode::Recursive)?;
            Ok(watcher)
        });
        if let Err(err) = &watcher {
            self.status = format!("Automatic reload unavailable ({err}); use Reload metadata").into();
        }
        // Cover edits made between the initial catalogue read and native watch registration.
        pending.lock().unwrap().all = true;
        let queued = pending.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let _watcher = watcher;
            let mut failed = false;
            loop {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                if queued.lock().unwrap().empty() {
                    continue;
                }
                let state = update_in_own_window(&this, cx, |gallery, window, cx| {
                    if gallery.session.saving_ratings
                        || gallery.renaming.is_some()
                        || gallery.inspector.read(cx).editing_metadata(window, cx)
                    {
                        return None;
                    }
                    let mut batch = std::mem::take(&mut *queued.lock().unwrap());
                    batch.all |= failed;
                    let boards = if batch.all || batch.layouts { gallery.open_layouts(cx) } else { Vec::new() };
                    Some((batch, gallery.revision, gallery.appearance, boards))
                });
                let (batch, revision, appearance, boards) = match state {
                    Err(_) => return,
                    Ok(None) => continue,
                    Ok(Some(state)) => state,
                };
                let manual = batch.manual;
                let path = root.clone();
                let ids = boards.iter().map(|(_, id, _)| id.clone()).collect();
                let result = cx.background_spawn(async move { batch.read(&path, ids) }).await;
                let applied = update_in_own_window(&this, cx, |gallery, window, cx| {
                    if gallery.store.root() != root {
                        return;
                    }
                    if gallery.revision != revision
                        || gallery.session.saving_ratings
                        || gallery.appearance != appearance
                        || gallery.renaming.is_some()
                        || gallery.inspector.read(cx).editing_metadata(window, cx)
                    {
                        gallery.rescan(manual);
                        return;
                    }
                    let update = match result {
                        Ok(update) => update,
                        Err(err) => {
                            failed = true;
                            gallery.status = format!("Couldn't reload metadata: {err:#}").into();
                            cx.notify();
                            return;
                        }
                    };
                    if !gallery.apply_items(update.catalog, update.items, cx) {
                        gallery.rescan(manual);
                        return;
                    }
                    if manual || failed {
                        gallery.status = "Metadata reloaded".into();
                        cx.notify();
                    }
                    failed = false;
                    if let Some(appearance) = update.appearance
                        && appearance != gallery.appearance
                    {
                        gallery.appearance = appearance;
                        gallery.wear(window);
                        cx.notify();
                    }
                    for ((board, id, before), layout) in boards.into_iter().zip(update.layouts) {
                        // The board of a deleted folder is closed already.
                        if gallery.folder(&id).is_none() || before == layout || board.read(cx).persisted != before {
                            continue;
                        }
                        if board.read(cx).is_dragging() {
                            gallery.rescan(false);
                            continue;
                        }
                        board.update(cx, |board, cx| {
                            // Saving sorts out the conflict, or keeps the changes here until it can.
                            if board.is_changed() {
                                board.flush(gallery);
                            } else {
                                board.load_layout(layout);
                            }
                            cx.notify();
                        });
                        cx.notify();
                    }
                });
                if applied.is_err() {
                    break;
                }
            }
        });
        self.metadata_watch = Some(Watch { pending, _task: task });
    }

    fn open_layouts(&self, cx: &mut Context<Self>) -> Vec<(Entity<Board>, String, Option<Layout>)> {
        self.live_boards(cx)
            .into_iter()
            .filter_map(|entity| {
                let board = entity.read(cx);
                let id = board.folder()?.to_owned();
                let before = board.persisted.clone();
                Some((entity, id, before))
            })
            .collect()
    }

    pub(super) fn rescan(&self, manual: bool) {
        if let Some(watch) = &self.metadata_watch {
            let mut batch = watch.pending.lock().unwrap();
            batch.manual |= manual;
            batch.all = true;
        }
    }

    /// Reads the metadata again. Originals and thumbnails are too, even if no metadata changed: a file that hadn't
    /// arrived yet leaves no trace in it when it does.
    pub(super) fn reload_metadata(&mut self, cx: &mut Context<Self>) {
        self.rescan(true);
        self.thumbs.update(cx, |thumbs, cx| thumbs.retry(cx));
        self.retry_colors(cx);
        self.reload_originals(None, cx);
        self.status = "Reloading metadata…".into();
        cx.notify();
    }

    fn reload_originals(&self, changed: Option<&[String]>, cx: &mut Context<Self>) {
        if let Some(viewer) = &self.viewer
            && changed.is_none_or(|ids| ids.iter().any(|id| id == viewer.read(cx).id()))
        {
            viewer.update(cx, |viewer, cx| viewer.reload_original(cx));
        }
        for board in self.live_boards(cx) {
            if changed.is_none_or(|ids| ids.iter().any(|id| board.read(cx).ids().contains(id))) {
                board.update(cx, |board, cx| board.reload_details(self, cx));
            }
        }
    }

    // Item edits are common, including our own. Only rescan the catalogue for structural changes.
    fn apply_items(&mut self, catalog: Option<Catalog>, mut items: Vec<Tile>, cx: &mut Context<Self>) -> bool {
        let mut forgotten = Vec::new();
        let mut replaced = Vec::new();
        if let Some(mut catalog) = catalog {
            for tile in &mut catalog.tiles {
                tile.thumb = self.tile(&tile.id).and_then(|old| old.thumb.clone());
            }
            if self.tiles == catalog.tiles && self.folders == catalog.folders {
                return true;
            }
            let ids: HashSet<_> = catalog.tiles.iter().map(|item| &item.id).collect();
            forgotten.extend(self.tiles.iter().filter(|item| !ids.contains(&item.id)).map(|item| item.id.clone()));
            replaced.extend(catalog.tiles.iter().filter(|new| self.has_other_picture(new)).map(|tile| tile.id.clone()));
            if self.folders != catalog.folders && matches!(self.confirmation(), Some(super::Confirm::DeleteFolder(_))) {
                self.confirm = None;
                self.status = "Folders changed on disk; review them before deleting".into();
            }
            let received =
                catalog.tiles.iter().filter(|t| t.source == "telegram" && !self.index.contains_key(&t.id)).count();
            if received > 0 {
                self.status = format!("Received {} from Telegram", super::theme::plural(received)).into();
            }
            self.tiles = catalog.tiles;
            self.folders = catalog.folders;
        } else {
            for tile in &mut items {
                let Some(old) = self.tile(&tile.id) else {
                    return false;
                };
                if old.file != tile.file {
                    return false;
                }
                tile.thumb.clone_from(&old.thumb);
            }
            if items.iter().all(|tile| self.tile(&tile.id) == Some(tile)) {
                return true;
            }
            replaced.extend(items.iter().filter(|new| self.has_other_picture(new)).map(|tile| tile.id.clone()));
            for tile in items {
                let at = self.index[&tile.id];
                self.tiles[at] = tile;
            }
        }
        self.forget_colors(&forgotten);
        self.forget_colors(&replaced);
        self.refresh();
        if !forgotten.is_empty() || !replaced.is_empty() {
            self.reload_originals(Some(&replaced), cx);
            self.thumbs.update(cx, |thumbs, cx| {
                thumbs.forget(&forgotten);
                thumbs.replace(replaced.iter().filter_map(|id| self.tile(id)));
                cx.notify();
            });
        }
        let trash = self.query.view == View::Trash;
        self.selection.retain(|id| self.tiles[self.index[id]].trashed.is_some() == trash);
        if self.anchor.as_ref().is_some_and(|id| !self.selection.contains(id)) {
            self.anchor = None;
        }
        if let Some(viewer) = &self.viewer
            && !self.selection.contains(viewer.read(cx).id())
        {
            self.close_viewer(cx);
        }
        self.close_deleted_boards(cx);
        self.read_colors(cx);
        cx.notify();
        true
    }

    /// Whether the item is known with another original: another file, or one recorded with another size.
    fn has_other_picture(&self, new: &Tile) -> bool {
        self.tile(&new.id).is_some_and(|old| old.picture_source() != new.picture_source() || old.size != new.size)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use second_media_brain::catalog;
    use second_media_brain_core::Library;

    use super::super::{Gallery, tests::color_pictures};

    #[gpui::test]
    fn an_item_with_another_original_gets_other_colours(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = color_pictures(&[("One", [229, 57, 53]), ("Two", [229, 57, 53])]);
        let first = catalog::load(dir.path(), None).unwrap();
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(first, window, cx));
        gallery.update(cx, |gallery, cx| gallery.select_only("item0", cx));
        cx.run_until_parked();
        let green =
            |gallery: &Gallery| gallery.colors.palette("item0").and_then(|swatches| Some(swatches.first()?.rgb[1]));
        gallery.read_with(cx, |gallery, _| assert!(green(gallery).unwrap() < 70));

        // The same id with another file, then the same file recorded with another size.
        let library = Library::open(dir.path());
        let mut item = library.read_item("One.png").unwrap();
        library.remove_item("One.png").unwrap();
        item.file = "Other.png".into();
        for (rgb, size) in [([20, 220, 20], 0), ([20, 140, 20], 9)] {
            image::RgbImage::from_pixel(50, 30 + size as u32, image::Rgb(rgb))
                .save(dir.path().join("files/Other.png"))
                .unwrap();
            item.size = size;
            if size == 0 {
                library.create_item(&item).unwrap()
            } else {
                library.update_item(&item).unwrap()
            }
            let changed = catalog::load(dir.path(), None).unwrap();
            gallery.update(cx, |gallery, cx| {
                assert!(gallery.apply_items(Some(changed), Vec::new(), cx));
                assert_eq!(green(gallery), None, "the old picture's colours are gone at once");
            });
            cx.run_until_parked();
            gallery.read_with(cx, |gallery, _| assert!(green(gallery).unwrap().abs_diff(rgb[1]) <= 3));
        }
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use second_media_brain_core::{Item, Millis};

    #[test]
    fn a_reload_skips_appledouble_companions_but_reads_dotfile_records() {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(root.path());
        let stamp = Millis(1);
        let record = serde_json::json!({"id": "blue", "file": "._Blue.png", "created": stamp, "updated": stamp});
        library.create_item(&serde_json::from_value::<Item>(record).unwrap()).unwrap();
        let items = library.metadata_dir().join("items");
        let companion = items.join("._Red.png.json");
        std::fs::write(&companion, [0x00, 0x05, 0x16, 0x07, 0x00, 0x02]).unwrap();
        let mut batch = Batch::default();
        for path in [companion, items.join("._Blue.png.json")] {
            batch.add(notify::Event::new(notify::EventKind::Any).add_path(path));
        }
        let update = batch.read(root.path(), Vec::new()).unwrap();
        assert!(update.catalog.is_none());
        let ids: Vec<_> = update.items.iter().map(|tile| tile.id.as_str()).collect();
        assert_eq!(ids, ["blue"]);
    }
}
