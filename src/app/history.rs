use std::collections::VecDeque;

use gpui::{AppContext, Context, Entity, EntityId};
use second_media_brain::{
    catalog::{Folder, Tile},
    store::{Field, ItemEdit, SavedItems, Store},
};

use super::{Board, Gallery, board::Arrangement};

const LIMIT: usize = 64;
pub(super) const BACKGROUND_BATCH: usize = 64;

#[derive(Default)]
pub(super) struct History {
    undo: VecDeque<Step>,
    redo: VecDeque<Step>,
    revision: u64,
}

struct Step {
    board: Option<EntityId>,
    edit: Edit,
}

enum Edit {
    Items(ItemEdit),
    Folder { expected: Folder, restore: Folder },
    Layout(Box<Arrangement>),
}

impl Edit {
    fn label(&self) -> &'static str {
        match self {
            Self::Items(edit) => match edit.field {
                Field::Rating => "rating",
                Field::Tags => "tags",
                Field::Name => "title",
                Field::Notes => "notes",
                Field::Folders => "folder membership",
                Field::Trashed => "trash change",
            },
            Self::Folder { .. } => "folder change",
            Self::Layout(_) => "board change",
        }
    }
}

impl History {
    fn record(&mut self, board: Option<EntityId>, edit: Edit) {
        self.revision += 1;
        self.redo.clear();
        self.push(false, Step { board, edit });
    }

    fn push(&mut self, redo: bool, step: Step) {
        let stack = self.stack_mut(redo);
        if stack.len() >= LIMIT {
            stack.pop_front();
        }
        stack.push_back(step);
    }

    pub(super) fn record_layout(&mut self, id: EntityId, layout: Arrangement) {
        self.record(Some(id), Edit::Layout(Box::new(layout)));
    }

    fn stack(&self, redo: bool) -> &VecDeque<Step> {
        if redo { &self.redo } else { &self.undo }
    }

    fn stack_mut(&mut self, redo: bool) -> &mut VecDeque<Step> {
        if redo { &mut self.redo } else { &mut self.undo }
    }

    // A board never undoes edits in another window. Library edits remain accessible from the grid
    // after the board closes. A reloaded layout invalidates only its own previous arrangements.
    fn next(&self, redo: bool, board: Option<(EntityId, u64)>) -> Option<usize> {
        self.stack(redo).iter().rposition(|step| match &step.edit {
            Edit::Layout(layout) => {
                board.is_some_and(|(id, version)| step.board == Some(id) && layout.version == version)
            }
            _ => board.is_none_or(|(id, _)| step.board == Some(id)),
        })
    }

    pub(super) fn available(&self, redo: bool, id: EntityId, version: u64) -> bool {
        self.next(redo, Some((id, version))).is_some()
    }
}

impl Gallery {
    pub(super) fn board_id(&self) -> Option<EntityId> {
        self.board.as_ref().map(Entity::entity_id)
    }

    pub(super) fn remember_items(&mut self, undo: ItemEdit, board: Option<EntityId>) {
        if undo.count() > 0 {
            self.history.record(board, Edit::Items(undo));
        }
    }

    pub(super) fn remember_folder(&mut self, before: Folder) {
        if let Some(after) = self.folder(&before.id).filter(|after| **after != before) {
            self.history.record(self.board_id(), Edit::Folder { expected: after.clone(), restore: before });
        }
    }

    pub(super) fn replace_items(&mut self, changed: Vec<Tile>) {
        for mut tile in changed {
            if let Some(&at) = self.index.get(&tile.id) {
                tile.thumb = self.tiles[at].thumb.take();
                self.tiles[at] = tile;
            }
        }
        self.refresh();
    }

    pub(super) fn history_step(&mut self, redo: bool, board: Option<Entity<Board>>, cx: &mut Context<Self>) {
        cx.notify();
        if self.session.opening || !self.can_edit_items() || self.confirm.is_some() {
            return;
        }
        let scope = board.as_ref().map(|b| (b.entity_id(), b.read(cx).version));
        let Some(at) = self.history.next(redo, scope) else {
            self.status = if redo { "Nothing to redo" } else { "Nothing to undo" }.into();
            return;
        };
        let step = self.history.stack_mut(redo).remove(at).unwrap();
        let origin = step.board;
        match step.edit {
            Edit::Layout(layout) => {
                let board = board.unwrap();
                self.status = if redo { "Redid board change" } else { "Undid board change" }.into();
                let inverse = board.update(cx, |board, cx| board.restore(*layout, self, cx));
                self.history.push(!redo, Step { board: origin, edit: Edit::Layout(Box::new(inverse)) });
            }
            Edit::Folder { expected, restore } => {
                let result = self.store.restore_folder(&expected, &restore);
                let inverse = result.map(|folder| {
                    if let Some(current) = self.folders.iter_mut().find(|f| f.id == folder.id) {
                        *current = folder;
                    }
                    self.refresh();
                    Edit::Folder { expected: restore.clone(), restore: expected.clone() }
                });
                self.finish_history(
                    redo,
                    at,
                    Step { board: origin, edit: Edit::Folder { expected, restore } },
                    inverse,
                );
            }
            Edit::Items(edit) if edit.count() >= BACKGROUND_BATCH => {
                self.session.saving_items = true;
                self.status = if redo { "Redoing changes…" } else { "Undoing changes…" }.into();
                let root = self.library_path();
                let revision = self.history.revision;
                let task = cx.background_spawn(async move {
                    let result = Store::open(&root).replay(&edit);
                    (edit, result)
                });
                cx.spawn(async move |this, cx| {
                    let (edit, result) = task.await;
                    let _ = this.update(cx, |gallery, cx| {
                        gallery.session.saving_items = false;
                        let inverse = gallery.replayed_items(result, cx);
                        if redo || gallery.history.revision == revision {
                            gallery.finish_history(redo, at, Step { board: origin, edit: Edit::Items(edit) }, inverse);
                        } else {
                            // A new edit while this undo ran has already invalidated redo.
                            gallery.status = match inverse {
                                Ok(_) => "Change undone".into(),
                                Err(err) => {
                                    gallery.rescan(false);
                                    format!("Couldn't undo: {err:#}").into()
                                }
                            };
                        }
                    });
                })
                .detach();
            }
            Edit::Items(edit) => {
                let result = self.store.replay(&edit);
                let inverse = self.replayed_items(result, cx);
                self.finish_history(redo, at, Step { board: origin, edit: Edit::Items(edit) }, inverse);
            }
        }
    }

    fn replayed_items(&mut self, result: anyhow::Result<SavedItems>, cx: &mut Context<Self>) -> anyhow::Result<Edit> {
        cx.notify();
        let saved = result?;
        self.replace_items(saved.tiles);
        if saved.undo.field == Field::Trashed {
            self.reconcile_trash(cx);
        }
        Ok(Edit::Items(saved.undo))
    }

    fn finish_history(&mut self, redo: bool, at: usize, step: Step, result: anyhow::Result<Edit>) {
        match result {
            Ok(edit) => {
                let verb = if redo { "Redid" } else { "Undid" };
                self.status = format!("{verb} {}", edit.label()).into();
                self.history.push(!redo, Step { board: step.board, edit });
            }
            Err(err) => {
                let action = if redo { "redo" } else { "undo" };
                self.status = format!("Couldn't {action}: {err:#}").into();
                let stack = self.history.stack_mut(redo);
                stack.insert(at.min(stack.len()), step);
                if stack.len() > LIMIT {
                    stack.pop_front();
                }
                self.rescan(false);
            }
        }
    }
}
