use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;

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
    /// Publication date, falling back to the date added.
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

pub const KINDS: [&str; 3] = ["image", "gif", "video"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub view: View,
    pub text: String,
    pub kinds: Vec<String>,
    /// Treat the entire search string as a pattern instead of splitting it into words.
    pub regex: bool,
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
            regex: false,
            min_rating: 0,
            color: None,
            sort: SortKey::Created,
            descending: true,
            seed: 1,
        }
    }
}

impl Query {
    /// Count active filter categories, not individual choices.
    pub fn filters(&self) -> usize {
        self.kinds.len() + usize::from(self.min_rating > 0) + usize::from(self.color.is_some())
    }

    /// Whether words or filters hide part of the view, so an empty grid means "no matches", not "nothing here".
    pub fn is_filtered(&self) -> bool {
        self.has_search() || self.filters() > 0
    }

    pub fn has_search(&self) -> bool {
        if self.regex { !self.text.is_empty() } else { !self.text.trim().is_empty() }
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
    try_matching(tiles, folders, query).unwrap_or_default()
}

/// Compile once per search, never per item. An unfinished pattern must not silently match the whole library.
pub fn try_matching(tiles: &[Tile], folders: &HashSet<String>, query: &Query) -> Result<Vec<usize>, regex::Error> {
    let words = if query.regex && query.has_search() {
        let pattern = regex::RegexBuilder::new(&query.text).case_insensitive(true).size_limit(2 << 20).build()?;
        vec![Word::Pattern(pattern)]
    } else {
        words(&query.text)
    };
    let view = match &query.view {
        View::Tag(tag) => View::Tag(tag_key(tag)),
        view => view.clone(),
    };
    let mut shown: Vec<usize> = tiles
        .iter()
        .enumerate()
        .filter(|(_, tile)| in_view(tile, folders, &view))
        .filter(|(_, tile)| query.kinds.is_empty() || query.kinds.iter().any(|kind| kind == &tile.kind))
        .filter(|(_, tile)| tile.rating >= query.min_rating)
        .filter(|(_, tile)| words.iter().all(|word| word.matches(tile)))
        .map(|(index, _)| index)
        .collect();
    sort(&mut shown, tiles, query);
    Ok(shown)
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
        if untagged(tile) {
            stats.untagged += 1;
        }
    }
    stats
}

/// Parent of a normalized label or key. Legacy tags with empty segments are literal, not paths.
pub fn tag_parent(tag: &str) -> Option<&str> {
    let (parent, _) = tag.rsplit_once('/')?;
    tag.split('/').all(|part| !part.trim().is_empty()).then_some(parent)
}

/// Existing tags may be longer than the input limit. Never truncate their identity.
pub(crate) fn tag_label(tag: &str) -> String {
    if tag.is_ascii() && !tag.contains(char::is_whitespace) {
        return tag.to_owned();
    }
    let label: String = tag.split_whitespace().collect::<Vec<_>>().join(" ").nfc().collect();
    if tag_parent(&label).is_some() { label.split('/').map(str::trim).collect::<Vec<_>>().join("/") } else { label }
}

/// Case-insensitive identity of the complete tag path, including every parent.
pub fn tag_key(tag: &str) -> String {
    if tag.is_ascii() && !tag.contains(char::is_whitespace) {
        return tag.to_ascii_lowercase();
    }
    tag_label(tag).to_lowercase()
}

pub fn same_tag(a: &str, b: &str) -> bool {
    a == b || tag_key(a) == tag_key(b)
}

fn untagged(tile: &Tile) -> bool {
    tile.tags.iter().all(|tag| tag.trim().is_empty())
}

pub(crate) fn distinct_labels(labels: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    labels.filter(|label| !label.is_empty() && seen.insert(label.to_lowercase())).collect()
}

/// One chip per tag in first-seen order, keeping the first capitalization.
pub fn tag_labels<'a>(tags: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    distinct_labels(tags.into_iter().map(|tag| tag_label(tag)))
}

