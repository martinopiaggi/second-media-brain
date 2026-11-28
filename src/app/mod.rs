mod board;
mod grid;
mod menu;
mod panels;
mod viewer;
mod widgets;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

use abacus_desktop::{
    Catalog, Direction, Layout, LibraryFolder, Query, Rect, SortKey, Stats, Tile, View, create_folder,
    delete_folders, delete_forever, folder_counts, grid_thumb, import_file, matching, rename_folder, restore,
    set_folders, set_name, set_notes, set_rating, set_tags, stats, subtree, tag_counts, trash,
};
use gpui::{
    ClipboardItem, Context, ExternalPaths, FocusHandle, KeyDownEvent, Modifiers, RenderImage, ScrollHandle, Window,
    div, prelude::*, px, rgb,
};
use smallvec::smallvec;

use board::Board;
use grid::Band;
use menu::{Menu, Picker};
use viewer::Viewer;
use widgets::*;

const TILE: f32 = 168.0;
const MIN_TILE: f32 = 96.0;
const MAX_TILE: f32 = 320.0;
const PAD: f32 = 12.0;
const BAR: f32 = 48.0;
const STATUS: f32 = 26.0;
const SIDEBAR: f32 = 220.0;
const INSPECTOR: f32 = 290.0;
const MAX_IN_FLIGHT: usize = 6;
const ADMIT_PER_FRAME: usize = 6;
const CACHE_LIMIT: usize = 480;

#[derive(Clone, PartialEq, Eq)]
enum Field {
    None,
    Search,
    Name,
    Tag,
    Notes,
    FolderName(String),
}

enum Confirm {
    DeleteForever(Vec<String>),
    EmptyTrash,
    DeleteFolder(String),
}

#[derive(Default)]
struct Thumbs {
    ready: HashMap<String, Arc<RenderImage>>,
    pending: VecDeque<(String, Arc<RenderImage>)>,
    in_flight: HashSet<String>,
    queued: VecDeque<String>,
    queued_set: HashSet<String>,
    failed: HashSet<String>,
}

pub struct Gallery {
    library: PathBuf,
    tiles: Vec<Tile>,
    index: HashMap<String, usize>,
    folders: Vec<LibraryFolder>,
    folder_ids: HashSet<String>,
    query: Query,
    shown: Vec<usize>,
    stats: Stats,
    tags: Vec<(String, usize)>,
    folder_counts: HashMap<String, usize>,
    selection: HashSet<String>,
    anchor: Option<String>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    viewport: (f32, f32),
    layout: Layout,
    captions: bool,
    /// Where each shown item sits in the grid, in `shown` order, and the height they take.
    boxes: Vec<Rect>,
    content_height: f32,
    /// Ids of the tiles built in the last frame: their thumbnails are the ones worth keeping.
    on_screen: Vec<String>,
    band: Option<Band>,
    menu: Option<Menu>,
    picker: Option<Picker>,
    tile_size: f32,
    thumbs: Thumbs,
    viewer: Option<Viewer>,
    viewer_gen: u64,
    stale: Vec<Arc<RenderImage>>,
    board: Option<Board>,
    field: Field,
    draft: String,
    status: String,
    confirm: Option<Confirm>,
    /// The keyboard shortcuts sheet is open.
    help: bool,
}

