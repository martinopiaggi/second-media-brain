use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use futures::{StreamExt, channel::mpsc};
use gpui::{AppContext, ClipboardEntry, Context, Image};
use second_media_brain::{
    arena,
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
    /// Folders made for the channels of Are.na exports.
    folders: usize,
    skipped: usize,
    failures: Vec<String>,
}

impl Progress {
    fn status(&self) -> String {
        if self.finished < self.total {
            return format!("Importing {} of {}\u{2026}", self.finished + 1, links_count(self.total));
        }
        let mut parts = vec![match self.folders {
            0 => format!("Imported {}", plural(self.added)),
            1 => format!("Imported {} into a new folder", plural(self.added)),
            count => format!("Imported {} into {count} new folders", plural(self.added)),
        }];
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
    /// Ctrl+V: files copied in Explorer are imported, a copied picture becomes an item, and links in copied text are
    /// fetched, as the web app takes a paste anywhere in its window.
    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        let folder = self.open_folder();
        self.paste_into(folder, cx);
    }

    /// A paste into `folder`, whichever folder is on screen: a floating board takes it into its own.
    pub(super) fn paste_into(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        let Some(clipboard) = cx.read_from_clipboard() else {
            self.status = "Nothing to paste: copy files, a picture or links first".into();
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

    /// Imports the X posts and other web addresses in the text into `folder`. Items appear as each link is done;
    /// the status line counts them.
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
                if let Some(tile) = this.report(added, "Pasted the picture") {
                    this.tiles.push(tile);
                    this.refresh();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Copies files into the open folder, as items. An Are.na export becomes a folder of items for each of its
    /// channels, inside the open folder, as the web app imports one.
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
        let mut known = self.known_media();
        self.status = format!("Importing {}\u{2026}", plural(files.len())).into();
        cx.notify();
        let task = cx.background_spawn(async move {
            let store = Store::open(&root);
            files.iter().map(|path| import_file(&store, path, folder.as_deref(), &mut known)).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let imported = task.await;
            let _ = this.update(cx, |this, cx| this.absorb_files(imported, cx));
        })
        .detach();
    }

    fn absorb_files(&mut self, imported: Vec<Imported>, cx: &mut Context<Self>) {
        let mut progress = Progress { total: imported.len(), finished: imported.len(), ..Progress::default() };
        for result in imported {
            match result {
                Imported::Item(tile) => {
                    self.tiles.push(*tile);
                    progress.added += 1;
                }
                Imported::Export(summary) => {
                    progress.added += summary.added.len();
                    progress.folders += summary.folders.len();
                    progress.skipped += summary.skipped;
                    progress.failures.extend(summary.failures);
                    self.tiles.extend(summary.added);
                    self.folders.extend(summary.folders);
                }
                Imported::Failed(err) => progress.failures.push(err),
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

enum Imported {
    Item(Box<Tile>),
    Export(arena::Summary),
    Failed(String),
}

fn import_file(store: &Store, path: &Path, folder: Option<&str>, known: &mut HashSet<String>) -> Imported {
    let failed = |err: anyhow::Error| Imported::Failed(format!("{}: {err:#}", path.display()));
    let zip = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    // A zip that isn't an export, or can't be read as one, is kept as the file it is, as the web app keeps it.
    if zip && let Ok(Some(channels)) = arena::read(path) {
        return arena::import(path, &channels, store, folder, known).map_or_else(failed, Imported::Export);
    }
    store.import(path, folder).map_or_else(failed, |tile| Imported::Item(Box::new(tile)))
}

fn links_count(count: usize) -> String {
    if count == 1 { "1 link".into() } else { format!("{count} links") }
}
