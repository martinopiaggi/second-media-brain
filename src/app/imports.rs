use std::collections::HashSet;

use abacus_desktop::{
    links::{self, Done},
    query::View,
    store::{Media, NewItem, Store},
};
use futures::{StreamExt, channel::mpsc};
use gpui::{AppContext, ClipboardEntry, Context, Image};

use super::Gallery;

/// How a link import is going, as its targets finish one by one.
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
        let mut parts = vec![match self.added {
            1 => "Imported 1 item".to_string(),
            count => format!("Imported {count} items"),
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
        let Some(clipboard) = cx.read_from_clipboard() else {
            self.status = "Nothing to paste: copy files, a picture or links first".into();
            cx.notify();
            return;
        };
        for entry in clipboard.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(paths) => return self.import(paths.paths().to_vec(), cx),
                ClipboardEntry::Image(image) => return self.import_picture(image.clone(), cx),
                ClipboardEntry::String(_) => {}
            }
        }
        self.import_links(&clipboard.text().unwrap_or_default(), cx);
    }

    /// Imports the X posts and other web addresses in the text into the open folder. Items appear as each link is
    /// done; the status line counts them.
    pub(super) fn import_links(&mut self, text: &str, cx: &mut Context<Self>) {
        let targets = links::targets(text);
        if targets.is_empty() {
            self.status = "No links in what was pasted".into();
            cx.notify();
            return;
        }
        let known: HashSet<String> =
            self.tiles.iter().filter(|tile| tile.trashed.is_none()).filter_map(|tile| tile.media_url.clone()).collect();
        let mut progress = Progress { total: targets.len(), finished: 0, added: 0, skipped: 0, failures: Vec::new() };
        let (sender, mut receiver) = mpsc::unbounded::<Done>();
        let started = links::start(targets, self.store.root().to_path_buf(), self.open_folder(), known, move |done| {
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
                    progress.failures.extend(done.error);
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
    fn import_picture(&mut self, image: Image, cx: &mut Context<Self>) {
        let root = self.store.root().to_path_buf();
        let folder = self.open_folder();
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
