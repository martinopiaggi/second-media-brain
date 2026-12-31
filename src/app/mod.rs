mod board;
mod colors;
mod editor;
mod export;
mod extension;
mod grid;
mod history;
mod imports;
mod input;
mod inspector;
mod menu;
mod overlay;
mod prefs;
mod root;
mod selection;
mod session;
mod settings;
mod shortcuts;
mod sidebar;
mod system;
mod theme;
mod thumbs;
mod toolbar;
mod viewer;
mod watch;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use gpui::{
    AnyView, AnyWindowHandle, App, ClipboardItem, Context, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    KeyDownEvent, Modifiers, MouseButton, Pixels, Point, SharedString, StyleRefinement, Subscription, Window, div,
    prelude::*, px,
};
use second_media_brain::{
    catalog::{Catalog, Folder, Tile},
    color,
    layout::{Direction, Layout},
    query::{self, Query, SortKey, Stats, Tree, View},
    store::{self, Field, Store},
};

use board::{Board, BoardEvent, Place};
use gpui::WindowAppearance;
use grid::Grid;
use input::{InputEvent, TextInput};
use inspector::Inspector;
use menu::{Confirm, Menu, MenuKind, Picker};
use prefs::{Float, MAX_TILE, MIN_TILE, Prefs};
use second_media_brain::appearance::{Appearance, Change};
use session::{LibrarySession, PendingConfirmation};
use settings::Settings;
use sidebar::Sidebar;
use theme::*;
use thumbs::{Thumbs, ThumbsEvent};
use toolbar::Toolbar;
use viewer::Viewer;

pub use extension::connect as connect_extension;
pub use input::bindings as input_bindings;
pub use prefs::{data_dir, remembered_library};
pub use root::Root;
#[cfg(target_os = "macos")]
pub use system::macos::mac_menu;
// Only main's Windows path, with no console to print to, calls it.
#[cfg(windows)]
pub use system::alert;

const SIDEBAR: f32 = 240.;
const INSPECTOR: f32 = 300.;
const INSET: f32 = 8.;
const TOOLBAR: f32 = 52.;
const STATUS: f32 = 34.;
const TILE_ZOOM: f32 = 1.2;

/// What the grid should do after the gallery changed: it owns the scroll position.
pub enum GalleryEvent {
    ViewChanged,
    Reveal(String),
}