/// Count each live item once per path, including parents implied by its explicit tags.
pub fn tag_counts(tiles: &[Tile]) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, (String, usize)> = HashMap::new();
    let mut seen = HashSet::new();
    for tile in tiles.iter().filter(|tile| tile.trashed.is_none()) {
        seen.clear();
        for tag in &tile.tags {
            let label = tag_label(tag);
            let mut path = label.as_str();
            while !path.is_empty() {
                let key = path.to_lowercase();
                if !seen.insert(key.clone()) {
                    break; // This path's parents have already been counted too.
                }
                counts.entry(key).or_insert_with(|| (path.to_owned(), 0)).1 += 1;
                let Some(parent) = tag_parent(path) else { break };
                path = parent;
            }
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

/// Missing parents and cycles can arise during sync. Show affected folders at the top level.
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
        Tree::from_parents(index, parent)
    }

    pub fn tags(counts: &[(String, usize)]) -> Tree {
        let index: HashMap<_, _> = counts.iter().enumerate().map(|(at, (tag, _))| (tag_key(tag), at)).collect();
        let mut parent = vec![None; counts.len()];
        for (key, &at) in &index {
            parent[at] = tag_parent(key).and_then(|path| index.get(path).copied());
        }
        Tree::from_parents(index, parent)
    }

    fn from_parents(index: HashMap<String, usize>, parent: Vec<Option<usize>>) -> Tree {
        let mut children = vec![Vec::new(); parent.len()];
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
        View::Untagged => untagged(tile),
        View::Folder(id) => tile.folders.iter().any(|folder| folder == id),
        View::Tag(key) => in_tag_branch(tile, key),
    }
}

fn in_tag_branch(tile: &Tile, branch: &str) -> bool {
    !branch.is_empty()
        && tile.tags.iter().any(|tag| {
            let key = tag_key(tag);
            key == branch
                || (key.strip_prefix(branch).is_some_and(|rest| rest.starts_with('/')) && tag_parent(&key).is_some())
        })
}

fn in_some_folder(tile: &Tile, folders: &HashSet<String>) -> bool {
    tile.folders.iter().any(|folder| folders.contains(folder))
}

enum Word {
    Pattern(regex::Regex),
    TagPrefix(String),
    TagBranch(String),
    TagExact(String),
    Text { text: String, tag: String },
}

impl Word {
    fn matches(&self, tile: &Tile) -> bool {
        match self {
            // Match fields separately so anchors refer to one name, tag, etc., not an assembled search blob.
            Word::Pattern(pattern) => {
                let fields = [tile.name.as_str(), &tile.notes, &tile.ext, &tile.text, &tile.author];
                fields.into_iter().chain(tile.tags.iter().map(String::as_str))
                    .chain(tile.fields.iter().map(|(_, value)| value.as_str()))
                    .chain(tile.url.as_deref())
                    .filter(|s| !s.is_empty())
                    .any(|s| pattern.is_match(s))
                    // File imports store the display stem and extension separately.
                    || (!tile.ext.is_empty() && tile.name.rsplit_once('.').is_none_or(|(_, ext)| !ext.eq_ignore_ascii_case(&tile.ext))
                        && pattern.is_match(&format!("{}.{}", tile.name, tile.ext)))
            }
            Word::TagPrefix(prefix) => tile.tags.iter().any(|tag| tag_key(tag).starts_with(prefix)),
            Word::TagBranch(branch) => in_tag_branch(tile, branch),
            Word::TagExact(key) => tile.tags.iter().any(|tag| tag_key(tag) == *key),
            Word::Text { text, tag } => {
                tile.name.to_lowercase().contains(text)
                    || tile.notes.to_lowercase().contains(text)
                    || tile.fields.iter().any(|(_, value)| value.to_lowercase().contains(text))
                    || tile.about.contains(text)
                    || tile.ext == *text
                    || tile.tags.iter().any(|have| tag_key(have).contains(tag))
            }
        }
    }
}

/// An editable search for exactly the branch shown by `View::Tag`, even for literal slash tags.
pub fn tag_search(tag: &str) -> String {
    let label = tag_label(tag);
    let literal_slash = label.contains('/') && tag_parent(&label).is_none();
    if label.starts_with('=') || label.contains([' ', '"', '\\']) || literal_slash {
        let escaped = label.replace('\\', "\\\\").replace('"', "\\\"");
        format!("#\"{escaped}\"")
    } else if label.contains('/') {
        format!("#{label}")
    } else {
        format!("#{label}/")
    }
}

/// Quoting a tag selects a branch; an equals sign outside the quotes requires an explicit tag.
fn quoted_tag(text: &str) -> Option<(Word, &str)> {
    let (quoted, exact) = match text.strip_prefix("#=\"") {
        Some(rest) => (rest, true),
        None => (text.strip_prefix("#\"")?, false),
    };
    let mut chars = quoted.chars();
    let mut tag = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                let key = tag_key(&tag);
                let word = if exact { Word::TagExact(key) } else { Word::TagBranch(key) };
                return Some((word, chars.as_str()));
            }
            '\\' => tag.push(chars.next()?),
            _ => tag.push(ch),
        }
    }
    None
}

