use std::path::PathBuf;

use gpui::{Context, Window, prelude::*};
use second_media_brain::{
    catalog::Catalog,
    color,
    query::{Query, View},
    store::Store,
};

use super::{Gallery, GalleryEvent, menu::Confirm, root, stored_appearance};

#[derive(Default)]
pub(super) struct LibrarySession {
    pub generation: u64,
    pub opening: bool,
    pub floating: bool,
    pub saving_items: bool,
}

pub(super) struct PendingConfirmation {
    pub generation: u64,
    pub action: Confirm,
}

impl Gallery {
    pub(super) fn import_dialog(&mut self, cx: &mut Context<Self>) {
        let generation = self.session.generation;
        let destination = self.destination();
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = chosen.await;
            let _ = this.update(cx, |this, cx| {
                if this.session.generation != generation {
                    return;
                }
                match picked {
                    Ok(Ok(Some(paths))) => this.import_into(paths, destination, cx),
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(err)) => {
                        this.status = format!("Couldn't open the file dialog: {err:#}").into();
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn choose_library(&mut self, create: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.opening {
            return;
        }
        self.session.opening = true;
        self.dismiss(cx);
        let chosen = root::ask_for_folder(create, cx);
        cx.spawn_in(window, async move |this, cx| {
            let dir = match root::picked_folder(chosen.await) {
                Ok(Some(dir)) => dir,
                other => {
                    let _ = this.update(cx, |this, cx| {
                        this.session.opening = false;
                        if let Err(err) = other {
                            this.status = format!("{err:#}").into();
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.status = format!("Opening {}…", dir.display()).into();
                cx.notify();
            });
            let loaded = cx.background_spawn(async move { root::open_library(&dir, create) }).await;
            let _ = super::watch::update_in_own_window(&this, cx, |this, window, cx| {
                this.session.opening = false;
                match loaded {
                    Ok(catalog) => this.switch_library(catalog, window, cx),
                    Err(err) => this.status = format!("Couldn't open that library: {err:#}").into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn finish_session(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.can_edit_items() {
            cx.notify();
            return false;
        }
        if self.session.floating {
            self.status = "A board is opening; try again".into();
            cx.notify();
            return false;
        }
        if !self.flush_edits(cx) || !self.finish_boards(cx) {
            cx.notify();
            return false;
        }
        if self.zoom_save.is_some() {
            self.save_prefs();
        }
        true
    }

    pub(super) fn switch_library(&mut self, catalog: Catalog, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finish_session(cx) {
            return;
        }
        cx.stop_active_drag(window);
        self.session.generation += 1;
        self.history = Default::default();
        self.dismiss(cx);
        self.renaming = None;
        self.close_viewer(cx);
        window.focus(&self.focus, cx);
        self.thumbs.update(cx, |thumbs, cx| thumbs.switch(&catalog.library, cx));
        self.store = Store::open(&catalog.library);
        self.prefs.library = Some(catalog.library.clone());
        self.prefs.expanded.clear();
        self.collapsed_tags.clear();
        self.status = format!("Opened {}", catalog.library.display()).into();
        self.save_prefs();
        let (appearance, problem) = stored_appearance(&self.store);
        self.appearance = appearance;
        if let Some(problem) = problem {
            self.status = problem.into();
        }
        self.watch_metadata(window, cx);
        self.wear(window);
        self.tiles = catalog.tiles;
        self.folders = catalog.folders;
        self.query = Query { sort: self.prefs.sort, descending: self.prefs.descending, ..Query::default() };
        self.color_code.update(cx, |input, cx| input.set_text("", cx));
        self.colors = color::Index::default();
        self.indexing_colors = false;
        self.clear_selection(cx);
        self.refresh();
        cx.emit(GalleryEvent::ViewChanged);
    }

    pub(super) fn library_path(&self) -> PathBuf {
        self.store.root().to_path_buf()
    }

    pub(super) fn open_folder(&self) -> Option<String> {
        match &self.query.view {
            View::Folder(id) => Some(id.clone()),
            _ => None,
        }
    }
}
