use std::collections::HashMap;

use gpui::{App, AppContext, Context};
use second_media_brain::sheets::{Selected, Selection};

use super::{Gallery, root, system};

impl Gallery {
    fn visual_selection(&self, cx: &App) -> Selection {
        let mut layout = None;
        let mut spots = HashMap::new();
        let context = if self.viewer.is_some() {
            "preview"
        } else if let Some(board) = &self.board {
            let board = board.read(cx);
            layout = Some(board.mode().label());
            spots.extend(board.ids().iter().zip(board.boxes()));
            "board"
        } else {
            "gallery"
        };
        let items = self
            .current(cx)
            .into_iter()
            .filter_map(|id| {
                let tile = self.tile(&id)?;
                if !tile.is_visual() || tile.trashed.is_some() || (layout.is_some() && !spots.contains_key(&id)) {
                    return None;
                }
                let file = tile.file.as_ref()?.file_name()?.to_str()?.to_owned();
                Some(Selected { spot: spots.get(&id).copied(), id, file })
            })
            .collect();
        Selection { root: self.library_path(), context, layout, items }
    }

    pub(super) fn export_selection(&mut self, cx: &mut Context<Self>) {
        let selection = self.visual_selection(cx);
        if selection.items.is_empty() {
            self.status = "Select images or videos outside the trash first".into();
            cx.notify();
            return;
        }
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Export contact sheets and manifest here".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = match root::picked_folder(chosen.await) {
                Ok(None) => return,
                Err(err) => Err(err),
                Ok(Some(dir)) => {
                    let started = this.update(cx, |gallery, cx| {
                        if gallery.store.root() != selection.root {
                            return false;
                        }
                        gallery.status = "Making contact sheets…".into();
                        cx.notify();
                        true
                    });
                    if !matches!(started, Ok(true)) {
                        return;
                    }
                    cx.background_spawn(async move { selection.export(&dir) }).await
                }
            };
            let _ = this.update(cx, |gallery, cx| {
                gallery.status = match result {
                    Ok((path, missing)) => {
                        let warning = if missing == 0 { String::new() } else { format!(" ({missing} unavailable)") };
                        if !cfg!(test) {
                            let _ = system::reveal(&path);
                        }
                        format!("Exported{}: {}", warning, path.display())
                    }
                    Err(err) => format!("Couldn't export: {err:#}"),
                }
                .into();
                cx.notify();
            });
        })
        .detach();
    }
}
