use std::{collections::HashSet, path::PathBuf};

use futures::{StreamExt, channel::mpsc};
use gpui::{AppContext, ClipboardEntry, Context, Image};
use second_media_brain::{
    catalog::Tile,
    links::{self, Done},
    query::View,
    store::{Media, NewItem, Store},
};

use super::{Gallery, theme::plural};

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
    /// Acknowledgement removes the manifest after both the media and the JSON are in place.
    pub(super) fn watch_inbox(&mut self, cx: &mut Context<Self>) {
        self.inbox_watch = None;
        let root = self.library_path();
        let Some(inbox) = root.parent().map(|dir| dir.join("telegram-inbox")) else { return };
        if !inbox.is_dir() {
            return;
        }
        self.inbox_watch = Some(cx.spawn(async move |this, cx| {
            let mut last = None;
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                let (dir, library) = (inbox.clone(), root.clone());
                let changes = cx
                    .background_executor()
                    .spawn(async move {
                        let stamp = dir.metadata().ok()?.modified().ok()?;
                        if Some(stamp) == last {
                            return None;
                        }
                        let mut tiles = second_media_brain::catalog::load(&library, None).ok()?.tiles;
                        tiles.retain(|tile| tile.source == "telegram");
                        Some((stamp, tiles))
                    })
                    .await;
                let Some((stamp, mut tiles)) = changes else { continue };
                last = Some(stamp);
                if this
                    .update(cx, |gallery, cx| {
                        tiles.retain(|tile| !gallery.index.contains_key(&tile.id));
                        if tiles.is_empty() || gallery.store.root() != root {
                            return;
                        }
                        gallery.status = format!("Received {} from Telegram", plural(tiles.len())).into();
                        gallery.tiles.extend(tiles);
                        gallery.refresh();
                        if gallery.query.color.is_some() {
                            gallery.index_colors(cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// Ctrl+V: copied files are imported, a copied picture becomes an item, and the pictures, GIFs and videos that
    /// links in copied text lead to are downloaded.
    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        let folder = self.open_folder();
        self.paste_into(folder, cx);
    }

    /// A paste into `folder`, whichever folder is on screen: a floating board takes it into its own.
    pub(super) fn paste_into(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        let Some(clipboard) = cx.read_from_clipboard() else {
            self.status = "Nothing to paste: copy pictures, videos or links to them first".into();
            cx.notify();
            return;
        };
        for entry in clipboard.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(paths) => return self.import_into(paths.paths().to_vec(), folder, cx),
                ClipboardEntry::Image(image) => return self.import_picture(image.clone(), folder, cx),
                ClipboardEntry::String(_) => {}
            }
        }
        self.import_links(&clipboard.text().unwrap_or_default(), folder, cx);
    }

    /// Downloads the media of the X posts and the pictures and videos at the other addresses in the text into
    /// `folder`. Items appear as each link is done; the status line counts them.
    fn import_links(&mut self, text: &str, folder: Option<String>, cx: &mut Context<Self>) {
        let targets = links::targets(text);
        if targets.is_empty() {
            self.status = "No links in what was pasted".into();
            cx.notify();
            return;
        }
        let known = self.known_media();
        let mut progress = Progress { total: targets.len(), ..Progress::default() };
        let (sender, mut receiver) = mpsc::unbounded::<Done>();
        let import = links::Import { root: self.store.root().to_path_buf(), folder, known, ..links::Import::default() };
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
                    progress.finished += 1;
                    progress.added += done.added.len();
                    progress.skipped += done.skipped;
                    progress.failures.extend(done.error.map(|err| format!("{}: {err}", done.label)));
                    if !done.added.is_empty() {
                        this.tiles.extend(done.added);
                        this.refresh();
                    }
                    this.status = progress.status().into();
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// A picture copied from another app, such as a screenshot, saved into the open folder.
    fn import_picture(&mut self, image: Image, folder: Option<String>, cx: &mut Context<Self>) {
        let root = self.store.root().to_path_buf();
        let format = image.format;
        let item = NewItem {
            name: "Pasted image".into(),
            ext: format.extension().into(),
            mime: Some(format.mime_type().into()),
            source: "upload",
            media: Some(Media::Bytes(image.bytes)),
            ..NewItem::default()
        };
        let task = cx.background_spawn(async move { Store::open(&root).add(item, folder.as_deref()) });
        cx.spawn(async move |this, cx| {
            let added = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.report(added, "Pasted the picture") {
                    Some(Some(tile)) => {
                        this.tiles.push(tile);
                        this.refresh();
                    }
                    Some(None) => this.status = "Already in the library".into(),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Copies pictures, GIFs and videos into the open folder, as items; other files are refused.
    pub(super) fn import(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let folder = self.open_folder();
        self.import_into(paths, folder, cx);
    }

    /// Imports files into `folder`, whichever folder is on screen: a floating board takes them into its own.
    pub(super) fn import_into(&mut self, paths: Vec<PathBuf>, folder: Option<String>, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = paths.into_iter().filter(|path| path.is_file()).collect();
        if files.is_empty() {
            self.status = "Only files can be imported".into();
            cx.notify();
            return;
        }
        let root = self.store.root().to_path_buf();
        self.status = format!("Importing {}\u{2026}", plural(files.len())).into();
        cx.notify();
        let task = cx.background_spawn(async move {
            let store = Store::open(&root);
            let import = |path: &PathBuf| {
                store.import(path, folder.as_deref()).map_err(|err| format!("{}: {err:#}", path.display()))
            };
            files.iter().map(import).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let imported = task.await;
            let _ = this.update(cx, |this, cx| this.absorb_files(imported, cx));
        })
        .detach();
    }

    fn absorb_files(&mut self, imported: Vec<Result<Option<Tile>, String>>, cx: &mut Context<Self>) {
        let mut progress = Progress { total: imported.len(), finished: imported.len(), ..Progress::default() };
        for result in imported {
            match result {
                Ok(None) => progress.skipped += 1,
                Ok(Some(tile)) => {
                    self.tiles.push(tile);
                    progress.added += 1;
                }
                Err(err) => progress.failures.push(err),
            }
        }
        self.status = progress.status().into();
        self.refresh();
        if self.query.color.is_some() {
            self.index_colors(cx);
        }
        cx.notify();
    }

    /// The media addresses of what is in the library, outside the trash: importing one again skips it.
    pub(super) fn known_media(&self) -> HashSet<String> {
        self.tiles.iter().filter(|tile| tile.trashed.is_none()).filter_map(|tile| tile.media_url.clone()).collect()
    }

    /// Where imports go: the folder on screen, if it is one.
    fn open_folder(&self) -> Option<String> {
        match &self.query.view {
            View::Folder(id) => Some(id.clone()),
            _ => None,
        }
    }
}

fn links_count(count: usize) -> String {
    if count == 1 { "1 link".into() } else { format!("{count} links") }
}
