use std::collections::{HashMap, HashSet};

use crate::{catalog::Tile, edit::LibraryFolder};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    All,
    Uncategorized,
    Untagged,
    Trash,
    Folder(String),
    Tag(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Created,
    Name,
    Size,
    Dimensions,
    Rating,
    Random,
}

impl SortKey {
    pub const ALL: [SortKey; 6] = [
        SortKey::Created,
        SortKey::Name,
        SortKey::Size,
        SortKey::Dimensions,
        SortKey::Rating,
        SortKey::Random,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Created => "Date added",
            SortKey::Name => "Name",
            SortKey::Size => "File size",
            SortKey::Dimensions => "Dimensions",
            SortKey::Rating => "Rating",
            SortKey::Random => "Random",
        }
    }
}

pub const KINDS: [&str; 5] = ["image", "gif", "video", "bookmark", "file"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub view: View,
    pub text: String,
    pub kinds: Vec<String>,
    pub min_rating: u8,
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
            min_rating: 0,
            sort: SortKey::Created,
            descending: true,
            seed: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub all: usize,
    pub uncategorized: usize,
    pub untagged: usize,
    pub trash: usize,
}

/// Indexes into `tiles` of what the query shows, in order. A folder id that isn't in `folders` doesn't count.
pub fn matching(tiles: &[Tile], folders: &HashSet<String>, query: &Query) -> Vec<usize> {
    let words = words(&query.text);
    let mut shown: Vec<usize> = tiles
        .iter()
        .enumerate()
        .filter(|(_, tile)| in_view(tile, folders, &query.view))
        .filter(|(_, tile)| query.kinds.is_empty() || query.kinds.iter().any(|kind| kind == &tile.kind))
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
            counts
                .entry(tag.to_lowercase())
                .or_insert_with(|| (tag.clone(), 0))
                .1 += 1;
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

/// Folders in display order with their depth. A folder whose parent is missing or whose parents loop sits at the top.
pub fn folder_tree(folders: &[LibraryFolder]) -> Vec<(LibraryFolder, usize)> {
    let ids: HashSet<&str> = folders.iter().map(|folder| folder.id.as_str()).collect();
    let parent_of: HashMap<&str, Option<&str>> = folders
        .iter()
        .map(|folder| (folder.id.as_str(), folder.parent.as_deref()))
        .collect();
    let top_level = |folder: &LibraryFolder| -> bool {
        let Some(mut parent) = folder.parent.as_deref() else { return true };
        let mut seen = HashSet::from([folder.id.as_str()]);
        loop {
            if !ids.contains(parent) || !seen.insert(parent) {
                return true;
            }
            match parent_of.get(parent).copied().flatten() {
                Some(next) => parent = next,
                None => return false,
            }
        }
    };
    let mut out = Vec::with_capacity(folders.len());
    let mut stack: Vec<(&LibraryFolder, usize)> = folders
        .iter()
        .filter(|folder| top_level(folder))
        .rev()
        .map(|folder| (folder, 0))
        .collect();
    let mut placed = HashSet::new();
    while let Some((folder, depth)) = stack.pop() {
        if !placed.insert(folder.id.as_str()) {
            continue;
        }
        out.push((folder.clone(), depth));
        let children = folders
            .iter()
            .filter(|child| child.parent.as_deref() == Some(folder.id.as_str()) && !top_level(child));
        stack.extend(children.rev().map(|child| (child, depth + 1)));
    }
    out
}

/// The folder and every folder under it.
pub fn subtree(folders: &[LibraryFolder], root: &str) -> Vec<String> {
    let mut out = vec![root.to_string()];
    let mut index = 0;
    while index < out.len() {
        let parent = out[index].clone();
        for folder in folders {
            if folder.parent.as_deref() == Some(parent.as_str()) && !out.contains(&folder.id) {
                out.push(folder.id.clone());
            }
        }
        index += 1;
    }
    out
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
    if query.sort == SortKey::Random {
        shown.sort_by_key(|index| shuffle_key(&tiles[*index].id, query.seed));
        return;
    }
    shown.sort_by(|a, b| {
        let (left, right) = (&tiles[*a], &tiles[*b]);
        let order = match query.sort {
            SortKey::Created | SortKey::Random => left.created.cmp(&right.created),
            SortKey::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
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
        Tile {
            id: id.into(),
            name: id.into(),
            kind: "image".into(),
            ext: "jpg".into(),
            source: "upload".into(),
            width: None,
            height: None,
            size: 0,
            thumb: None,
            file: None,
            rating: 0,
            tags: Vec::new(),
            notes: String::new(),
            about: String::new(),
            url: None,
            folders: Vec::new(),
            created,
            trashed: None,
        }
    }

    fn ids(tiles: &[Tile], shown: &[usize]) -> Vec<String> {
        shown.iter().map(|index| tiles[*index].id.clone()).collect()
    }

    fn folder(id: &str, parent: Option<&str>) -> LibraryFolder {
        LibraryFolder { id: id.into(), name: id.into(), parent: parent.map(Into::into), color: None }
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
        assert_eq!(stats(&tiles, &folders), Stats { all: 3, uncategorized: 2, untagged: 2, trash: 1 });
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
        assert_eq!(run(Query { sort: SortKey::Name, descending: false, ..Query::default() }), ["a", "b", "c"]);
        assert_eq!(run(Query { sort: SortKey::Rating, ..Query::default() }), ["b", "a", "c"]);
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
        ];
        let tree: Vec<_> = folder_tree(&folders).into_iter().map(|(f, depth)| (f.id, depth)).collect();
        assert_eq!(
            tree,
            vec![("a".into(), 0), ("b".into(), 1), ("c".into(), 0), ("x".into(), 0), ("y".into(), 0)]
        );
        assert_eq!(subtree(&folders, "a"), vec!["a".to_string(), "b".to_string()]);
    }
}