impl Gallery {
    pub fn new(catalog: Catalog, folders: Vec<LibraryFolder>, cx: &mut Context<Self>) -> Self {
        let prefs = Prefs::load();
        let mut gallery = Self {
            library: catalog.library,
            tiles: catalog.tiles,
            index: HashMap::new(),
            folders,
            folder_ids: HashSet::new(),
            query: Query { sort: prefs.sort, descending: prefs.descending, ..Query::default() },
            shown: Vec::new(),
            stats: Stats::default(),
            tags: Vec::new(),
            folder_counts: HashMap::new(),
            selection: HashSet::new(),
            anchor: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            viewport: (1400., 900.),
            layout: prefs.layout,
            captions: prefs.captions,
            boxes: Vec::new(),
            content_height: 0.,
            on_screen: Vec::new(),
            band: None,
            menu: None,
            picker: None,
            tile_size: prefs.tile,
            thumbs: Thumbs::default(),
            viewer: None,
            viewer_gen: 0,
            stale: Vec::new(),
            board: None,
            field: Field::None,
            draft: String::new(),
            status: String::new(),
            confirm: None,
            help: false,
        };
        gallery.refresh();
        gallery
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Recomputes everything derived from the tiles, the folders and the query. Call it after any change to them.
    fn refresh(&mut self) {
        self.index = self.tiles.iter().enumerate().map(|(index, tile)| (tile.id.clone(), index)).collect();
        self.folder_ids = self.folders.iter().map(|folder| folder.id.clone()).collect();
        if let View::Folder(id) = &self.query.view
            && !self.folder_ids.contains(id)
        {
            self.query.view = View::All;
        }
        self.shown = matching(&self.tiles, &self.folder_ids, &self.query);
        self.stats = stats(&self.tiles, &self.folder_ids);
        self.tags = tag_counts(&self.tiles);
        self.folder_counts = folder_counts(&self.tiles);
        let index = &self.index;
        self.selection.retain(|id| index.contains_key(id));
        let viewed_gone = self.viewer.as_ref().is_some_and(|viewer| !index.contains_key(&viewer.id));
        if viewed_gone {
            self.drop_viewer();
        }
    }

    fn tile(&self, id: &str) -> Option<&Tile> {
        self.index.get(id).and_then(|index| self.tiles.get(*index))
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.blur(cx);
        self.save_board();
        self.board = None;
        self.query.view = view;
        self.selection.clear();
        self.anchor = None;
        self.refresh();
        self.scroll_to_top();
        cx.notify();
    }

    fn set_query(&mut self, change: impl FnOnce(&mut Query), cx: &mut Context<Self>) {
        change(&mut self.query);
        self.refresh();
        self.scroll_to_top();
        self.save_prefs();
        cx.notify();
    }

    /// A new sort key starts in the direction people expect of it: names A to Z, everything else largest first.
    fn set_sort(&mut self, key: SortKey, descending: Option<bool>, cx: &mut Context<Self>) {
        let descending = descending.unwrap_or(if key == self.query.sort { self.query.descending } else { key != SortKey::Name });
        self.set_query(
            |query| {
                query.sort = key;
                query.descending = descending;
                query.seed = query.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            },
            cx,
        );
    }

    fn save_prefs(&self) {
        Prefs {
            tile: self.tile_size,
            sort: self.query.sort,
            descending: self.query.descending,
            layout: self.layout,
            captions: self.captions,
            library: Some(self.library.clone()),
        }
        .save();
    }

    fn choose_library(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open library".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = chosen.await else { return };
            let Some(library) = paths.pop() else { return };
            this.update(cx, |this, cx| {
                this.status = format!("Opening {}", library.display());
                cx.notify();
            })
            .ok();
            let task = cx.background_executor().spawn(async move {
                let catalog = abacus_desktop::load(&library, None)?;
                let folders = abacus_desktop::list_folders(&catalog.library)?;
                anyhow::Ok((catalog, folders))
            });
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok((catalog, folders)) => this.switch_library(catalog, folders),
                    Err(err) => this.status = format!("Couldn't open that library: {err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows another library in place of this one. Decoded thumbnails go back to the window to be freed.
    fn switch_library(&mut self, catalog: Catalog, folders: Vec<LibraryFolder>) {
        self.save_board();
        self.board = None;
        self.drop_viewer();
        let thumbs = std::mem::take(&mut self.thumbs);
        self.stale.extend(thumbs.ready.into_values());
        self.stale.extend(thumbs.pending.into_iter().map(|(_, image)| image));
        self.library = catalog.library;
        self.tiles = catalog.tiles;
        self.folders = folders;
        self.query.view = View::All;
        self.query.text.clear();
        self.selection.clear();
        self.anchor = None;
        self.field = Field::None;
        self.refresh();
        self.scroll_to_top();
        self.save_prefs();
        self.status = format!("Opened {}", self.library.display());
    }

    fn set_layout(&mut self, layout: Layout, captions: bool, cx: &mut Context<Self>) {
        self.layout = layout;
        self.captions = captions;
        self.save_prefs();
        cx.notify();
    }

    fn set_tile_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.tile_size = size.clamp(MIN_TILE, MAX_TILE);
        self.save_prefs();
        cx.notify();
    }

    // ---------- selection ----------

    /// The selected ids in the order the grid shows them; selected items the grid doesn't show come last.
    fn selected_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .shown
            .iter()
            .map(|index| &self.tiles[*index].id)
            .filter(|id| self.selection.contains(*id))
            .cloned()
            .collect();
        if ids.len() < self.selection.len() {
            let listed: HashSet<&String> = ids.iter().collect();
            let rest: Vec<String> = self.selection.iter().filter(|id| !listed.contains(id)).cloned().collect();
            ids.extend(rest);
        }
        ids
    }

    fn single(&self) -> Option<&Tile> {
        if self.selection.len() != 1 {
            return None;
        }
        self.selection.iter().next().and_then(|id| self.tile(id))
    }

    fn select_only(&mut self, id: &str) {
        self.selection = HashSet::from([id.to_string()]);
        self.anchor = Some(id.to_string());
    }

    fn click_tile(&mut self, id: &str, modifiers: Modifiers) {
        if modifiers.control || modifiers.platform {
            if !self.selection.remove(id) {
                self.selection.insert(id.to_string());
            }
            self.anchor = Some(id.to_string());
            return;
        }
        if modifiers.shift
            && let Some(anchor) = self.anchor.clone()
        {
            let place = |id: &str| self.shown.iter().position(|index| self.tiles[*index].id == id);
            if let (Some(from), Some(to)) = (place(&anchor), place(id)) {
                let (low, high) = if from <= to { (from, to) } else { (to, from) };
                self.selection = self.shown[low..=high].iter().map(|index| self.tiles[*index].id.clone()).collect();
                return;
            }
        }
        self.select_only(id);
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = self.shown.iter().map(|index| self.tiles[*index].id.clone()).collect();
        cx.notify();
    }

    // ---------- edits ----------

    fn report<T>(&mut self, result: anyhow::Result<T>, done: impl Into<String>) -> Option<T> {
        match result {
            Ok(value) => {
                self.status = done.into();
                Some(value)
            }
            Err(err) => {
                self.status = format!("{err:#}");
                None
            }
        }
    }

    /// Changes each tile, writes it, and keeps the change only once it is written. Stops at the first failure.
    fn edit_tiles(
        &mut self,
        ids: &[String],
        done: &str,
        change: impl Fn(&mut Tile),
        write: impl Fn(&Path, &Tile) -> anyhow::Result<()>,
    ) {
        let mut result = Ok(());
        for id in ids {
            let Some(&index) = self.index.get(id) else { continue };
            let mut next = self.tiles[index].clone();
            change(&mut next);
            if let Err(err) = write(&self.library, &next) {
                result = Err(err);
                break;
            }
            self.tiles[index] = next;
        }
        self.report(result, done);
        self.refresh();
    }

    fn rate(&mut self, rating: u8, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        let rating = match self.single() {
            Some(tile) if tile.rating == rating => 0,
            _ => rating,
        };
        self.edit_tiles(
            &ids,
            "Rating saved",
            |tile| tile.rating = rating,
            |library, tile| set_rating(library, &tile.id, tile.rating),
        );
        cx.notify();
    }

    fn add_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        self.edit_tiles(
            &ids,
            "Tag added",
            |tile| {
                if !tile.tags.iter().any(|have| have.eq_ignore_ascii_case(&tag)) {
                    tile.tags.push(tag.clone());
                }
            },
            |library, tile| set_tags(library, &tile.id, &tile.tags),
        );
        cx.notify();
    }