/// The library on screen: its items and folders, what is shown and selected, and the views that draw them. Views
/// read this and are told when it changes; whatever moves at frame rate (scrolling, zooming, dragging) lives in the
/// view it belongs to, so the rest of the window isn't drawn again for it.
pub struct Gallery {
    store: Store,
    session: LibrarySession,
    history: history::History,
    metadata_watch: Option<watch::Watch>,
    pub(super) tiles: Vec<Tile>,
    index: HashMap<String, usize>,
    pub(super) folders: Vec<Folder>,
    pub(super) tree: Tree,
    folder_ids: HashSet<String>,
    pub(super) query: Query,
    search_error: Option<String>,
    pub(super) shown: Vec<usize>,
    places: HashMap<String, usize>,
    pub(super) stats: Stats,
    pub(super) tags: Vec<(String, usize)>,
    tag_tree: Tree,
    collapsed_tags: HashSet<String>,
    pub(super) folder_counts: HashMap<String, usize>,
    /// The item each folder shows on its card: the newest one with a picture.
    pub(super) covers: HashMap<String, usize>,
    /// The colours of the pictures, for search by colour, read the first time a colour is searched.
    colors: color::Index,
    pub(super) indexing_colors: bool,
    /// The Filter menu's field for a colour code.
    color_code: Entity<TextInput>,
    pub(super) selection: HashSet<String>,
    anchor: Option<String>,
    /// Retain the first click's target even if opening the inspector reflows the whole grid.
    last_tile_click: Option<String>,
    pub(super) prefs: Prefs,
    /// The library's look, which every view wears.
    pub(super) appearance: Appearance,
    pub(super) status: SharedString,
    /// Bumped whenever what the grid shows changes.
    pub(super) revision: u64,
    /// The folder being renamed in the sidebar.
    pub(super) renaming: Option<String>,
    menu: Option<Menu>,
    picker: Option<Picker>,
    confirm: Option<PendingConfirmation>,
    /// Settings, or another dialog over the window.
    dialog: Option<AnyView>,
    zoom_save: Option<gpui::Task<()>>,
    /// The status line's message, and when it was last seen to change: it fades after a while.
    status_seen: SharedString,
    status_timer: Option<gpui::Task<()>>,
    focus: FocusHandle,
    pub(super) thumbs: Entity<Thumbs>,
    toolbar: Entity<Toolbar>,
    sidebar: Entity<Sidebar>,
    sidebar_hidden: bool,
    details_hidden: bool,
    can_blur: bool,
    grid: Entity<Grid>,
    inspector: Entity<Inspector>,
    viewer: Option<Entity<Viewer>>,
    board: Option<Entity<Board>>,
    board_events: Option<Subscription>,
    /// Boards floating in windows of their own, over other programs.
    floating: Vec<AnyWindowHandle>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<GalleryEvent> for Gallery {}

impl Focusable for Gallery {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Gallery {
    pub fn new(catalog: Catalog, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut prefs = Prefs::load();
        prefs.library = Some(catalog.library.clone());
        let this = cx.entity();
        let focus = cx.focus_handle();
        let thumbs = cx.new(|cx| Thumbs::new(&catalog.library, cx));
        let toolbar = cx.new(|cx| Toolbar::new(&this, window, cx));
        let sidebar = cx.new(|cx| Sidebar::new(&this, window, cx));
        let grid = cx.new(|cx| Grid::new(&this, thumbs.clone(), focus.clone(), cx));
        let inspector = cx.new(|cx| Inspector::new(&this, thumbs.clone(), window, cx));
        let color_code = cx.new(|cx| TextInput::new("#1e88e5", window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&color_code, window, |this, _, event: &InputEvent, window, cx| {
                this.on_color_code(*event, window, cx)
            }),
            cx.subscribe(&thumbs, |this, _, event: &ThumbsEvent, cx| {
                let ThumbsEvent::Failed(message) = event;
                this.status = message.clone().into();
                cx.notify();
            }),
            cx.observe_self(|this, cx| this.expire_status(cx)),
            cx.observe_window_appearance(window, |this, window, _| this.wear(window)),
        ];
        let store = Store::open(&catalog.library);
        let (appearance, problem) = stored_appearance(&store);
        let mut gallery = Gallery {
            store,
            session: LibrarySession::default(),
            history: history::History::default(),
            metadata_watch: None,
            tiles: catalog.tiles,
            index: HashMap::new(),
            folders: catalog.folders,
            tree: Tree::default(),
            folder_ids: HashSet::new(),
            query: Query { sort: prefs.sort, descending: prefs.descending, ..Query::default() },
            shown: Vec::new(),
            search_error: None,
            places: HashMap::new(),
            stats: Stats::default(),
            tags: Vec::new(),
            tag_tree: Tree::default(),
            collapsed_tags: HashSet::new(),
            folder_counts: HashMap::new(),
            covers: HashMap::new(),
            colors: color::Index::default(),
            indexing_colors: false,
            color_code,
            selection: HashSet::new(),
            anchor: None,
            last_tile_click: None,
            prefs,
            appearance,
            status: problem.map(SharedString::from).unwrap_or_default(),
            revision: 0,
            renaming: None,
            menu: None,
            picker: None,
            confirm: None,
            dialog: None,
            zoom_save: None,
            status_seen: SharedString::default(),
            status_timer: None,
            focus,
            thumbs,
            toolbar,
            sidebar,
            sidebar_hidden: false,
            details_hidden: false,
            // GPUI can ask Wayland for compositor blur. On X11 it only offers raw transparency.
            can_blur: cx.compositor_name() != "X11",
            grid,
            inspector,
            viewer: None,
            board: None,
            board_events: None,
            floating: Vec::new(),
            _subscriptions: subscriptions,
        };
        gallery.refresh();
        gallery.watch_metadata(window, cx);
        gallery.save_prefs();
        gallery.wear(window);
        let weak = this.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |gallery, cx| gallery.finish_session(cx)).unwrap_or(true)
        });
        gallery
    }

    /// Puts the library's appearance on the window, which is drawn again in it, title bar included.
    fn wear(&self, window: &mut Window) {
        let system_dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let _dark = theme::wear(self.appearance, system_dark);
        #[cfg(target_os = "macos")]
        system::macos::title_bar(window, self.appearance.scheme);
        #[cfg(not(target_os = "macos"))]
        system::title_bar(window, _dark);
        window.set_background_appearance(if self.frosted() && self.can_blur {
            gpui::WindowBackgroundAppearance::Blurred
        } else {
            gpui::WindowBackgroundAppearance::Opaque
        });
        window.refresh();
    }

    fn frosted(&self) -> bool {
        self.prefs.frosted && !(self.appearance.oled && is_dark())
    }

    fn toggle_frosted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prefs.frosted = !self.prefs.frosted;
        self.save_prefs();
        self.wear(window);
        cx.notify();
    }

    /// One choice of Settings, Appearance: worn at once, and written to the library for every device.
    pub(super) fn change_appearance(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        self.appearance = self.appearance.with(change);
        if let Err(err) = self.store.change_appearance(change) {
            self.status = format!("Couldn't save the appearance: {err:#}").into();
        }
        self.wear(window);
        cx.notify();
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let gallery = cx.entity();
        let accent = self.appearance.accent;
        self.dialog = Some(cx.new(|cx| Settings::new(&gallery, accent, window, cx)).into());
        cx.notify();
    }

    /// Everything derived from the items, the folders and the query. Run it after changing any of them.
    fn refresh(&mut self) {
        self.last_tile_click = None;
        self.index = self.tiles.iter().enumerate().map(|(at, tile)| (tile.id.clone(), at)).collect();
        self.folder_ids = self.folders.iter().map(|folder| folder.id.clone()).collect();
        self.tree = Tree::new(&self.folders);
        if let View::Folder(id) = &self.query.view
            && !self.folder_ids.contains(id)
        {
            self.query.view = View::All;
        }
        self.search_error = None;
        self.shown = query::try_matching(&self.tiles, &self.folder_ids, &self.query).unwrap_or_else(|error| {
            let message = error.to_string();
            let reason = message.lines().last().unwrap_or("Invalid pattern").trim_start_matches("error: ");
            self.search_error = Some(reason.to_string());
            Vec::new()
        });
        if let Some(color) = self.query.color.as_deref().and_then(color::parse) {
            // Text search preserves the chosen sort; colour alone ranks results by similarity.
            let rank = !self.query.has_search();
            color::keep_matching(&mut self.shown, &self.tiles, &self.colors, color, rank);
        }
        self.places = self.shown.iter().enumerate().map(|(place, &at)| (self.tiles[at].id.clone(), place)).collect();
        self.stats = query::stats(&self.tiles, &self.folder_ids);
        self.tags = query::tag_counts(&self.tiles);
        self.tag_tree = Tree::tags(&self.tags);
        self.folder_counts = query::folder_counts(&self.tiles);
        self.covers.clear();
        for (at, tile) in self.tiles.iter().enumerate().filter(|(_, tile)| tile.trashed.is_none() && tile.is_visual()) {
            for folder in &tile.folders {
                let newer = self.covers.get(folder).is_none_or(|&have| self.tiles[have].created < tile.created);
                if newer {
                    self.covers.insert(folder.clone(), at);
                }
            }
        }
        self.reconcile_selection();
        self.revision += 1;
    }

    pub(super) fn tile(&self, id: &str) -> Option<&Tile> {
        self.index.get(id).map(|&at| &self.tiles[at])
    }

    pub(super) fn folder(&self, id: &str) -> Option<&Folder> {
        self.tree.find(id).map(|at| &self.folders[at])
    }

    pub(super) fn place(&self, id: &str) -> Option<usize> {
        self.places.get(id).copied()
    }

    pub(super) fn shown_tile(&self, place: usize) -> &Tile {
        &self.tiles[self.shown[place]]
    }

    fn sidebar_width(&self) -> f32 {
        if self.sidebar_hidden { INSET } else { SIDEBAR }
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_hidden = !self.sidebar_hidden;
        cx.notify();
    }

    fn has_details(&self) -> bool {
        // Keep the board viewport steady while a marquee changes or clears the selection.
        self.board_open()
            || !self.selection.is_empty()
            || matches!(self.query.view, View::Folder(_))
            || (self.query.view == View::Trash && self.stats.trash > 0)
    }

    fn inspector_open(&self) -> bool {
        self.has_details() && !self.details_hidden
    }

    fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.details_hidden = !self.details_hidden;
        cx.notify();
    }

    /// The grid and docked board share the same viewport and pointer coordinates, even with either pane hidden.
    fn stage_bounds(&self, window: &Window) -> gpui::Bounds<Pixels> {
        let viewport = window.viewport_size();
        let left = self.sidebar_width();
        let right = INSET + if self.inspector_open() { INSPECTOR } else { 0. };
        gpui::Bounds::new(
            gpui::point(px(left), px(INSET + TOOLBAR)),
            gpui::size(
                (viewport.width - px(left + right)).max(px(1.)),
                (viewport.height - px(TOOLBAR + STATUS + 2. * INSET)).max(px(1.)),
            ),
        )
    }

    pub(super) fn board_open(&self) -> bool {
        self.board.is_some()
    }

    fn report<T>(&mut self, result: anyhow::Result<T>, done: impl Into<SharedString>) -> Option<T> {
        match result {
            Ok(value) => {
                self.status = done.into();
                Some(value)
            }
            Err(err) => {
                self.status = format!("{err:#}").into();
                None
            }
        }
    }

    /// Clears a status message a while after it appears, unless another replaced it meanwhile.
    fn expire_status(&mut self, cx: &mut Context<Self>) {
        if self.status == self.status_seen {
            return;
        }
        self.status_seen = self.status.clone();
        let message = self.status.clone();
        self.status_timer = (!message.is_empty()).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
                let _ = this.update(cx, |this, cx| {
                    if this.status == message {
                        this.status = SharedString::default();
                        cx.notify();
                    }
                });
            })
        });
    }

    fn save_prefs(&mut self) {
        self.zoom_save = None;
        if let Err(err) = self.prefs.save() {
            self.status = format!("{err:#}").into();
        }
    }

    // Views and queries.

    /// Stays where it is when the board on screen can't be saved.
    pub(super) fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if !self.release_board(cx) {
            return;
        }
        if let View::Folder(id) = &view
            && let Some(at) = self.tree.find(id)
        {
            let ancestors: Vec<String> =
                self.tree.ancestors(at).into_iter().map(|at| self.folders[at].id.clone()).collect();
            if ancestors.iter().any(|id| !self.prefs.expanded.contains(id)) {
                self.prefs.expanded.extend(ancestors);
                self.save_prefs();
            }
        }
        self.query.view = view;
        self.selection.clear();
        self.anchor = None;
        self.refresh();
        cx.emit(GalleryEvent::ViewChanged);
        cx.notify();
    }

    pub(super) fn set_query(&mut self, change: impl FnOnce(&mut Query), cx: &mut Context<Self>) {
        change(&mut self.query);
        self.refresh();
        if (self.prefs.sort, self.prefs.descending) != (self.query.sort, self.query.descending) {
            self.prefs.sort = self.query.sort;
            self.prefs.descending = self.query.descending;
            self.save_prefs();
        }
        cx.emit(GalleryEvent::ViewChanged);
        cx.notify();
    }

    fn clear_filters(&mut self, clear_search: bool, cx: &mut Context<Self>) {
        self.color_code.update(cx, |input, cx| input.set_text("", cx));
        self.set_query(
            |query| {
                query.kinds.clear();
                query.min_rating = 0;
                query.color = None;
                if clear_search {
                    query.text.clear();
                    query.regex = false;
                }
            },
            cx,
        );
    }

    fn search_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        if !self.release_board(cx) {
            return;
        }
        self.close_viewer(cx);
        self.color_code.update(cx, |input, cx| input.set_text("", cx));
        self.set_query(
            |q| {
                *q = Query {
                    text: query::tag_search(tag),
                    sort: q.sort,
                    descending: q.descending,
                    seed: q.seed,
                    ..Query::default()
                };
            },
            cx,
        );
    }

    pub(super) fn set_search(&mut self, text: String, cx: &mut Context<Self>) {
        if text != self.query.text {
            self.set_query(|query| query.text = text, cx);
        }
    }

    /// A new sort key starts the way people expect of it: names A to Z, everything else largest first.
    pub(super) fn set_sort(&mut self, key: SortKey, descending: Option<bool>, cx: &mut Context<Self>) {
        let descending =
            descending.unwrap_or(if key == self.query.sort { self.query.descending } else { key != SortKey::Name });
        self.set_query(
            |query| {
                query.sort = key;
                query.descending = descending;
                query.seed = query.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            },
            cx,
        );
    }

    pub(super) fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.prefs.layout = layout;
        self.save_prefs();
        cx.notify();
    }

    pub(super) fn toggle_captions(&mut self, cx: &mut Context<Self>) {
        self.prefs.captions = !self.prefs.captions;
        self.save_prefs();
        cx.notify();
    }

    pub(super) fn resize_tiles(&mut self, steps: f32, cx: &mut Context<Self>) {
        self.set_tile_size(self.prefs.tile * TILE_ZOOM.powf(steps), cx);
    }

    fn reset_tiles(&mut self, cx: &mut Context<Self>) {
        self.set_tile_size(prefs::DEFAULT_TILE, cx);
    }

    fn set_tile_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let size = size.clamp(MIN_TILE, MAX_TILE);
        if self.prefs.tile == size {
            return;
        }
        self.prefs.tile = size;
        // A pinch can produce dozens of updates per second. Save once the gesture settles.
        self.zoom_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            let _ = this.update(cx, |gallery, _| gallery.save_prefs());
        }));
        cx.notify();
    }

    pub(super) fn toggle_expanded(&mut self, folder: &str, cx: &mut Context<Self>) {
        if !self.prefs.expanded.remove(folder) {
            self.prefs.expanded.insert(folder.to_string());
        }
        self.save_prefs();
        cx.notify();
    }

    pub(super) fn toggle_tags(&mut self, cx: &mut Context<Self>) {
        self.prefs.tags_open = !self.prefs.tags_open;
        self.save_prefs();
        cx.notify();
    }

    // Edits. Each change is written first and kept only once it is written.

    fn can_edit_items(&mut self) -> bool {
        if self.session.saving_items {
            self.status = "Still saving changes. Try again when the save finishes.".into();
            return false;
        }
        true
    }

    fn edit(
        &mut self,
        ids: &[String],
        field: Field,
        done: impl Into<SharedString>,
        change: impl Fn(&mut Tile) + Sync,
    ) -> bool {
        if !self.can_edit_items() {
            return false;
        }
        let tiles: Vec<_> = ids.iter().filter_map(|id| self.tile(id)).collect();
        let result = self.store.save_edit(&tiles, field, change);
        self.apply_edit(result, done, self.board_id())
    }

    fn apply_edit(
        &mut self,
        result: anyhow::Result<store::SavedItems>,
        done: impl Into<SharedString>,
        board: Option<gpui::EntityId>,
    ) -> bool {
        let Some(saved) = self.report(result, done) else {
            self.rescan(false);
            return false;
        };
        self.remember_items(saved.undo, board);
        self.replace_items(saved.tiles);
        true
    }

    pub(super) fn rate(&mut self, rating: u8, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        let rating = match self.single() {
            Some(tile) if tile.rating == rating => 0,
            _ => rating.min(5),
        };
        let done = if rating == 0 { "Rating cleared" } else { "Rating saved" };
        if ids.len() < history::BACKGROUND_BATCH {
            self.edit(&ids, Field::Rating, done, |tile| tile.rating = rating);
        } else if self.can_edit_items() {
            // Each record needs a durable write. Keep browsing responsive but serialize edits until the batch lands.
            let tiles: Vec<_> = ids.iter().filter_map(|id| self.tile(id).cloned()).collect();
            let root = self.library_path();
            let board = self.board_id();
            self.session.saving_items = true;
            self.status = format!("Saving ratings for {}…", plural(tiles.len())).into();
            let save = cx.background_spawn(async move {
                let targets: Vec<_> = tiles.iter().collect();
                Store::open(&root).save_edit(&targets, Field::Rating, |tile| tile.rating = rating)
            });
            cx.spawn(async move |this, cx| {
                let result = save.await;
                let _ = this.update(cx, |gallery, cx| {
                    gallery.session.saving_items = false;
                    gallery.apply_edit(result, done, board);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Saves a name typed over `base`; a blank one leaves it as it was. False when the draft must be kept to try again.
    pub(super) fn set_name(&mut self, id: &str, base: &str, name: &str, cx: &mut Context<Self>) -> bool {
        // Cleaning a name nobody changed would rename the item.
        if name.trim().is_empty() || name == base {
            return true;
        }
        self.save_text(id, Field::Name, base, store::clean_name(name, 120), "Name saved", cx)
    }

    /// Saves notes typed over `base`. False when the draft must be kept to try again.
    pub(super) fn set_notes(&mut self, id: &str, base: &str, notes: &str, cx: &mut Context<Self>) -> bool {
        if notes == base {
            return true;
        }
        self.save_text(id, Field::Notes, base, notes.trim().to_string(), "Notes saved", cx)
    }

    pub(super) fn add_tag(&mut self, ids: Vec<String>, label: &str, cx: &mut Context<Self>) {
        if label.is_empty() || ids.is_empty() {
            return;
        }
        let done = format!("Tagged {} with #{label}", plural(ids.len()));
        self.edit(&ids, Field::Tags, done, |tile| {
            if !tile.tags.iter().any(|have| query::same_tag(have, label)) {
                tile.tags.push(label.to_owned());
            }
        });
        cx.notify();
    }

    pub(super) fn remove_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        self.edit(&ids, Field::Tags, format!("Removed #{tag}"), |tile| {
            tile.tags.retain(|have| !query::same_tag(have, tag))
        });
        cx.notify();
    }

    /// For one item, toggles the folder. For many, adds them all unless all are in it already.
    pub(super) fn toggle_folder(&mut self, folder: &str, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        let all_in =
            ids.iter().filter_map(|id| self.tile(id)).all(|tile| tile.folders.iter().any(|have| have == folder));
        let done = if all_in { "Removed from the folder" } else { "Added to the folder" };
        self.edit(&ids, Field::Folders, done, |tile| {
            tile.folders.retain(|have| have != folder);
            if !all_in {
                tile.folders.push(folder.to_string());
            }
        });
        cx.notify();
    }

    pub(super) fn add_to_folder(&mut self, ids: Vec<String>, folder: &str, cx: &mut Context<Self>) {
        let name = self.folder(folder).map(|have| have.name.clone()).unwrap_or_default();
        self.edit(&ids, Field::Folders, format!("Added {} to {name}", plural(ids.len())), |tile| {
            if !tile.folders.iter().any(|have| have == folder) {
                tile.folders.push(folder.to_string());
            }
        });
        cx.notify();
    }

    /// Outside a folder, moving replaces all existing folder memberships.
    pub(super) fn move_to_folder(&mut self, ids: Vec<String>, folder: &str, cx: &mut Context<Self>) {
        let from = self.open_folder();
        let name = self.folder(folder).map(|have| have.name.clone()).unwrap_or_default();
        self.edit(&ids, Field::Folders, format!("Moved {} to {name}", plural(ids.len())), |tile| {
            match &from {
                Some(from) => tile.folders.retain(|have| have != from),
                None => tile.folders.clear(),
            }
            if !tile.folders.iter().any(|have| have == folder) {
                tile.folders.push(folder.to_string());
            }
        });
        cx.notify();
    }

    pub(super) fn remove_from_folder(&mut self, ids: Vec<String>, folder: &str, cx: &mut Context<Self>) {
        self.edit(&ids, Field::Folders, format!("Removed {} from the folder", plural(ids.len())), |tile| {
            tile.folders.retain(|have| have != folder)
        });
        cx.notify();
    }

    /// Keep the first selected slot in grid order, not the underlying library index. A board has no grid order.
    fn deletion_place(&self, ids: &[String]) -> Option<usize> {
        if self.board.is_some() {
            return None;
        }
        ids.iter().filter(|id| self.selection.contains(*id)).filter_map(|id| self.place(id)).min()
    }

    fn after_deletion(&mut self, ids: &[String], place: Option<usize>, cx: &mut Context<Self>) {
        self.close_viewer(cx);
        for id in ids {
            self.selection.remove(id);
        }
        if self.anchor.as_ref().is_some_and(|id| ids.contains(id)) {
            self.anchor = None;
        }
        if let (Some(place), Some(last)) = (place, self.shown.len().checked_sub(1)) {
            self.select_place(place.min(last), cx);
        }
    }

    pub(super) fn trash(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.trash_from(ids, self.board_id(), cx);
    }

    fn trash_from(&mut self, ids: Vec<String>, board: Option<gpui::EntityId>, cx: &mut Context<Self>) {
        if self.session.opening || !self.can_edit_items() {
            cx.notify();
            return;
        }
        let ids: Vec<String> =
            ids.into_iter().filter(|id| self.tile(id).is_some_and(|tile| tile.trashed.is_none())).collect();
        if ids.is_empty() {
            return;
        }
        let stamp = second_media_brain_core::Millis::now().0;
        let place = self.deletion_place(&ids);
        let tiles: Vec<_> = ids.iter().filter_map(|id| self.tile(id)).collect();
        let result = self.store.save_edit(&tiles, Field::Trashed, |tile| tile.trashed = Some(stamp));
        if self.apply_edit(result, format!("Moved {} to the trash", plural(ids.len())), board) {
            if board == self.board_id() {
                self.after_deletion(&ids, place, cx);
            } else {
                self.reconcile_trash(cx);
            }
        }
        cx.notify();
    }

    /// In the trash, deleting is for good, so it asks first.
    pub(super) fn trash_selection(&mut self, cx: &mut Context<Self>) {
        if self.board.is_some() && self.viewer.is_none() {
            self.board_action(board::Action::Trash, cx);
            return;
        }
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        if self.query.view == View::Trash {
            self.ask(Confirm::DeleteForever(ids), cx);
        } else {
            self.trash(ids, cx);
        }
    }

    pub(super) fn restore_selection(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        self.edit(&ids, Field::Trashed, format!("Restored {}", plural(ids.len())), |tile| tile.trashed = None);
        cx.notify();
    }

    fn ask(&mut self, confirm: Confirm, cx: &mut Context<Self>) {
        self.menu = None;
        if !self.session.opening {
            self.confirm = Some(PendingConfirmation { generation: self.session.generation, action: confirm });
        }
        cx.notify();
    }

    fn ask_empty_trash(&mut self, cx: &mut Context<Self>) {
        let ids = self.tiles.iter().filter(|tile| tile.trashed.is_some()).map(|tile| tile.id.clone()).collect();
        self.ask(Confirm::EmptyTrash(ids), cx);
    }

    fn confirmation(&self) -> Option<&Confirm> {
        self.confirm.as_ref().map(|pending| &pending.action)
    }

    fn run_confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.take() else { return };
        if self.session.opening || confirm.generation != self.session.generation {
            cx.notify();
            return;
        }
        match confirm.action {
            Confirm::Export(selection) => self.choose_export_folder(selection, cx),
            Confirm::DeleteForever(ids) | Confirm::EmptyTrash(ids) => self.delete_forever(ids, cx),
            Confirm::DeleteFolder(id) => {
                let ids: Vec<String> = match self.tree.find(&id) {
                    Some(at) => self.tree.subtree(at).into_iter().map(|at| self.folders[at].id.clone()).collect(),
                    None => vec![id],
                };
                let affected: Vec<_> = self
                    .tiles
                    .iter()
                    .filter(|tile| tile.folders.iter().any(|id| ids.contains(id)))
                    .map(|tile| tile.id.clone())
                    .collect();
                if self.edit(&affected, Field::Folders, "Removed folder assignments", |tile| {
                    tile.folders.retain(|id| !ids.contains(id));
                }) && self.report(self.store.delete_folders(&ids), "Folder deleted").is_some()
                {
                    self.history = history::History::default();
                    self.folders.retain(|folder| !ids.contains(&folder.id));
                }
                self.refresh();
                self.close_deleted_boards(cx);
            }
            Confirm::DiscardBoards(boards) => self.discard_boards(boards, cx),
        }
        cx.notify();
    }

    fn delete_forever(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if !self.can_edit_items() {
            return;
        }
        let doomed: Vec<&Tile> =
            ids.iter().filter_map(|id| self.tile(id)).filter(|tile| tile.trashed.is_some()).collect();
        if doomed.len() != ids.len() {
            self.status = "The trash changed; select the items again".into();
            return;
        }
        let count = doomed.len();
        let result = self.store.delete_forever(&doomed, self.thumbs.read(cx).cache());
        if self.report(result, format!("Deleted {} for good", plural(count))).is_some() {
            let place = self.deletion_place(&ids);
            self.history = history::History::default();
            let gone: HashSet<&String> = ids.iter().collect();
            self.tiles.retain(|tile| !gone.contains(&tile.id));
            self.thumbs.update(cx, |thumbs, _| thumbs.forget(&ids));
            self.refresh();
            self.after_deletion(&ids, place, cx);
        }
    }

    // Folders.

    pub(super) fn new_folder(&mut self, parent: Option<String>, cx: &mut Context<Self>) {
        let created = self.store.create_folder("New folder", parent.as_deref());
        let Some(folder) = self.report(created, "Folder created") else {
            cx.notify();
            return;
        };
        if let Some(parent) = parent {
            self.prefs.expanded.insert(parent);
            self.save_prefs();
        }
        let id = folder.id.clone();
        self.folders.push(folder);
        self.refresh();
        self.sidebar_hidden = false;
        self.renaming = Some(id);
        cx.notify();
    }

    pub(super) fn start_rename(&mut self, folder: &str, cx: &mut Context<Self>) {
        self.reveal_folder(folder, cx);
        self.renaming = Some(folder.to_string());
        cx.notify();
    }

    /// Saves a folder name typed over `base`; a blank one leaves it as it was. False when the draft must be kept to
    /// try again, which leaves the folder's row open.
    pub(super) fn rename_folder(&mut self, id: &str, base: &str, name: &str, cx: &mut Context<Self>) -> bool {
        let name = name.trim();
        let saved = name.is_empty() || self.save_folder_name(id, base, name);
        if saved && self.renaming.as_deref() == Some(id) {
            self.renaming = None;
        }
        cx.notify();
        saved
    }

    /// Nests the folder in `parent`, or brings it to the top level.
    pub(super) fn move_folder(&mut self, id: &str, parent: Option<String>, cx: &mut Context<Self>) {
        let Some(before) = self.folder(id) else { return };
        if before.parent == parent || parent.as_deref() == Some(id) {
            return;
        }
        let before = before.clone();
        if self.report(self.store.set_folder_parent(&before, parent.as_deref()), "Folder moved").is_some() {
            if let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id) {
                folder.parent = parent.clone();
            }
            self.remember_folder(before);
            if let Some(parent) = parent {
                self.prefs.expanded.insert(parent);
                self.save_prefs();
            }
        }
        self.refresh();
        cx.notify();
    }

    pub(super) fn set_folder_color(&mut self, id: &str, color: Option<&str>, cx: &mut Context<Self>) {
        let Some(before) = self.folder(id) else { return };
        let before = before.clone();
        if self.report(self.store.set_folder_color(&before, color), "Colour saved").is_some()
            && let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id)
        {
            folder.color = color.map(str::to_string);
            self.remember_folder(before);
        }
        cx.notify();
    }

    // The viewer and the board.

    pub(super) fn open_viewer(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.tile(id).is_none() {
            return;
        }
        self.select_only(id, cx);
        let id = id.to_string();
        match &self.viewer {
            Some(viewer) => viewer.update(cx, |viewer, cx| viewer.show(id, window, cx)),
            None => {
                let (gallery, thumbs) = (cx.entity().downgrade(), self.thumbs.clone());
                self.viewer = Some(cx.new(|cx| Viewer::new(gallery, thumbs, id, window, cx)));
            }
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn with_viewer(&mut self, cx: &mut Context<Self>, run: fn(&mut Viewer, &mut Context<Viewer>)) {
        if let Some(viewer) = &self.viewer {
            viewer.update(cx, run);
        }
    }

    pub(super) fn close_viewer(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = self.viewer.take() {
            viewer.update(cx, |viewer, cx| viewer.release(cx));
            self.reconcile_selection();
            cx.notify();
        }
    }

    pub(super) fn step_viewer(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.viewer else { return };
        let current = viewer.read(cx).id();
        let id = if let Some(board) = &self.board {
            let ids = board.read(cx).ids();
            let Some(place) = ids.iter().position(|id| id == current) else { return };
            let Some(next) = place.checked_add_signed(delta).and_then(|next| ids.get(next)) else { return };
            next.clone()
        } else {
            let Some(place) = self.place(current) else { return };
            let Some(next) = place.checked_add_signed(delta).filter(|&next| next < self.shown.len()) else { return };
            self.shown_tile(next).id.clone()
        };
        self.open_viewer(&id, window, cx);
        cx.emit(GalleryEvent::Reveal(id));
    }

    pub(super) fn toggle_board(&mut self, cx: &mut Context<Self>) {
        if self.board.is_some() {
            self.close_board(cx);
            return;
        }
        // A folder has one live board: two would save over each other. The one floating comes back instead.
        if let Some((window, overlay)) = self.floating_for_view(cx) {
            let board = overlay.read(cx).board.clone();
            self.close_floating(window, &overlay, cx);
            board.update(cx, |board, _| board.move_to(Place::Gallery));
            self.attach_board(board, cx);
        } else if let Some(board) = self.board_for_view(Place::Gallery, cx) {
            self.attach_board(board, cx);
        }
    }

    /// The floating boards whose windows are still open. One whose window is being updated can't be reached.
    fn floating_boards(&self, cx: &mut Context<Self>) -> Vec<(AnyWindowHandle, Entity<overlay::Overlay>)> {
        let overlay = |window: &AnyWindowHandle| {
            let view = window.update(cx, |view, _, _| view.downcast::<overlay::Overlay>());
            Some((*window, view.ok()?.ok()?))
        };
        self.floating.iter().filter_map(overlay).collect()
    }

    /// Every open board, docked or floating.
    fn live_boards(&self, cx: &mut Context<Self>) -> Vec<Entity<Board>> {
        let floating = self.floating_boards(cx);
        self.board.iter().cloned().chain(floating.iter().map(|(_, overlay)| overlay.read(cx).board.clone())).collect()
    }

    /// The floating board of the folder on screen, unless several selected items would make a board of their own.
    fn floating_for_view(&self, cx: &mut Context<Self>) -> Option<(AnyWindowHandle, Entity<overlay::Overlay>)> {
        let folder = self.open_folder().filter(|_| self.selection.len() < 2)?;
        self.floating_boards(cx)
            .into_iter()
            .find(|(_, overlay)| overlay.read(cx).board.read(cx).folder() == Some(folder.as_str()))
    }

    /// Closes a floating board's window without saving the board.
    fn close_floating(&mut self, window: AnyWindowHandle, overlay: &Entity<overlay::Overlay>, cx: &mut Context<Self>) {
        let look = overlay.read(cx).look().clone();
        self.remember_float(look, cx);
        self.floating.retain(|have| *have != window);
        // It was open a moment ago: closing it can only find it closed.
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }

    /// Closes the boards of folders that are gone. Their layouts went with the folders, so nothing is saved.
    fn close_deleted_boards(&mut self, cx: &mut Context<Self>) {
        let mut gone = self.live_boards(cx);
        gone.retain(|board| board.read(cx).folder().is_some_and(|id| !self.folder_ids.contains(id)));
        self.drop_boards(&gone, cx);
    }

    /// Closes these boards, docked or floating, without saving them.
    fn drop_boards(&mut self, boards: &[Entity<Board>], cx: &mut Context<Self>) {
        if self.board.as_ref().is_some_and(|board| boards.contains(board)) {
            self.board = None;
            self.board_events = None;
            self.reconcile_selection();
            cx.notify();
        }
        for (window, overlay) in self.floating_boards(cx) {
            if boards.contains(&overlay.read(cx).board) {
                self.close_floating(window, &overlay, cx);
            }
        }
    }

    /// Closes the boards that still can't be saved. One that can be by now is saved and stays open.
    fn discard_boards(&mut self, mut boards: Vec<Entity<Board>>, cx: &mut Context<Self>) {
        boards.retain(|board| !self.save_board(board, cx));
        if !boards.is_empty() {
            self.drop_boards(&boards, cx);
            self.status = "Unsaved board changes discarded".into();
        }
    }

    /// Saves and closes every board, docked and floating, while the store is still the one they came from. When one
    /// can't be saved they all stay open and this is false: leaving the library would lose its changes. The user is
    /// asked whether to discard them, and can then leave again.
    pub(super) fn finish_boards(&mut self, cx: &mut Context<Self>) -> bool {
        let (floating, open) = (self.floating_boards(cx), cx.windows());
        if self.floating.iter().any(|window| open.contains(window) && !floating.iter().any(|(have, _)| have == window))
        {
            self.status = "A floating board is busy; try again".into();
            cx.notify();
            return false;
        }
        let mut unsaved = self.live_boards(cx);
        unsaved.retain(|board| !self.save_board(board, cx));
        if !unsaved.is_empty() {
            self.ask(Confirm::DiscardBoards(unsaved), cx);
            return false;
        }
        self.close_board(cx);
        for (window, overlay) in floating {
            self.close_floating(window, &overlay, cx);
        }
        true
    }

    /// Start with the selection when several items are selected, otherwise the folder on screen.
    fn board_for_view(&mut self, place: Place, cx: &mut Context<Self>) -> Option<Entity<Board>> {
        if self.selection.len() > 1 {
            let members = self.visual_tiles(&self.selected_ids());
            return Some(self.make_board(place, None, members, None, cx));
        }
        let View::Folder(folder) = self.query.view.clone() else {
            self.status = "Select several items, or open a folder, to see them on a board".into();
            cx.notify();
            return None;
        };
        let saved = match self.store.read_board(&folder) {
            Ok(saved) => saved,
            Err(err) => {
                self.status = format!("Couldn't read the board: {err:#}").into();
                cx.notify();
                return None;
            }
        };
        let members = self.folder_members(&folder);
        Some(self.make_board(place, Some(folder), members, saved, cx))
    }

    fn folder_members(&self, folder: &str) -> Vec<&Tile> {
        let mut members: Vec<_> = self
            .tiles
            .iter()
            .filter(|tile| tile.trashed.is_none() && tile.is_visual() && tile.folders.iter().any(|id| id == folder))
            .collect();
        members.sort_by_key(|tile| (tile.created, &tile.id));
        members
    }

    /// The items a board can show, in the order given.
    fn visual_tiles(&self, ids: &[String]) -> Vec<&Tile> {
        ids.iter().filter_map(|id| self.tile(id)).filter(|tile| tile.is_visual()).collect()
    }

    fn make_board(
        &self,
        place: Place,
        folder: Option<String>,
        members: Vec<&Tile>,
        saved: Option<second_media_brain_core::Board>,
        cx: &mut Context<Self>,
    ) -> Entity<Board> {
        let gallery = cx.entity().downgrade();
        cx.new(|cx| Board::new(gallery, self.thumbs.clone(), folder, members, saved, place, cx))
    }

    fn attach_board(&mut self, board: Entity<Board>, cx: &mut Context<Self>) {
        self.board_events = Some(cx.subscribe(&board, |_, _, event: &BoardEvent, cx| {
            if let BoardEvent::Layout = event {
                cx.notify();
            } else if let BoardEvent::Float = event {
                // Floating closes this board, whose event is still being delivered: after it, then.
                let gallery = cx.entity().downgrade();
                cx.defer(move |cx| {
                    let _ = gallery.update(cx, |gallery, cx| gallery.float_board(cx));
                });
            }
        }));
        self.restrict_to_board(board.read(cx).ids());
        self.board = Some(board);
        cx.notify();
    }

    /// Moves the board on screen, or a new one, into a window of its own that floats over other programs.
    pub(super) fn float_board(&mut self, cx: &mut Context<Self>) {
        if self.session.floating {
            return;
        }
        self.status = SharedString::default();
        let docked = self.board.take();
        let was_docked = docked.is_some();
        let board = match docked {
            Some(board) => {
                self.board_events = None;
                self.reconcile_selection();
                // Changes that can't be saved now go along with the board.
                self.save_board(&board, cx);
                board.update(cx, |board, _| board.move_to(Place::Window));
                board
            }
            None => {
                if let Some((window, _)) = self.floating_for_view(cx) {
                    let _ = window.update(cx, |_, window, _| window.activate_window());
                    cx.notify();
                    return;
                }
                let Some(board) = self.board_for_view(Place::Window, cx) else { return };
                board
            }
        };
        let view = board.read(cx);
        let title: SharedString = match view.folder().and_then(|id| self.folder(id)) {
            Some(folder) => folder.name.clone().into(),
            None => format!("{} picked", plural(view.ids().len())).into(),
        };
        let look = self.prefs.float.clone();
        let gallery = cx.entity().downgrade();
        self.session.floating = true;
        // A new window draws at once, and its board reads the gallery: open it once this update is over.
        cx.defer(move |cx| {
            let opened = overlay::show(&gallery, &board, &title, &look, false, cx);
            let _ = gallery.update(cx, |this, cx| {
                this.session.floating = false;
                match opened {
                    Ok(window) => {
                        this.floating.retain(|have| have.update(cx, |_, _, _| ()).is_ok());
                        this.floating.push(window);
                    }
                    Err(err) => {
                        this.status = format!("Couldn't open a floating board: {err:#}").into();
                        if was_docked {
                            board.update(cx, |board, _| board.move_to(Place::Gallery));
                            this.attach_board(board, cx);
                        }
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Takes a floating board back into this window, as it was left. False when the board already here can't be saved
    /// and has to stay.
    pub(super) fn dock_board(&mut self, board: Entity<Board>, cx: &mut Context<Self>) -> bool {
        if !self.release_board(cx) {
            return false;
        }
        if let Some(folder) = board.read(cx).folder().map(str::to_owned)
            && self.query.view != View::Folder(folder.clone())
        {
            self.set_view(View::Folder(folder), cx);
        }
        board.update(cx, |board, _| board.move_to(Place::Gallery));
        self.attach_board(board, cx);
        true
    }

    /// Says how to get clicks back from a floating board that lets them through, since it can't be clicked.
    pub(super) fn say_through(&mut self, through: bool, cx: &mut Context<Self>) {
        self.status = if through {
            "Clicks pass through the board. Press Ctrl+Shift+T here or use the Second Media Brain menu to take them back"
                .into()
        } else {
            "The floating board takes clicks again".into()
        };
        cx.notify();
    }

    /// Makes every floating board take clicks again.
    pub(super) fn take_clicks_back(&mut self, cx: &mut Context<Self>) {
        let mut problem = None;
        self.floating.retain(|window| {
            window
                .update(cx, |view, window, cx| {
                    if let Ok(overlay) = view.downcast::<overlay::Overlay>()
                        && let Err(err) = overlay.update(cx, |overlay, cx| overlay.set_through(false, window, cx))
                    {
                        problem = Some(err);
                    }
                })
                .is_ok()
        });
        if let Some(err) = problem {
            self.status = format!("Couldn't take clicks back: {err:#}").into();
            cx.notify();
        } else {
            self.say_through(false, cx);
        }
    }

    pub(super) fn floating_count(&self) -> usize {
        self.floating.len()
    }

    pub(super) fn remember_float(&mut self, look: Float, cx: &mut Context<Self>) {
        if self.prefs.float != look {
            self.prefs.float = look;
            self.save_prefs();
            cx.notify();
        }
    }

    fn close_board(&mut self, cx: &mut Context<Self>) {
        self.release_board(cx);
    }

    /// Saves and closes the docked board. When it can't be saved it stays open, this is false, and the user is asked
    /// whether to discard the changes.
    fn release_board(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(board) = self.board.clone() else { return true };
        let saved = self.save_board(&board, cx);
        if saved {
            self.board = None;
            self.board_events = None;
            self.reconcile_selection();
        } else {
            self.ask(Confirm::DiscardBoards(vec![board]), cx);
        }
        saved
    }

    /// False when the board's changes couldn't be saved and are only on the board.
    pub(super) fn save_board(&mut self, board: &Entity<Board>, cx: &mut Context<Self>) -> bool {
        let saved = board.update(cx, |board, cx| {
            cx.notify();
            board.flush(self)
        });
        if saved && matches!(self.confirmation(), Some(Confirm::DiscardBoards(boards)) if boards.contains(board)) {
            self.confirm = None;
        }
        cx.notify();
        saved
    }

    // Files.

    fn current(&self, cx: &App) -> Vec<String> {
        match &self.viewer {
            Some(viewer) => vec![viewer.read(cx).id().to_string()],
            None => self.selected_ids(),
        }
    }

    pub(super) fn open_current(&mut self, cx: &mut Context<Self>) {
        let ids = self.current(cx);
        let Some(file) = ids.first().and_then(|id| self.tile(id)?.file.clone()) else { return };
        if let Err(err) = system::open(&file) {
            self.status = format!("Couldn't open {}: {err}", file.display()).into();
            cx.notify();
        }
    }

    pub(super) fn reveal_current(&mut self, cx: &mut Context<Self>) {
        let ids = self.current(cx);
        let Some(file) = ids.first().and_then(|id| self.tile(id)?.file.clone()) else { return };
        if let Err(err) = system::reveal(&file) {
            self.status = format!("Couldn't show {}: {err}", file.display()).into();
            cx.notify();
        }
    }

    pub(super) fn copy_paths(&mut self, cx: &mut Context<Self>) {
        let ids = self.current(cx);
        let paths: Vec<String> =
            self.files_of(&ids).iter().map(|path| system::native(path).display().to_string()).collect();
        if paths.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
        self.status =
            if paths.len() == 1 { "Path copied".into() } else { format!("{} paths copied", paths.len()).into() };
        cx.notify();
    }

    pub(super) fn open_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Err(err) = system::open_url(url) {
            self.status = format!("Couldn't open {url}: {err}").into();
            cx.notify();
        }
    }

    // Menus and overlays.

    pub(super) fn open_menu(&mut self, kind: MenuKind, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(Menu::new(kind, position));
        cx.notify();
    }

    pub(super) fn open_picker(&mut self, moving: bool, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        self.menu = None;
        if !ids.is_empty() {
            self.picker = Some(Picker { ids, moving });
        }
        cx.notify();
    }

    fn pick_folder(&mut self, folder: &str, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else { return };
        if !self.folder_ids.contains(folder) || picker.ids != self.selected_ids() {
            self.status = "Selection or folders changed; choose again".into();
            cx.notify();
            return;
        }
        if picker.moving {
            self.move_to_folder(picker.ids, folder, cx);
        } else {
            self.add_to_folder(picker.ids, folder, cx);
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.menu.is_some() || self.picker.is_some() || self.confirm.is_some() || self.dialog.is_some();
        self.menu = None;
        self.dialog = None;
        self.picker = None;
        self.confirm = None;
        if open {
            cx.notify();
        }
        open
    }

    // Board actions can read and change the gallery's selection. Run them after this gallery update.
    fn board_action(&self, action: board::Action, cx: &mut Context<Self>) {
        if let Some(board) = &self.board {
            let board = board.downgrade();
            cx.defer(move |cx| {
                let _ = board.update(cx, |board, cx| board.act(action, cx));
            });
        }
    }

    // Keys. Shortcuts only act while no text field has the keyboard.

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        self.last_tile_click = None;
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        let command = command(&keystroke.modifiers);
        if self.confirm.is_some() {
            match key {
                "enter" if !matches!(self.confirmation(), Some(Confirm::DiscardBoards(_))) => self.run_confirmed(cx),
                "enter" | "escape" => {
                    self.dismiss(cx);
                }
                _ => {}
            }
            return;
        }
        let help = key == "?" || (key == "/" && keystroke.modifiers.shift);
        if self.menu.is_some() || self.picker.is_some() || self.dialog.is_some() {
            if key == "escape" || help {
                self.dismiss(cx);
            }
            return;
        }
        if help && !event.is_held {
            self.show_help(window, cx);
            return;
        }
        if self.viewer.is_some()
            && self.board.is_some()
            && !command
            && !keystroke.modifiers.alt
            && matches!(key, "delete" | "backspace")
            && !event.is_held
        {
            self.close_viewer(cx);
            self.board_action(if keystroke.modifiers.shift { board::Action::Trash } else { board::Action::Remove }, cx);
            return;
        }
        if self.viewer.is_none()
            && let Some(board) = &self.board
        {
            let board = board.read(cx);
            if let Some(action) = board.shortcut(event) {
                self.board_action(action, cx);
                return;
            }
            if board.is_dragging() {
                return;
            }
        }
        if let Some(viewer) = &self.viewer
            && !keystroke.modifiers.alt
        {
            let zoom = match key {
                "+" | "=" => Some(viewer::Zoom::In),
                "-" => Some(viewer::Zoom::Out),
                "0" if command => Some(viewer::Zoom::Actual),
                "f" | "home" if !command => Some(viewer::Zoom::Fit),
                _ => None,
            };
            if let Some(zoom) = zoom {
                viewer.update(cx, |viewer, cx| viewer.zoom(zoom, None, cx));
                return;
            }
        }
        if self.viewer.is_none() && self.board.is_none() && !keystroke.modifiers.alt {
            match key {
                "+" | "=" => return self.resize_tiles(1., cx),
                "-" => return self.resize_tiles(-1., cx),
                "0" if command => return self.reset_tiles(cx),
                _ => {}
            }
        }
        if command {
            match key {
                "z" | "y" if !keystroke.modifiers.alt && !event.is_held => {
                    self.history_step(key == "y" || keystroke.modifiers.shift, self.board.clone(), cx)
                }
                "f" if self.viewer.is_none() => self.focus_search(window, cx),
                "b" if self.viewer.is_none() && !event.is_held => self.toggle_sidebar(cx),
                "a" if self.viewer.is_none() => self.select_all(cx),
                "c" => self.copy_paths(cx),
                "e" if !event.is_held => self.export_selection(cx),
                "r" if !event.is_held => self.reload_metadata(cx),
                "t" if keystroke.modifiers.shift && !self.floating.is_empty() => self.take_clicks_back(cx),
                "o" => self.import_dialog(cx),
                "v" => self.paste(cx),
                _ => {}
            }
            return;
        }
        if keystroke.modifiers.alt {
            return;
        }
        match key {
            // Key repeat must not trash the newly selected item.
            "delete" if !event.is_held => return self.trash_selection(cx),
            #[cfg(target_os = "macos")]
            "backspace" if !event.is_held => return self.trash_selection(cx),
            "enter" => return self.open_current(cx),
            "0" | "1" | "2" | "3" | "4" | "5" => return self.rate(key.parse().unwrap_or(0), cx),
            _ => {}
        }
        if self.viewer.is_some() {
            match key {
                "escape" | "space" => self.close_viewer(cx),
                "right" | "down" | "pagedown" => self.step_viewer(1, window, cx),
                "left" | "up" | "pageup" => self.step_viewer(-1, window, cx),
                "k" => self.with_viewer(cx, Viewer::toggle_play),
                "m" => self.with_viewer(cx, Viewer::toggle_mute),
                _ => {}
            }
            return;
        }
        match key {
            "escape" if self.board.is_some() => self.close_board(cx),
            "escape" => self.clear_selection(cx),
            "space" => {
                let id = self
                    .anchor
                    .clone()
                    .filter(|id| self.selection.contains(id))
                    .or_else(|| self.shown.first().map(|&at| self.tiles[at].id.clone()));
                if let Some(id) = id {
                    self.open_viewer(&id, window, cx);
                }
            }
            "right" if self.board.is_none() => self.move_selection(Direction::Right, cx),
            "left" if self.board.is_none() => self.move_selection(Direction::Left, cx),
            "down" if self.board.is_none() => self.move_selection(Direction::Down, cx),
            "up" if self.board.is_none() => self.move_selection(Direction::Up, cx),
            "pagedown" | "pageup" | "home" | "end" if self.board.is_none() => {
                self.grid.update(cx, |grid, cx| grid.scroll_by_key(key, cx));
            }
            "/" => self.focus_search(window, cx),
            "i" if self.has_details() && !event.is_held => self.toggle_details(cx),
            "b" if keystroke.modifiers.shift => self.float_board(cx),
            "b" => self.toggle_board(cx),
            "[" if self.board.is_none() => self.resize_tiles(-1., cx),
            "]" if self.board.is_none() => self.resize_tiles(1., cx),
            _ => {}
        }
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.release_board(cx) {
            self.toolbar.update(cx, |toolbar, cx| toolbar.focus_search(window, cx));
        }
    }

    fn status_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let count = if let Some(board) = &self.board {
            let board = board.read(cx);
            let label = if board.folder().is_some() { "Folder board" } else { "Temporary board" };
            format!("{label}  ·  {}", plural(board.ids().len()))
        } else {
            plural(self.shown.len())
        };
        div()
            .h(px(STATUS))
            .px(px(16.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.))
            .text_xs()
            .text_color(paint(DIM))
            .child(div().flex_shrink_0().child(count))
            .when(!self.selection.is_empty(), |bar| {
                bar.child(
                    div()
                        .flex_shrink_0()
                        .text_color(paint(ACCENT_TEXT))
                        .child(format!("{} selected", self.selection.len())),
                )
            })
            .child(div().flex_1().min_w_0().truncate().child(self.status.clone()))
            .when(!self.board_open(), |bar| {
                let step = |id, symbol, help: &'static str, delta| {
                    tool(id, symbol, help, false, cx.listener(move |this, _, _, cx| this.resize_tiles(delta, cx)))
                        .h(px(26.))
                        .min_w(px(26.))
                };
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .child(step("smaller", Icon::Minus, "Zoom out   Ctrl+−", -1.))
                        .child(
                            div()
                                .id("reset-size")
                                .w(px(56.))
                                .h(px(26.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .corner(7.)
                                .hover(|s| s.bg(paint(HOVER)).text_color(paint(TEXT)))
                                .child(format!("{:.0} px", self.prefs.tile))
                                .tooltip(hint("Reset zoom   Ctrl+0"))
                                .on_click(cx.listener(|this, _, _, cx| this.reset_tiles(cx))),
                        )
                        .child(step("bigger", Icon::Plus, "Zoom in   Ctrl++", 1.)),
                )
            })
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.board {
            Some(board) => {
                board.clone().cached(StyleRefinement::default().flex_1().min_w_0().h_full()).into_any_element()
            }
            None => self.grid.clone().cached(StyleRefinement::default().flex_1().min_w_0().h_full()).into_any_element(),
        };
        let inspector = self.inspector_open().then(|| {
            self.inspector.clone().cached(StyleRefinement::default().w(px(INSPECTOR)).h_full().flex_shrink_0())
        });
        let viewer = self
            .viewer
            .clone()
            .map(|viewer| viewer.cached(StyleRefinement::default().absolute().top_0().left_0().size_full()));
        let picker = self.picker_layer(cx);
        let menu = self.menu_layer(window, cx);
        let confirm = self.confirm_layer(cx);
        let dialog = self.dialog.clone().map(|dialog| {
            scrim("dialog-scrim")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dismiss(cx);
                        window.focus(&this.focus, cx);
                    }),
                )
                .child(dialog)
        });

        div()
            .id("gallery")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .capture_any_mouse_down(cx.listener(Self::finish_double_click))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.import(paths.paths().to_vec(), cx)))
            .size_full()
            .relative()
            .flex()
            .flex_row()
            .bg(shell(self.frosted(), self.can_blur))
            .when(cfg!(target_os = "linux"), |root| root.font_family("Noto Sans"))
            .text_color(paint(TEXT))
            .text_sm()
            .when(!self.sidebar_hidden, |root| {
                root.child(
                    self.sidebar.clone().cached(StyleRefinement::default().w(px(SIDEBAR)).h_full().flex_shrink_0()),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .my(px(INSET))
                    .mr(px(INSET))
                    .when(self.sidebar_hidden, |pane| pane.ml(px(INSET)))
                    .corner(14.)
                    .bg(paint(BG))
                    .shadow_sm()
                    .child(
                        self.toolbar.clone().cached(StyleRefinement::default().w_full().h(px(TOOLBAR)).flex_shrink_0()),
                    )
                    .child(div().flex().flex_row().flex_1().min_h_0().child(content).children(inspector))
                    .child(self.status_bar(cx)),
            )
            .children(viewer)
            .children(dialog)
            .children(picker)
            .children(menu)
            .children(confirm)
    }
}

/// The appearance stored in the library, or the default with the reason when it can't be read.
fn stored_appearance(store: &Store) -> (Appearance, Option<String>) {
    match store.read_appearance() {
        Ok(stored) => (Appearance::from_stored(stored.as_ref()), None),
        Err(err) => (Appearance::default(), Some(format!("Couldn't read the library's appearance: {err:#}"))),
    }
}

/// What a tile drag carries: the tile it started on. Where it lands, the gallery turns it into the items it
/// stands for, which may be the whole selection.
#[derive(Clone)]
pub struct DraggedItems {
    pub id: String,
    pub count: usize,
}

/// A folder dragged in the sidebar or the subfolder strip, to nest it in another or bring it to the top level.
#[derive(Clone)]
pub struct DraggedFolder {
    pub id: String,
    pub name: SharedString,
}

/// The chip under the pointer while dragging.
pub struct DragChip(pub SharedString);

impl Render for DragChip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(6.))
            .corner(6.)
            .bg(paint(ACCENT))
            .text_color(paint(INK))
            .text_sm()
            .shadow_lg()
            .child(self.0.clone())
    }
}

/// Reads the gallery a view belongs to; the gallery outlives its views, so this only fails while the window closes.
pub(super) fn read<'a>(gallery: &gpui::WeakEntity<Gallery>, cx: &'a App) -> Option<&'a Gallery> {
    gallery.upgrade().map(|gallery| gallery.read(cx))
}

pub(super) fn files_payload(files: Vec<PathBuf>) -> Option<gpui::ExternalDragPayload> {
    (!files.is_empty()).then(|| {
        gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(files.into_iter().map(|path| (path, false))))
    })
}

// GPUI's on_pinch checks hover, which stays off after a keypress until the mouse moves.
// Hit-test like the scroll wheel instead, including when a dialog covers the stage.
fn pinch_zoom(listener: impl Fn(&gpui::PinchEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &gpui::PinchEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble && event.delta != 0. && hitbox.should_handle_scroll(window) {
                    listener(event, window, cx);
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn zoom_steps(delta: gpui::ScrollDelta) -> f32 {
    match delta {
        gpui::ScrollDelta::Pixels(delta) => (delta.y.as_f32() / 40.).clamp(-8., 8.),
        // Some desktops report three lines per notch.
        gpui::ScrollDelta::Lines(delta) => delta.y.clamp(-1., 1.),
    }
}

/// Control, or Command on a Mac.
pub(super) fn command(modifiers: &Modifiers) -> bool {
    modifiers.control || modifiers.platform
}

#[cfg(test)]
mod tests;
