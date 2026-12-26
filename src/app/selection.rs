use std::{collections::HashSet, path::PathBuf};

use gpui::{Context, Modifiers, MouseButton, Window};
use second_media_brain::{catalog::Tile, layout::Direction};

use super::{Gallery, GalleryEvent, command};

impl Gallery {
    // A board can show folder members outside the grid's filters. Preview also has its own current item.
    fn uses_grid_selection(&self) -> bool {
        self.board.is_none() && self.viewer.is_none()
    }

    pub(super) fn reconcile_selection(&mut self) {
        let scope = if self.uses_grid_selection() { &self.places } else { &self.index };
        self.selection.retain(|id| scope.contains_key(id));
        if self.anchor.as_ref().is_some_and(|id| !scope.contains_key(id)) {
            self.anchor = None;
        }
    }

    pub(super) fn reconcile_trash(&mut self, cx: &mut Context<Self>) {
        let trash = self.query.view == super::View::Trash;
        self.selection.retain(|id| self.tiles[self.index[id]].trashed.is_some() == trash);
        if self.anchor.as_ref().is_some_and(|id| !self.selection.contains(id)) {
            self.anchor = None;
        }
        if let Some(viewer) = &self.viewer
            && !self.selection.contains(viewer.read(cx).id())
        {
            self.close_viewer(cx);
        }
    }

    pub(super) fn restrict_to_board(&mut self, ids: &[String]) {
        if self.viewer.is_none() {
            let visible: HashSet<_> = ids.iter().collect();
            self.selection.retain(|id| visible.contains(id));
            if self.anchor.as_ref().is_some_and(|id| !visible.contains(id)) {
                self.anchor = None;
            }
        }
    }

    pub(super) fn selected_ids(&self) -> Vec<String> {
        let scope = if self.uses_grid_selection() { &self.places } else { &self.index };
        let mut ids: Vec<_> = self
            .selection
            .iter()
            .filter(|id| scope.contains_key(*id))
            .map(|id| (self.places.get(id).copied().unwrap_or(usize::MAX), id))
            .collect();
        ids.sort_unstable();
        ids.into_iter().map(|(_, id)| id.clone()).collect()
    }

    pub(super) fn single(&self) -> Option<&Tile> {
        match self.selection.len() {
            1 => self.selection.iter().next().and_then(|id| self.tile(id)),
            _ => None,
        }
    }

    /// What dragging the item carries: the selection when the item is part of it, else the item alone.
    pub(super) fn drag_set(&self, id: &str) -> Vec<String> {
        if self.place(id).is_none() {
            Vec::new()
        } else if self.selection.contains(id) {
            self.selected_ids()
        } else {
            vec![id.to_string()]
        }
    }

    pub(super) fn files_of(&self, ids: &[String]) -> Vec<PathBuf> {
        ids.iter().filter_map(|id| self.tile(id)?.file.clone()).collect()
    }

    pub(super) fn select_only(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selection = HashSet::from([id.to_string()]);
        self.anchor = Some(id.to_string());
        cx.notify();
    }

    pub(super) fn set_selection(&mut self, selection: HashSet<String>, cx: &mut Context<Self>) {
        if selection != self.selection {
            self.selection = selection;
            self.reconcile_selection();
            cx.notify();
        }
    }

    pub(super) fn click_tile(&mut self, id: &str, modifiers: Modifiers, cx: &mut Context<Self>) {
        if command(&modifiers) {
            if !self.selection.remove(id) {
                self.selection.insert(id.to_string());
            }
            self.anchor = Some(id.to_string());
        } else if modifiers.shift
            && let Some((from, to)) =
                self.anchor.as_deref().and_then(|anchor| Some((self.place(anchor)?, self.place(id)?)))
        {
            let (low, high) = (from.min(to), from.max(to));
            self.selection = (low..=high).map(|place| self.shown_tile(place).id.clone()).collect();
        } else if !self.selection.contains(id) || self.selection.len() == 1 {
            self.selection = HashSet::from([id.to_string()]);
            self.anchor = Some(id.to_string());
        }
        cx.notify();
    }

    /// A plain click on a tile of a selection selects only it, once the button comes up without a drag: pressing
    /// it must leave the selection whole, to drag them all.
    pub(super) fn release_tile(&mut self, id: &str, modifiers: Modifiers, cx: &mut Context<Self>) {
        if !command(&modifiers) && !modifiers.shift && self.selection.len() > 1 && self.selection.contains(id) {
            self.select_only(id, cx);
        }
    }

    // The second press may even be over the newly opened inspector. Intercept it before either pane handles it.
    pub(super) fn finish_double_click(
        &mut self,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.last_tile_click.take()
            && event.button == MouseButton::Left
            && event.click_count == 2
            && self.board.is_none()
            && self.viewer.is_none()
        {
            cx.stop_propagation();
            self.open_viewer(&id, window, cx);
        }
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = self.shown.iter().map(|&at| self.tiles[at].id.clone()).collect();
        cx.notify();
    }

    pub(super) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.clear();
        self.anchor = None;
        cx.notify();
    }

    pub(super) fn move_selection(&mut self, direction: Direction, cx: &mut Context<Self>) {
        if self.shown.is_empty() {
            return;
        }
        let current = self.anchor.as_deref().and_then(|anchor| self.place(anchor));
        let next = match current {
            Some(place) => self.grid.read(cx).neighbor(place, direction).unwrap_or(place),
            None => 0,
        };
        self.select_place(next, cx);
    }

    pub(super) fn select_place(&mut self, place: usize, cx: &mut Context<Self>) {
        let id = self.shown_tile(place).id.clone();
        self.select_only(&id, cx);
        cx.emit(GalleryEvent::Reveal(id));
    }
}
