use std::collections::{HashMap, HashSet};

use crate::catalog::{Folder, Tile};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    All,
    Uncategorized,
    Untagged,
    Trash,
    Folder(String),
    Tag(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SortKey {
    #[serde(rename = "Date added")]
    Created,
    /// When the source published it, for posts; otherwise when it was added, as the web app sorts them.
    #[serde(rename = "Date posted")]
    Posted,
    Name,
    #[serde(rename = "File size")]
    Size,
    Dimensions,
    Rating,
    Random,
}

impl SortKey {
    pub const ALL: [SortKey; 7] = [
        SortKey::Created,
        SortKey::Posted,
        SortKey::Name,
        SortKey::Size,
        SortKey::Dimensions,
        SortKey::Rating,
        SortKey::Random,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Created => "Date added",
            SortKey::Posted => "Date posted",
            SortKey::Name => "Name",
            SortKey::Size => "File size",
            SortKey::Dimensions => "Dimensions",
            SortKey::Rating => "Rating",
            SortKey::Random => "Random",
        }
    }
}

pub const KINDS: [&str; 5] = ["image", "gif", "video", "bookmark", "file"];

/// Where items came from, with the names the web app shows for them.
pub const SOURCES: [(&str, &str); 6] =
    [("x", "X"), ("social", "Social"), ("web", "Web"), ("arena", "Are.na"), ("upload", "Upload"), ("api", "API")];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub view: View,
    pub text: String,
    pub kinds: Vec<String>,
    pub source: Option<String>,
    pub min_rating: u8,
    /// `#rrggbb`: only pictures that really hold the colour. The gallery applies it, from its colour index.
    pub color: Option<String>,
    pub sort: SortKey,
    pub descending: bool,
    pub seed: u64,
}

impl Default for Query {
    fn default() -> Self {
        Query {
            view: View::All,
            text: String::new(),
            kinds: Vec::new(),
            source: None,
            min_rating: 0,
            color: None,
            sort: SortKey::Created,
            descending: true,
            seed: 1,
        }
    }
}

impl Query {
    /// How many filters narrow the view, each type counting as one, as the web app counts them.
    pub fn filters(&self) -> usize {
        self.kinds.len()
            + usize::from(self.source.is_some())
            + usize::from(self.min_rating > 0)
            + usize::from(self.color.is_some())
    }

    /// Whether words or filters hide part of the view, so an empty grid means "no matches", not "nothing here".
    pub fn is_filtered(&self) -> bool {
        !self.text.trim().is_empty() || self.filters() > 0
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub all: usize,
    pub uncategorized: usize,
    pub untagged: usize,
    pub trash: usize,
    pub bytes: u64,
}

/// Indexes into `tiles` of what the query shows, in order. A folder id that isn't in `folders` doesn't count.
pub fn matching(tiles: &[Tile], folders: &HashSet<String>, query: &Query) -> Vec<usize> {
    let words = words(&query.text);
    let mut shown: Vec<usize> = tiles
        .iter()
        .enumerate()
        .filter(|(_, tile)| in_view(tile, folders, &query.view))
        .filter(|(_, tile)| query.kinds.is_empty() || query.kinds.iter().any(|kind| kind == &tile.kind))
        .filter(|(_, tile)| query.source.as_ref().is_none_or(|source| &tile.source == source))
        .filter(|(_, tile)| tile.rating >= query.min_rating)
        .filter(|(_, tile)| words.iter().all(|word| word.matches(tile)))
        .map(|(index, _)| index)
        .collect();
    sort(&mut shown, tiles, query);
    shown
}

pub fn stats(tiles: &[Tile], folders: &HashSet<String>) -> Stats {
    let mut stats = Stats::default();
    for tile in tiles {
        if tile.trashed.is_some() {
            stats.trash += 1;
            continue;
        }
        stats.all += 1;
        stats.bytes += tile.size;
        if !in_some_folder(tile, folders) {
            stats.uncategorized += 1;
        }
        if tile.tags.is_empty() {
            stats.untagged += 1;
        }
    }
    stats
}

/// Tags of items outside the trash, most used first. Tags differing only in case are one tag.
pub fn tag_counts(tiles: &[Tile]) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, (String, usize)> = HashMap::new();
    for tile in tiles.iter().filter(|tile| tile.trashed.is_none()) {
        for tag in &tile.tags {
            counts.entry(tag.to_lowercase()).or_insert_with(|| (tag.clone(), 0)).1 += 1;
        }
    }
    let mut counts: Vec<_> = counts.into_values().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    counts
}