    fn remove_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        self.edit_tiles(
            &ids,
            "Tag removed",
            |tile| tile.tags.retain(|have| !have.eq_ignore_ascii_case(&tag)),
            |library, tile| set_tags(library, &tile.id, &tile.tags),
        );
        cx.notify();
    }

    /// For one item, toggles the folder. For many, adds them all unless all are in it already.
    fn toggle_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        let all_in = ids
            .iter()
            .filter_map(|id| self.tile(id))
            .all(|tile| tile.folders.contains(&folder));
        self.edit_tiles(
            &ids,
            if all_in { "Removed from the folder" } else { "Added to the folder" },
            |tile| {
                tile.folders.retain(|have| have != &folder);
                if !all_in {
                    tile.folders.push(folder.clone());
                }
            },
            |library, tile| set_folders(library, &tile.id, &tile.folders),
        );
        cx.notify();
    }

    fn add_to_folder(&mut self, ids: Vec<String>, folder: String, cx: &mut Context<Self>) {
        let name = self.folders.iter().find(|have| have.id == folder).map(|have| have.name.clone()).unwrap_or_default();
        self.edit_tiles(
            &ids,
            &format!("Added {} to {name}", plural(ids.len())),
            |tile| {
                if !tile.folders.contains(&folder) {
                    tile.folders.push(folder.clone());
                }
            },
            |library, tile| set_folders(library, &tile.id, &tile.folders),
        );
        cx.notify();
    }

    fn trash_selection(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if self.query.view == View::Trash {
            if !ids.is_empty() {
                self.confirm = Some(Confirm::DeleteForever(ids));
                cx.notify();
            }
            return;
        }
        self.trash_ids(ids, cx);
    }

    fn trash_ids(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let ids: Vec<String> = ids.into_iter().filter(|id| self.tile(id).is_some_and(|tile| tile.trashed.is_none())).collect();
        if ids.is_empty() {
            return;
        }
        let count = ids.len();
        if let Some(stamp) = self.report(trash(&self.library, &ids), format!("Moved {} to the trash", plural(count))) {
            for id in &ids {
                if let Some(&index) = self.index.get(id) {
                    self.tiles[index].trashed = Some(stamp);
                }
            }
        }
        self.drop_viewer();
        self.refresh();
        cx.notify();
    }

    fn restore_selection(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        if self.report(restore(&self.library, &ids), format!("Restored {}", plural(ids.len()))).is_some() {
            for id in &ids {
                if let Some(&index) = self.index.get(id) {
                    self.tiles[index].trashed = None;
                }
            }
        }
        self.refresh();
        cx.notify();
    }

    fn run_confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.take() else { return };
        match confirm {
            Confirm::DeleteForever(ids) => self.delete_tiles(ids),
            Confirm::EmptyTrash => {
                let ids = self.tiles.iter().filter(|tile| tile.trashed.is_some()).map(|tile| tile.id.clone()).collect();
                self.delete_tiles(ids);
            }
            Confirm::DeleteFolder(id) => {
                let ids = subtree(&self.folders, &id);
                if self.report(delete_folders(&self.library, &ids), "Folder deleted").is_some() {
                    self.folders.retain(|folder| !ids.contains(&folder.id));
                    if let Some(board) = &self.board
                        && board.folder.as_ref().is_some_and(|folder| ids.contains(folder))
                    {
                        self.board = None;
                    }
                }
                self.refresh();
            }
        }
        cx.notify();
    }

    fn delete_tiles(&mut self, ids: Vec<String>) {
        let doomed: Vec<&Tile> = ids.iter().filter_map(|id| self.tile(id)).collect();
        let count = doomed.len();
        let result = delete_forever(&self.library, &doomed);
        if self.report(result, format!("Deleted {} for good", plural(count))).is_some() {
            let gone: HashSet<String> = ids.into_iter().collect();
            self.tiles.retain(|tile| !gone.contains(&tile.id));
            for id in &gone {
                if let Some(image) = self.thumbs.ready.remove(id) {
                    self.stale.push(image);
                }
            }
        }
        self.refresh();
    }

    fn new_folder(&mut self, parent: Option<String>, cx: &mut Context<Self>) {
        let created = create_folder(&self.library, "New folder", parent.as_deref());
        if let Some(folder) = self.report(created, "Folder created") {
            let id = folder.id.clone();
            self.draft = folder.name.clone();
            self.folders.push(folder);
            self.set_view(View::Folder(id.clone()), cx);
            self.field = Field::FolderName(id);
        }
        cx.notify();
    }

    // ---------- typing ----------

    /// Leaving a field keeps what was typed in it, as the web app saves on blur. A half-typed tag is dropped.
    fn blur(&mut self, cx: &mut Context<Self>) {
        match self.field {
            Field::None => {}
            Field::Search | Field::Tag => self.field = Field::None,
            Field::Name | Field::Notes | Field::FolderName(_) => self.commit_field(cx),
        }
    }

    fn start_field(&mut self, field: Field, cx: &mut Context<Self>) {
        if self.field == field {
            return;
        }
        self.blur(cx);
        self.draft = match &field {
            Field::Search => self.query.text.clone(),
            Field::Name => self.single().map(|tile| tile.name.clone()).unwrap_or_default(),
            Field::Notes => self.single().map(|tile| tile.notes.clone()).unwrap_or_default(),
            Field::FolderName(id) => self
                .folders
                .iter()
                .find(|folder| &folder.id == id)
                .map(|folder| folder.name.clone())
                .unwrap_or_default(),
            Field::Tag | Field::None => String::new(),
        };
        self.field = field;
        cx.notify();
    }

    fn commit_field(&mut self, cx: &mut Context<Self>) {
        let field = std::mem::replace(&mut self.field, Field::None);
        let draft = self.draft.trim().to_string();
        let ids = self.selected_ids();
        match field {
            Field::None | Field::Search => {}
            Field::Name if !draft.is_empty() => self.edit_tiles(
                &ids[..ids.len().min(1)],
                "Name saved",
                |tile| tile.name = draft.clone(),
                |library, tile| set_name(library, &tile.id, &tile.name),
            ),
            Field::Name => {}
            Field::Notes => self.edit_tiles(
                &ids[..ids.len().min(1)],
                "Notes saved",
                |tile| tile.notes = draft.clone(),
                |library, tile| set_notes(library, &tile.id, &tile.notes),
            ),
            Field::Tag if !draft.is_empty() => {
                self.add_tag(draft, cx);
                self.field = Field::Tag;
                self.draft.clear();
            }
            Field::Tag => {}
            Field::FolderName(id) if !draft.is_empty() => {
                if self.report(rename_folder(&self.library, &id, &draft), "Folder renamed").is_some()
                    && let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id)
                {
                    folder.name = draft;
                }
            }
            Field::FolderName(_) => {}
        }
        cx.notify();
    }

    fn type_into_field(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let command = keystroke.modifiers.control || keystroke.modifiers.platform;
        let searching = self.field == Field::Search;
        match keystroke.key.as_str() {
            "escape" => {
                if searching {
                    self.draft.clear();
                }
                self.field = Field::None;
            }
            "enter" => self.commit_field(cx),
            "backspace" if command => self.draft.clear(),
            "backspace" => {
                self.draft.pop();
            }
            "v" if command => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.draft.push_str(text.lines().next().unwrap_or_default());
                }
            }
            _ if command || keystroke.modifiers.alt => {}
            _ => {
                if let Some(typed) = keystroke.key_char.as_deref() {
                    self.draft.push_str(typed);
                }
            }
        }
        if searching && self.draft != self.query.text {
            let text = self.draft.clone();
            self.set_query(|query| query.text = text, cx);
        }
        cx.notify();
    }

    // ---------- keys ----------

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        let command = keystroke.modifiers.control || keystroke.modifiers.platform;
        if self.confirm.is_some() {
            match key {
                "enter" => self.run_confirmed(cx),
                "escape" => {
                    self.confirm = None;
                    cx.notify();
                }
                _ => {}
            }
            return;
        }
        if self.menu.is_some() || self.picker.is_some() || self.help {
            if key == "escape" || (self.help && key == "/" && keystroke.modifiers.shift) {
                self.menu = None;
                self.picker = None;
                self.help = false;
                cx.notify();
            }
            return;
        }
        if command && key == "f" {
            self.start_field(Field::Search, cx);
            return;
        }
        if self.field != Field::None {
            self.type_into_field(event, cx);
            return;
        }
        if command {
            match key {
                "a" if self.viewer.is_none() => self.select_all(cx),
                "c" => self.copy_paths(cx),
                _ => {}
            }
            return;
        }
        if keystroke.modifiers.alt {
            return;
        }
        match key {
            "escape" => {
                if self.viewer.is_some() {
                    self.close_viewer(cx);
                } else if self.board.is_some() {
                    self.board = None;
                } else {
                    self.selection.clear();
                    self.anchor = None;
                }
                cx.notify();
            }
            "space" => match &self.viewer {
                Some(_) => self.close_viewer(cx),
                None => {
                    let id = self
                        .anchor
                        .clone()
                        .filter(|id| self.selection.contains(id))
                        .or_else(|| self.shown.first().map(|index| self.tiles[*index].id.clone()));
                    if let Some(id) = id {
                        self.open_viewer(id, window, cx);
                    }
                }
            },
            "right" if self.viewer.is_some() => self.step_viewer(1, window, cx),
            "left" if self.viewer.is_some() => self.step_viewer(-1, window, cx),
            "down" if self.viewer.is_some() => self.step_viewer(1, window, cx),
            "up" if self.viewer.is_some() => self.step_viewer(-1, window, cx),
            "right" if self.board.is_none() => self.move_selection(Direction::Right, cx),
            "left" if self.board.is_none() => self.move_selection(Direction::Left, cx),
            "down" if self.board.is_none() => self.move_selection(Direction::Down, cx),
            "up" if self.board.is_none() => self.move_selection(Direction::Up, cx),
            "enter" => {
                if let Some(path) = self.current_file() {
                    open_with_system(&path);
                }
            }
            "0" | "1" | "2" | "3" | "4" | "5" => self.rate(key.parse().unwrap_or(0), cx),
            "delete" => self.trash_selection(cx),
            "/" if keystroke.modifiers.shift => {
                self.help = true;
                cx.notify();
            }
            "?" => {
                self.help = true;
                cx.notify();
            }
            "/" => self.start_field(Field::Search, cx),
            "b" => self.toggle_board(cx),
            "[" => self.set_tile_size(self.tile_size - 24., cx),
            "]" => self.set_tile_size(self.tile_size + 24., cx),
            _ => {}
        }
    }

    fn current_file(&self) -> Option<PathBuf> {
        let id = match &self.viewer {
            Some(viewer) => viewer.id.clone(),
            None => self.single()?.id.clone(),
        };
        self.tile(&id)?.file.clone()
    }

    fn copy_paths(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = match &self.viewer {
            Some(viewer) => vec![viewer.id.clone()],
            None => self.selected_ids(),
        }
        .iter()
        .filter_map(|id| self.tile(id)?.file.as_ref().map(|path| path.display().to_string()))
        .collect();
        if paths.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
        self.status = if paths.len() == 1 { "Path copied".into() } else { format!("{} paths copied", paths.len()) };
        cx.notify();
    }

    // ---------- import ----------

    fn import_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = paths.into_iter().filter(|path| path.is_file()).collect();
        if files.is_empty() {
            self.status = "Only files can be imported".into();
            cx.notify();
            return;
        }
        let library = self.library.clone();
        let folder = match &self.query.view {
            View::Folder(id) => Some(id.clone()),
            _ => None,
        };
        self.status = format!("Importing {}", plural(files.len()));
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            files
                .iter()
                .map(|path| import_file(&library, path, folder.as_deref()).map_err(|err| format!("{}: {err:#}", path.display())))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| {
                let mut added = 0;
                let mut failures = Vec::new();
                for result in results {
                    match result {
                        Ok(tile) => {
                            this.tiles.insert(0, tile);
                            added += 1;
                        }
                        Err(err) => failures.push(err),
                    }
                }
                this.status = match failures.first() {
                    Some(err) => format!("Imported {}, {} failed: {err}", added, failures.len()),
                    None => format!("Imported {}", plural(added)),
                };
                this.refresh();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---------- thumbnails ----------

    fn admit(&mut self, window: &mut Window) {
        for _ in 0..ADMIT_PER_FRAME {
            let Some((id, image)) = self.thumbs.pending.pop_front() else { break };
            if let Some(old) = self.thumbs.ready.insert(id, image) {
                let _ = window.drop_image(old);
            }
        }
        self.evict(window);
    }

    fn evict(&mut self, window: &mut Window) {
        if self.thumbs.ready.len() <= CACHE_LIMIT {
            return;
        }
        let keep = self.kept_ids();
        let doomed: Vec<String> = self.thumbs.ready.keys().filter(|id| !keep.contains(*id)).cloned().collect();
        for id in doomed {
            if self.thumbs.ready.len() <= CACHE_LIMIT - 80 {
                break;
            }
            if let Some(image) = self.thumbs.ready.remove(&id) {
                let _ = window.drop_image(image);
            }
        }
    }

    fn kept_ids(&self) -> HashSet<String> {
        if let Some(board) = &self.board {
            return board.ids.iter().cloned().collect();
        }
        self.on_screen.iter().cloned().collect()
    }

    fn want(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        for id in ids {
            let thumbs = &self.thumbs;
            if thumbs.ready.contains_key(&id)
                || thumbs.failed.contains(&id)
                || thumbs.in_flight.contains(&id)
                || thumbs.queued_set.contains(&id)
                || thumbs.pending.iter().any(|(have, _)| have == &id)
                || thumbs.queued.len() >= 120
            {
                continue;
            }
            if self.tile(&id).and_then(thumb_source).is_some() {
                self.thumbs.queued_set.insert(id.clone());
                self.thumbs.queued.push_back(id);
            }
        }
        self.pump(cx);
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.thumbs.in_flight.len() < MAX_IN_FLIGHT {
            let Some(id) = self.thumbs.queued.pop_front() else { break };
            self.thumbs.queued_set.remove(&id);
            let Some(source) = self.tile(&id).and_then(thumb_source) else { continue };
            self.thumbs.in_flight.insert(id.clone());
            let cache_id = id.clone();
            let task = cx.background_executor().spawn(async move {
                grid_thumb(&cache_id, &source).and_then(to_image)
            });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                this.update(cx, |this, cx| {
                    this.thumbs.in_flight.remove(&id);
                    match result {
                        Ok(image) => this.thumbs.pending.push_back((id, image)),
                        Err(_) => {
                            this.thumbs.failed.insert(id);
                        }
                    }
                    this.pump(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn drop_stale(&mut self, window: &mut Window) {
        for image in self.stale.drain(..) {
            let _ = window.drop_image(image);
        }
    }

}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.viewport = (viewport.width.as_f32(), viewport.height.as_f32());
        self.arrange_grid();
        self.admit(window);
        self.drop_stale(window);
        if !self.thumbs.pending.is_empty() {
            window.request_animation_frame();
        }

        let main = if self.board.is_some() {
            self.board_layer(window, cx).into_any_element()
        } else {
            self.grid(cx).into_any_element()
        };
        let viewer = self.viewer_layer(window, cx);
        let confirm = self.confirm_layer(cx);
        let menu = self.menu_layer(cx);
        let picker = self.picker_layer(cx);
        let help = self.help.then(|| self.help_layer(cx));

        div()
            .id("abacus")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key(event, window, cx)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.import_paths(paths.paths().to_vec(), cx)))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.toolbar(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(cx))
                    .child(div().flex_1().min_w_0().h_full().child(main))
                    .children(self.inspector(cx)),
            )
            .child(self.status_bar())
            .children(viewer)
            .children(picker)
            .children(menu)
            .children(help)
            .children(confirm)
    }
}

