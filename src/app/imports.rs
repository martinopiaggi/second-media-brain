use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::bail;
use futures::{StreamExt, channel::mpsc};
use gpui::{AppContext, ClipboardEntry, Context, EntityId, Image};
use second_media_brain::{
    catalog::Tile,
    links::{self, Done},
    store::{ItemEdit, Media, NewItem, Store},
};

use super::{Gallery, theme::plural};

pub(super) struct Destination {
    pub folder: Option<String>,
    pub board: Option<EntityId>,
}

/// How an import is going: links finish one by one, files all at once.
#[derive(Default)]
struct Progress {
    total: usize,
    finished: usize,
    added: usize,
    skipped: usize,
    failures: Vec<String>,
}

impl Progress {
    fn status(&self) -> String {
        if self.finished < self.total {
            return format!("Importing {} of {}\u{2026}", self.finished + 1, links_count(self.total));
        }
        let mut parts = vec![format!("Imported {}", plural(self.added))];
        if self.skipped > 0 {
            parts.push(format!("{} already in the library", self.skipped));
        }
        match self.failures.as_slice() {
            [] => {}
            [only] => parts.push(format!("failed: {only}")),
            [first, ..] => parts.push(format!("{} failed, first: {first}", self.failures.len())),
        }
        parts.join("; ")
    }
}

impl Gallery {
    pub(super) fn destination(&self) -> Destination {
        Destination { folder: self.open_folder(), board: self.board_id() }
    }