pub fn folder_counts(tiles: &[Tile]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for tile in tiles.iter().filter(|tile| tile.trashed.is_none()) {
        for folder in &tile.folders {
            *counts.entry(folder.clone()).or_insert(0) += 1;
        }
    }
    counts
}

/// The folders as a tree. A folder whose parent is missing, or whose parents loop (two devices can each move a
/// folder into the other before they sync), sits at the top level, as in the web app.
#[derive(Debug, Default)]
pub struct Tree {
    index: HashMap<String, usize>,
    parent: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    roots: Vec<usize>,
}

impl Tree {
    pub fn new(folders: &[Folder]) -> Tree {
        let index: HashMap<String, usize> =
            folders.iter().enumerate().map(|(at, folder)| (folder.id.clone(), at)).collect();
        let named: Vec<Option<usize>> =
            folders.iter().map(|folder| folder.parent.as_ref().and_then(|parent| index.get(parent).copied())).collect();
        let loops = |start: usize| {
            let mut seen = HashSet::from([start]);
            let mut at = named[start];
            while let Some(parent) = at {
                if !seen.insert(parent) {
                    return true;
                }
                at = named[parent];
            }
            false
        };
        let parent: Vec<Option<usize>> =
            (0..folders.len()).map(|at| if loops(at) { None } else { named[at] }).collect();
        let mut children = vec![Vec::new(); folders.len()];
        let mut roots = Vec::new();
        for (at, parent) in parent.iter().enumerate() {
            match parent {
                Some(parent) => children[*parent].push(at),
                None => roots.push(at),
            }
        }
        Tree { index, parent, children, roots }
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }

    pub fn children(&self, folder: usize) -> &[usize] {
        &self.children[folder]
    }

    pub fn parent(&self, folder: usize) -> Option<usize> {
        self.parent[folder]
    }

    /// From the top-level folder down to the folder's parent.
    pub fn ancestors(&self, folder: usize) -> Vec<usize> {
        let mut chain: Vec<usize> = std::iter::successors(self.parent[folder], |&at| self.parent[at]).collect();
        chain.reverse();
        chain
    }

    /// The folder and every folder under it.
    pub fn subtree(&self, folder: usize) -> Vec<usize> {
        let mut out = vec![folder];
        let mut next = 0;
        while next < out.len() {
            out.extend_from_slice(&self.children[out[next]]);
            next += 1;
        }
        out
    }