/// What a tile drag carries: the items, for dropping on a folder or the trash, and their files, for other apps.
#[derive(Clone)]
struct Dragged {
    ids: Arc<Vec<String>>,
    files: Arc<Vec<PathBuf>>,
}

struct DragPreview {
    count: usize,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(rgb(ACCENT))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(plural(self.count))
    }
}

struct Prefs {
    tile: f32,
    sort: SortKey,
    descending: bool,
    layout: Layout,
    captions: bool,
    /// The library last opened, used when none is named on the command line.
    library: Option<PathBuf>,
}

/// The library opened last time, if it still exists.
pub fn remembered_library() -> Option<PathBuf> {
    Prefs::load().library.filter(|path| path.is_dir())
}

impl Prefs {
    fn path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        base.join("Abacus").join("desktop.json")
    }

    fn load() -> Self {
        let value: serde_json::Value = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let tile = value["tile"].as_f64().map(|tile| tile as f32).filter(|tile| (MIN_TILE..=MAX_TILE).contains(tile));
        let sort = value["sort"].as_str().and_then(|name| SortKey::ALL.into_iter().find(|key| key.label() == name));
        let layout = value["layout"].as_str().and_then(|name| Layout::ALL.into_iter().find(|layout| layout.label() == name));
        Prefs {
            tile: tile.unwrap_or(TILE),
            sort: sort.unwrap_or(SortKey::Created),
            descending: value["descending"].as_bool().unwrap_or(true),
            layout: layout.unwrap_or(Layout::Masonry),
            captions: value["captions"].as_bool().unwrap_or(true),
            library: value["library"].as_str().map(PathBuf::from),
        }
    }

    /// Best effort: losing a preference is not worth interrupting anyone.
    fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let value = serde_json::json!({
            "tile": self.tile,
            "sort": self.sort.label(),
            "descending": self.descending,
            "layout": self.layout.label(),
            "captions": self.captions,
            "library": self.library.as_ref().map(|path| path.display().to_string()),
        });
        let _ = std::fs::write(path, format!("{value:#}\n"));
    }
}

/// What the grid thumbnail is made from: the server's thumbnail, or else the file itself (decoded, or a frame
/// the system makes of a video).
fn thumb_source(tile: &Tile) -> Option<PathBuf> {
    tile.thumb.clone().or_else(|| tile.file.clone())
}

fn to_image((width, height, bgra): (u32, u32, Vec<u8>)) -> anyhow::Result<Arc<RenderImage>> {
    let frame = abacus_desktop::frame_from_bgra(width, height, bgra)?;
    Ok(Arc::new(RenderImage::new(smallvec![frame])))
}

/// Library paths mix separators (`files\<id>/<name>`); Explorer only understands backslashes.
fn native(path: &Path) -> PathBuf {
    path.components().collect()
}

fn open_with_system(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer").arg(native(path)).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// Opens the folder holding the file, with the file selected.
fn reveal_in_folder(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", native(path).display()))
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(parent) = path.parent() {
            let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

fn plural(count: usize) -> String {
    if count == 1 { "1 item".into() } else { format!("{count} items") }
}