fn words(mut text: &str) -> Vec<Word> {
    let mut words = Vec::new();
    text = text.trim_start();
    while !text.is_empty() {
        if let Some((word, rest)) = quoted_tag(text) {
            words.push(word);
            text = rest.trim_start();
            continue;
        }
        let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        text = rest.trim_start();
        let Some(tag) = word.strip_prefix('#').filter(|s| !s.is_empty()) else {
            words.push(Word::Text { text: word.to_lowercase(), tag: tag_key(word) });
            continue;
        };
        if let Some(exact) = tag.strip_prefix('=').filter(|s| !s.is_empty()) {
            words.push(Word::TagExact(tag_key(exact)));
        } else if tag.contains('/') {
            // A trailing slash selects a whole branch even at the root: #art/ but not #artist.
            words.push(Word::TagBranch(tag_key(tag.strip_suffix('/').unwrap_or(tag))));
        } else {
            words.push(Word::TagPrefix(tag_key(tag)));
        }
    }
    words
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
        Tile::from_item(crate::catalog::tests::item(id, created), None, None)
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
    fn unicode_tags_count_items_and_match_chips_views_and_search() {
        let mut tiles = vec![tile("a", 1), tile("b", 2), tile("c", 3), tile("d", 4)];
        tiles[0].tags = vec!["  CAFE\u{301}\tNOIR ".into(), "café noir".into()];
        tiles[1].tags = vec!["café noir".into()];
        tiles[2].tags = vec![" \t".into()];
        tiles[2].notes = "cafe\u{301}".into();
        tiles[3].tags = vec!["CAFÉ NOIR".into()];
        tiles[3].trashed = Some(9);
        assert_eq!(tag_counts(&tiles), [("CAFÉ NOIR".into(), 2)]);
        assert_eq!(tag_labels(tiles.iter().flat_map(|tile| &tile.tags)), ["CAFÉ NOIR"]);
        let folders = HashSet::new();
        let run = |view, text: &str| {
            let query = Query { view, text: text.into(), ..Query::default() };
            ids(&tiles, &matching(&tiles, &folders, &query))
        };
        assert_eq!(run(View::Tag(" Café\u{a0} noir ".into()), ""), ["b", "a"]);
        assert!(run(View::Tag("café".into()), "").is_empty());
        assert_eq!(run(View::All, "#cafe\u{301}"), ["b", "a"]);
        assert_eq!(run(View::All, "AFÉ"), ["b", "a"]);
        assert_eq!(run(View::All, "afe\u{301}"), ["c", "b", "a"]);
        assert_eq!(run(View::Untagged, ""), ["c"]);
        assert_eq!(stats(&tiles, &folders).untagged, 1);
        assert!(!same_tag("Straße", "STRASSE"));
    }

    #[test]
    fn tag_counts_and_views_include_each_item_once_per_branch_but_chips_remain_explicit() {
        let mut tiles = vec![tile("sea", 1), tile("sky", 2), tile("near", 3), tile("other", 4), tile("gone", 5)];
        tiles[0].tags = vec![
            "Cafe\u{301} / Photo / Sea".into(),
            "café/photo".into(),
            "café/photo/SEA".into(),
            "café/sketch".into(),
        ];
        tiles[1].tags = vec!["CAFÉ/Photo/sky".into(), "CAFÉ".into()];
        tiles[2].tags = vec!["café/photograph".into()];
        tiles[3].tags = vec!["caféine".into()];
        tiles[4].tags = vec!["café/photo".into()];
        tiles[4].trashed = Some(9);
        assert_eq!(tag_labels(&tiles[0].tags), ["Café/Photo/Sea", "café/photo", "café/sketch"]);
        assert!(same_tag("café/photo/sea", &tiles[0].tags[0]));
        assert!(!same_tag("café/photo", &tiles[0].tags[0]));
        let counts = tag_counts(&tiles);
        assert_eq!(counts.len(), 7);
        assert_eq!(counts[..2], [("Café".into(), 3), ("Café/Photo".into(), 2)]);
        let run = |view, text: &str| {
            let query = Query { view, text: text.into(), ..Query::default() };
            ids(&tiles, &matching(&tiles, &HashSet::new(), &query))
        };
        for (label, count) in &counts {
            let key = tag_key(label);
            if let Some(parent) = tag_parent(&key) {
                assert!(counts.iter().any(|(path, _)| tag_key(path) == parent));
            }
            let shown = run(View::Tag(label.clone()), "");
            assert_eq!(shown.len(), *count, "{label}");
            assert_eq!(shown, run(View::All, &tag_search(label)));
        }
        assert_eq!(tag_search("café"), "#café/");
        assert_eq!(tag_search("café/photo"), "#café/photo");
        assert_eq!(run(View::Tag(" CAFE\u{301} / photo ".into()), ""), ["sky", "sea"]);
        assert_eq!(run(View::All, "#café"), ["other", "near", "sky", "sea"]);
        assert_eq!(run(View::All, "#café/"), ["near", "sky", "sea"]);
        assert_eq!(run(View::All, "#CAFE\u{301}/photo"), ["sky", "sea"]);
        assert_eq!(run(View::All, "#=café"), ["sky"]);
        assert_eq!(run(View::All, "#=café/photo"), ["sea"]);
        assert!(run(View::All, "#=café/sketch/photo").is_empty());
    }

    #[test]
    fn tag_search_quotes_literal_labels_and_works_alongside_other_terms() {
        let labels = ["multi word", "two words/deep blue", "=blue", r#"say "hi"\there"#];
        let mut tiles = [tile("explicit", 1), tile("child", 2), tile("other", 3)];
        tiles[0].tags = labels.map(String::from).into();
        tiles[1].tags = labels.map(|label| format!("{label}/night")).into();
        tiles[2].tags = labels.map(|label| format!("{label}ish")).into();
        let run = |text: &str| {
            let query = Query { text: text.into(), ..Query::default() };
            ids(&tiles, &matching(&tiles, &HashSet::new(), &query))
        };
        for label in labels {
            assert_eq!(run(&tag_search(label)), ["child", "explicit"], "{label}");
        }
        assert_eq!(tag_search("multi word"), "#\"multi word\"");
        assert_eq!(run(r#" child  #"multi word"   #"=blue" "#), ["child"]);
        assert_eq!(run(r#"#="multi word" #"two words/deep blue""#), ["explicit"]);
    }

    #[test]
    fn malformed_slash_tags_are_distinct_literals_not_branches() {
        let labels = ["AC/DC", "AC//DC", "AC/ /DC", "AC/", "/AC"];
        let tiles = labels.map(|label| {
            let mut tile = tile(label, 1);
            tile.tags = vec![label.into()];
            tile
        });
        let counts = tag_counts(&tiles);
        assert_eq!(counts.len(), labels.len() + 1);
        assert!(counts.contains(&("AC".into(), 1)));
        assert!(!same_tag("AC//DC", "AC/DC"));
        for label in &labels[1..] {
            assert_eq!(tag_parent(label), None);
            let query = Query { text: tag_search(label), ..Query::default() };
            assert_eq!(ids(&tiles, &matching(&tiles, &HashSet::new(), &query)), [*label]);
        }
        let query = Query { view: View::Tag("AC".into()), ..Query::default() };
        assert_eq!(ids(&tiles, &matching(&tiles, &HashSet::new(), &query)), ["AC/DC"]);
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
    fn custom_fields_are_searchable_without_becoming_notes_or_tags() {
        let mut item = crate::catalog::tests::item("frame", 1);
        item.notes = Some("Personal comment".into());
        item.tags = vec!["lighting".into()];
        item.extra.insert(
            "fields".into(),
            serde_json::json!({
                "caption": "Orange cat behind a grille", "subjects": ["tabby", "metal"], "Lens (mm)": 35
            }),
        );
        let tiles = [Tile::from_item(item, None, None)];
        let found = |text: &str, regex| {
            let query = Query { text: text.into(), regex, ..Query::default() };
            !matching(&tiles, &HashSet::new(), &query).is_empty()
        };
        assert_eq!(tiles[0].notes, "Personal comment");
        assert!(found("tabby grille comment 35", false));
        assert!(found("^orange cat", true));
        assert!(found("#lighting", false));
        assert!(!found("#tabby", false));
    }

    #[test]
    fn regex_is_opt_in_matches_fields_and_respects_filters() {
        let mut tiles = vec![tile("Photo 09", 1), tile("other", 2), tile("remix", 3)];
        tiles[1].tags = vec!["Studio blue".into()];
        tiles[2].notes = "[draft]".into();
        tiles[1].rating = 5;
        let folders = HashSet::new();
        let run = |text: &str, regex: bool, min_rating: u8| {
            let query = Query { text: text.into(), regex, min_rating, ..Query::default() };
            try_matching(&tiles, &folders, &query).map(|indices| ids(&tiles, &indices))
        };
        assert_eq!(run(r"^photo \d{2}\.jpg$", true, 0).unwrap(), ["Photo 09"]);
        assert_eq!(run("^studio blue$|^remix$", true, 1).unwrap(), ["other"]);
        assert_eq!(run(r"^\[draft\]$", true, 0).unwrap(), ["remix"]);
        assert!(run("(?-i)^photo", true, 0).unwrap().is_empty());
        assert_eq!(run("[", false, 0).unwrap(), ["remix"]);
        assert!(run("[", true, 0).is_err());
        assert_eq!(run("", true, 0).unwrap().len(), 3);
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
        let query = Query { kinds: vec!["image".into()], min_rating: 1, ..Query::default() };
        assert_eq!(run(query.clone()), ["a", "b"]);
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