    /// Folders in display order with their depth, going into a folder only when `open` says so.
    pub fn rows(&self, open: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
        let mut out = Vec::with_capacity(self.parent.len());
        let mut stack: Vec<(usize, usize)> = self.roots.iter().rev().map(|&at| (at, 0)).collect();
        while let Some((at, depth)) = stack.pop() {
            out.push((at, depth));
            if open(at) {
                stack.extend(self.children[at].iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        out
    }
}

fn in_view(tile: &Tile, folders: &HashSet<String>, view: &View) -> bool {
    if matches!(view, View::Trash) {
        return tile.trashed.is_some();
    }
    if tile.trashed.is_some() {
        return false;
    }
    match view {
        View::All | View::Trash => true,
        View::Uncategorized => !in_some_folder(tile, folders),
        View::Untagged => tile.tags.is_empty(),
        View::Folder(id) => tile.folders.iter().any(|folder| folder == id),
        View::Tag(tag) => tile.tags.iter().any(|have| have.eq_ignore_ascii_case(tag)),
    }
}

fn in_some_folder(tile: &Tile, folders: &HashSet<String>) -> bool {
    tile.folders.iter().any(|folder| folders.contains(folder))
}

enum Word {
    TagPrefix(String),
    Text(String),
}

impl Word {
    fn matches(&self, tile: &Tile) -> bool {
        match self {
            Word::TagPrefix(prefix) => tile.tags.iter().any(|tag| tag.to_lowercase().starts_with(prefix)),
            Word::Text(text) => {
                tile.name.to_lowercase().contains(text)
                    || tile.notes.to_lowercase().contains(text)
                    || tile.about.contains(text)
                    || tile.ext == *text
                    || tile.tags.iter().any(|tag| tag.to_lowercase().contains(text))
            }
        }
    }
}

fn words(text: &str) -> Vec<Word> {
    text.split_whitespace()
        .map(str::to_lowercase)
        .map(|word| match word.strip_prefix('#') {
            Some(tag) if !tag.is_empty() => Word::TagPrefix(tag.to_string()),
            _ => Word::Text(word),
        })
        .collect()
}

fn sort(shown: &mut [usize], tiles: &[Tile], query: &Query) {
    if query.view == View::Trash {
        shown.sort_by(|a, b| tiles[*b].trashed.cmp(&tiles[*a].trashed));
        return;
    }
    // Keys that cost something to make are made once per item, not once per comparison: ten thousand items take
    // a hundred thousand comparisons, and search sorts again on every key.
    if query.sort == SortKey::Random {
        shown.sort_by_cached_key(|index| shuffle_key(&tiles[*index].id, query.seed));
        return;
    }
    if query.sort == SortKey::Name {
        let newest = |index: usize| std::cmp::Reverse(tiles[index].created);
        if query.descending {
            shown.sort_by_cached_key(|&index| (std::cmp::Reverse(tiles[index].name.to_lowercase()), newest(index)));
        } else {
            shown.sort_by_cached_key(|&index| (tiles[index].name.to_lowercase(), newest(index)));
        }
        return;
    }
    shown.sort_by(|a, b| {
        let (left, right) = (&tiles[*a], &tiles[*b]);
        let order = match query.sort {
            SortKey::Created | SortKey::Random | SortKey::Name => left.created.cmp(&right.created),
            SortKey::Posted => left.posted.unwrap_or(left.created).cmp(&right.posted.unwrap_or(right.created)),
            SortKey::Size => left.size.cmp(&right.size),
            SortKey::Dimensions => area(left).cmp(&area(right)),
            SortKey::Rating => left.rating.cmp(&right.rating),
        };
        let order = if query.descending { order.reverse() } else { order };
        order.then(right.created.cmp(&left.created))
    });
}

fn area(tile: &Tile) -> u64 {
    tile.width.unwrap_or(0) as u64 * tile.height.unwrap_or(0) as u64
}

fn shuffle_key(id: &str, seed: u64) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64 ^ seed;
    for byte in id.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(id: &str, created: i64) -> Tile {
        let mut item = crate::catalog::tests::item(id, created);
        item.file = Some(format!("{id}.jpg"));
        Tile::from_item(id.into(), item, None, None)
    }

    fn ids(tiles: &[Tile], shown: &[usize]) -> Vec<String> {
        shown.iter().map(|index| tiles[*index].id.clone()).collect()
    }

    fn folder(id: &str, parent: Option<&str>) -> Folder {
        Folder { id: id.into(), name: id.into(), parent: parent.map(Into::into), color: None }
    }

    #[test]
    fn views_split_the_trash_folders_and_tags() {
        let mut tiles = vec![tile("a", 1), tile("b", 2), tile("c", 3), tile("d", 4)];
        tiles[0].folders = vec!["f".into()];
        tiles[1].folders = vec!["gone".into()];
        tiles[1].tags = vec!["Red".into()];
        tiles[3].trashed = Some(9);
        let folders = HashSet::from(["f".to_string()]);
        let run = |view: View| {
            let query = Query { view, ..Query::default() };
            ids(&tiles, &matching(&tiles, &folders, &query))
        };
        assert_eq!(run(View::All), ["c", "b", "a"]);
        assert_eq!(run(View::Trash), ["d"]);
        assert_eq!(run(View::Folder("f".into())), ["a"]);
        assert_eq!(run(View::Uncategorized), ["c", "b"]);
        assert_eq!(run(View::Untagged), ["c", "a"]);
        assert_eq!(run(View::Tag("red".into())), ["b"]);
        assert_eq!(stats(&tiles, &folders), Stats { all: 3, uncategorized: 2, untagged: 2, trash: 1, bytes: 0 });
    }

    #[test]
    fn search_reads_names_notes_text_tags_and_extensions() {
        let mut tiles = vec![tile("Sunset", 1), tile("b", 2), tile("c", 3), tile("d", 4)];
        tiles[1].notes = "a sunny day".into();
        tiles[2].tags = vec!["Sunflowers".into()];
        tiles[3].ext = "png".into();
        let query = |text: &str| {
            let query = Query { text: text.into(), ..Query::default() };
            ids(&tiles, &matching(&tiles, &HashSet::new(), &query))
        };
        assert_eq!(query("SUN"), ["c", "b", "Sunset"]);
        assert_eq!(query("#sunf"), ["c"]);
        assert_eq!(query("png"), ["d"]);
        assert_eq!(query("sun day"), ["b"]);
    }

    #[test]
    fn filters_and_sorts() {
        let mut tiles = vec![tile("b", 1), tile("a", 2), tile("c", 3)];
        tiles[0].rating = 4;
        tiles[1].rating = 2;
        tiles[2].kind = "video".into();
        let run = |query: Query| ids(&tiles, &matching(&tiles, &HashSet::new(), &query));
        assert_eq!(run(Query { min_rating: 2, ..Query::default() }), ["a", "b"]);
        assert_eq!(run(Query { kinds: vec!["video".into()], ..Query::default() }), ["c"]);
        let mut sourced = tiles.clone();
        sourced[1].source = "x".into();
        let query = Query { source: Some("x".into()), min_rating: 1, ..Query::default() };
        assert_eq!(ids(&sourced, &matching(&sourced, &HashSet::new(), &query)), ["a"]);
        assert_eq!(query.filters(), 2);
        assert!(query.is_filtered() && !Query::default().is_filtered());
        assert_eq!(run(Query { sort: SortKey::Name, descending: false, ..Query::default() }), ["a", "b", "c"]);
        assert_eq!(run(Query { sort: SortKey::Name, descending: true, ..Query::default() }), ["c", "b", "a"]);
        let mut twins = vec![tile("x", 1), tile("y", 2)];
        twins[1].name = "X".into();
        let shown =
            matching(&twins, &HashSet::new(), &Query { sort: SortKey::Name, descending: false, ..Query::default() });
        assert_eq!(ids(&twins, &shown), ["y", "x"], "names equal but for case: the newer first");
        assert_eq!(run(Query { sort: SortKey::Rating, ..Query::default() }), ["b", "a", "c"]);
        let mut posts = tiles.clone();
        posts[2].posted = Some(0);
        let shown = matching(&posts, &HashSet::new(), &Query { sort: SortKey::Posted, ..Query::default() });
        assert_eq!(ids(&posts, &shown), ["a", "b", "c"], "posted long ago, so last however recently added");
        let random = run(Query { sort: SortKey::Random, ..Query::default() });
        assert_eq!(random, run(Query { sort: SortKey::Random, ..Query::default() }));
    }

    #[test]
    fn tree_nests_children_and_breaks_loops() {
        let folders = vec![
            folder("a", None),
            folder("b", Some("a")),
            folder("c", Some("missing")),
            folder("x", Some("y")),
            folder("y", Some("x")),
            folder("d", Some("b")),
        ];
        let tree = Tree::new(&folders);
        let named = |rows: Vec<(usize, usize)>| {
            rows.into_iter().map(|(at, depth)| (folders[at].id.clone(), depth)).collect::<Vec<_>>()
        };
        let all =
            [("a", 0), ("b", 1), ("d", 2), ("c", 0), ("x", 0), ("y", 0)].map(|(id, depth)| (id.to_string(), depth));
        assert_eq!(named(tree.rows(|_| true)), all);
        let closed = [("a", 0), ("c", 0), ("x", 0), ("y", 0)].map(|(id, depth)| (id.to_string(), depth));
        assert_eq!(named(tree.rows(|_| false)), closed);
        let a = tree.find("a").unwrap();
        let d = tree.find("d").unwrap();
        assert_eq!(tree.ancestors(d), [a, tree.find("b").unwrap()]);
        assert_eq!(tree.subtree(a).len(), 3);
        assert_eq!(tree.children(a), [tree.find("b").unwrap()]);
    }
}