    /// Ctrl+V: copied files are imported, a copied picture becomes an item, and the pictures, GIFs and videos that
    /// links in copied text lead to are downloaded.
    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        self.paste_into(self.destination(), cx);
    }

    /// A paste into `folder`, whichever folder is on screen: a floating board takes it into its own.
    pub(super) fn paste_into(&mut self, destination: Destination, cx: &mut Context<Self>) {
        let Some(clipboard) = cx.read_from_clipboard() else {
            self.status = "Nothing to paste: copy pictures, videos or links to them first".into();
            cx.notify();
            return;
        };
        for entry in clipboard.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(paths) => {
                    return self.import_into(paths.paths().to_vec(), destination, cx);
                }
                ClipboardEntry::Image(image) => return self.import_picture(image.clone(), destination, cx),
                ClipboardEntry::String(_) => {}
            }
        }
        self.import_links(&clipboard.text().unwrap_or_default(), destination, cx);
    }

    /// Downloads the media of the X posts and the pictures and videos at the other addresses in the text into
    /// `folder`. Items appear as each link is done; the status line counts them.
    fn import_links(&mut self, text: &str, destination: Destination, cx: &mut Context<Self>) {
        let Destination { folder, board } = destination;
        let targets = links::targets(text);
        if targets.is_empty() {
            self.status = "No links in what was pasted".into();
            cx.notify();
            return;
        }
        let generation = self.session.generation;
        let mut progress = Progress { total: targets.len(), ..Progress::default() };
        let (sender, mut receiver) = mpsc::unbounded::<Done>();
        let import =
            links::Import { root: self.library_path(), folder, known: self.known_media(), ..Default::default() };
        let started = links::start(targets, import, move |done| {
            // Only fails once the window is gone, when nobody is waiting for the result any more.
            let _ = sender.unbounded_send(done);
        });
        if let Err(err) = started {
            self.status = format!("Couldn't start importing: {err}").into();
            cx.notify();
            return;
        }
        self.status = progress.status().into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            while let Some(done) = receiver.next().await {
                let updated = this.update(cx, |this, cx| {
                    if this.session.generation != generation {
                        return;
                    }
                    progress.finished += 1;
                    progress.added += done.added.len();
                    progress.skipped += done.skipped;
                    progress.failures.extend(done.errors.iter().map(|err| format!("{}: {err}", done.label)));
                    this.finish_local_import(done.added, progress.status(), board, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// A picture copied from another app, such as a screenshot, saved into the open folder.
    fn import_picture(&mut self, image: Image, destination: Destination, cx: &mut Context<Self>) {
        let Destination { folder, board } = destination;
        let format = image.format;
        let item = NewItem {
            name: "Pasted image".into(),
            ext: format.extension().into(),
            mime: Some(format.mime_type().into()),
            source: "upload",
            media: Some(Media::Bytes(image.bytes)),
            ..NewItem::default()
        };
        self.import_local(board, cx, move |store| match store.add(item, folder.as_deref()) {
            Ok(Some(tile)) => (vec![tile], "Pasted the picture".into()),
            Ok(None) => (Vec::new(), "Already in the library".into()),
            Err(err) => (Vec::new(), format!("{err:#}")),
        });
    }

    /// Copies pictures, GIFs and videos into the open folder, as items; anything else is refused, and said so.
    pub(super) fn import(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.import_into(paths, self.destination(), cx);
    }

    /// Imports files into `folder`, whichever folder is on screen: a floating board takes them into its own.
    pub(super) fn import_into(&mut self, paths: Vec<PathBuf>, destination: Destination, cx: &mut Context<Self>) {
        let Destination { folder, board } = destination;
        if paths.is_empty() {
            self.status = "Only files can be imported".into();
            cx.notify();
            return;
        }
        self.status = format!("Importing {}…", plural(paths.len())).into();
        cx.notify();
        self.import_local(board, cx, move |store| {
            let mut progress = Progress { total: paths.len(), finished: paths.len(), ..Progress::default() };
            let mut added = Vec::new();
            for path in paths {
                match require_file(&path).and_then(|()| store.import(&path, folder.as_deref())) {
                    Ok(Some(tile)) => added.push(tile),
                    Ok(None) => progress.skipped += 1,
                    Err(err) => progress.failures.push(format!("{}: {err:#}", path.display())),
                }
            }
            progress.added = added.len();
            (added, progress.status())
        });
    }

    fn import_local(
        &self,
        board: Option<EntityId>,
        cx: &mut Context<Self>,
        import: impl FnOnce(&Store) -> (Vec<Tile>, String) + Send + 'static,
    ) {
        let generation = self.session.generation;
        let root = self.library_path();
        let task = cx.background_spawn(async move { import(&Store::open(&root)) });
        cx.spawn(async move |this, cx| {
            let (tiles, status) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.session.generation == generation {
                    this.finish_local_import(tiles, status, board, cx);
                }
            });
        })
        .detach();
    }

    fn finish_local_import(
        &mut self,
        tiles: Vec<Tile>,
        status: String,
        board: Option<EntityId>,
        cx: &mut Context<Self>,
    ) {
        self.remember_items(ItemEdit::imported(&tiles), board);
        self.finish_import(tiles, status, cx);
    }

    pub(super) fn finish_import(&mut self, tiles: Vec<Tile>, status: String, cx: &mut Context<Self>) {
        self.status = status.into();
        if !tiles.is_empty() {
            self.tiles.extend(tiles.into_iter().filter(|tile| !self.index.contains_key(&tile.id)));
            self.refresh();
            self.index_colors(cx);
        }
        cx.notify();
    }

    /// The media addresses of what is in the library, outside the trash: importing one again skips it.
    pub(super) fn known_media(&self) -> HashSet<String> {
        self.tiles.iter().filter(|tile| tile.trashed.is_none()).filter_map(|tile| tile.media_url.clone()).collect()
    }
}

/// Says what a path that can't be imported is instead of a file. It reads the disk, which can be slow or far away.
fn require_file(path: &Path) -> anyhow::Result<()> {
    match fs::metadata(path) {
        Ok(found) if found.is_file() => Ok(()),
        Ok(found) if found.is_dir() => bail!("folders can't be imported, only the files in them"),
        Ok(_) => bail!("not a file"),
        Err(err) if err.kind() == io::ErrorKind::NotFound => bail!("it isn't there any more"),
        Err(err) => Err(err.into()),
    }
}

fn links_count(count: usize) -> String {
    if count == 1 { "1 link".into() } else { format!("{count} links") }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use second_media_brain::catalog;

    use crate::app::{Root, tests::color_pictures};

    #[gpui::test]
    fn a_mixed_drop_accounts_for_every_path(cx: &mut TestAppContext) {
        let library = color_pictures(&[("Blue", [0, 0, 255])]);
        let dropped = tempfile::tempdir().unwrap();
        let path = |name: &str| dropped.path().join(name);
        image::RgbImage::from_pixel(4, 3, image::Rgb([9, 9, 9])).save(path("good.png")).unwrap();
        std::fs::write(path("notes.txt"), b"words").unwrap();
        std::fs::create_dir(path("folder")).unwrap();
        let catalog = catalog::load(library.path(), None);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(Some(catalog), window, cx));
        let gallery = root.read_with(cx, |root, _| root.gallery.clone()).unwrap();

        let paths = ["folder", "missing.png", "good.png", "notes.txt"].map(path).to_vec();
        gallery.update(cx, |gallery, cx| {
            gallery.import(paths, cx);
            assert_eq!(gallery.status.as_ref(), "Importing 4 items\u{2026}");
        });
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| {
            assert_eq!(gallery.tiles.len(), 2);
            let status = gallery.status.as_ref();
            assert!(status.starts_with("Imported 1 item; 3 failed, first: "), "{status}");
            assert!(status.ends_with("folder: folders can't be imported, only the files in them"), "{status}");
        });

        gallery.update(cx, |gallery, cx| gallery.import(vec![path("missing.png")], cx));
        cx.run_until_parked();
        gallery.read_with(cx, |gallery, _| {
            let status = gallery.status.as_ref();
            assert!(status.starts_with("Imported 0 items; failed: "), "{status}");
            assert!(status.ends_with("missing.png: it isn't there any more"), "{status}");
        });
    }
}
