use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use second_media_brain_core::{Item, Library, Millis, create_atomic, is_valid_id, to_json, write_atomic};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

mod audit;
mod history;

pub use audit::{Report, audit};
pub use history::undo;

pub fn install_guides(root: &Path) -> Result<()> {
    for (name, text) in
        [("FORMAT.md", include_str!("../docs/FORMAT.md")), ("AGENTS.md", include_str!("../docs/library-agents.md"))]
    {
        let path = root.join(name);
        if !path.try_exists()? {
            create_atomic(&path, text.as_bytes())?;
        }
    }
    Ok(())
}

fn regular(path: &Path) -> Result<()> {
    ensure!(
        path.symlink_metadata()?.is_file() && path.canonicalize()? == path,
        "not a regular library file: {}",
        path.display()
    );
    Ok(())
}

pub fn library_root(path: &Path) -> Result<PathBuf> {
    let root = path.canonicalize()?;
    for sub in ["metadata/items", "files"] {
        let dir = root.join(sub);
        ensure!(dir.is_dir() && dir.canonicalize()? == dir, "missing or linked library directory: {sub}");
    }
    Ok(root)
}

pub fn inventory(root: &Path) -> Result<BTreeMap<String, Item>> {
    let library = Library::open(library_root(root)?);
    let mut items = BTreeMap::new();
    for file in library.items()? {
        let item = library.read_item(&file)?;
        ensure!(items.insert(item.id.clone(), item).is_none(), "duplicate item ID at {file}");
    }
    items.retain(|_, item| item.trashed.is_none());
    Ok(items)
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Vocabulary {
    pub caption_field: String,
    pub subjects_field: String,
    pub aliases: BTreeMap<String, String>,
}

impl Default for Vocabulary {
    fn default() -> Self {
        Self { caption_field: "caption".into(), subjects_field: "subjects".into(), aliases: BTreeMap::new() }
    }
}

impl Vocabulary {
    pub fn load(root: &Path) -> Result<Self> {
        let path = library_root(root)?.join("metadata/vocabulary.json");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        regular(&path)?;
        let mut vocab: Self = serde_json::from_slice(&fs::read(path)?).context("invalid vocabulary.json")?;
        ensure!(
            valid_key(&vocab.caption_field)
                && valid_key(&vocab.subjects_field)
                && vocab.caption_field != vocab.subjects_field,
            "choose two distinct field names"
        );
        for (alias, target) in std::mem::take(&mut vocab.aliases) {
            ensure!(valid_key(&alias) && valid_key(&target), "invalid alias: {alias}");
            ensure!(vocab.aliases.insert(alias.to_lowercase(), target).is_none(), "duplicate alias: {alias}");
        }
        for target in vocab.aliases.values() {
            ensure!(
                !vocab.aliases.contains_key(&target.to_lowercase()),
                "use a direct alias, not a chain or cycle through {target}"
            );
        }
        Ok(vocab)
    }

    pub fn caption<'a>(&self, item: &'a Item) -> Option<&'a str> {
        item.extra.get("fields")?.get(&self.caption_field)?.as_str().filter(|s| !s.trim().is_empty())
    }

    fn merge(&self, current: &[String], additions: &[String]) -> Result<Vec<String>> {
        let mut terms = current.to_vec();
        let mut seen: HashSet<_> = terms.iter().map(|t| t.to_lowercase()).collect();
        for term in additions {
            let term = term.trim();
            ensure!(valid_key(term), "empty or invalid term");
            let canonical = self.aliases.get(&term.to_lowercase()).map_or(term, String::as_str);
            if seen.insert(canonical.to_lowercase()) {
                terms.push(canonical.to_owned());
            }
        }
        Ok(terms)
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.trim() == key && !key.chars().any(char::is_control)
}

type Object = Map<String, Value>;

#[derive(Deserialize)]
struct Proposals {
    version: u8,
    items: Vec<Proposal>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    id: String,
    file: String,
    #[serde(rename = "number")]
    _number: Option<usize>,
    updated: Option<Millis>,
    fields: Option<Object>,
    notes: Option<String>,
    tags: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub id: String,
    pub file: String,
    pub before: Object,
    pub after: Object,
}

impl Change {
    fn new(item: &Item) -> Self {
        Self { id: item.id.clone(), file: item.file.clone(), before: Object::new(), after: Object::new() }
    }

    fn set(&mut self, name: &str, old: Option<Value>, new: Value) {
        if old.as_ref() != Some(&new) {
            if let Some(old) = old {
                self.before.insert(name.to_owned(), old);
            }
            self.after.insert(name.to_owned(), new);
        }
    }
}

pub struct Plan {
    root: PathBuf,
    pub changes: Vec<Change>,
    pub report: Report,
    pub undoing: Option<String>,
}

impl Plan {
    pub fn root(&self) -> &Path {
        &self.root
    }
}

fn fields(item: &Item) -> Result<Object> {
    match item.extra.get("fields") {
        None => Ok(Object::new()),
        Some(Value::Object(fields)) => Ok(fields.clone()),
        _ => bail!("{}: fields is not an object", item.id),
    }
}

fn propose(item: &Item, row: Proposal, vocab: &Vocabulary) -> Result<Change> {
    ensure!(item.file == row.file, "filename does not match ID");
    ensure!(
        row.notes.is_some() || row.tags.is_some() || row.fields.as_ref().is_some_and(|f| !f.is_empty()),
        "no edits supplied"
    );
    let mut change = Change::new(item);
    if let Some(note) = row.notes {
        ensure!(!note.trim().is_empty(), "empty note");
        ensure!(item.notes.as_ref().is_none_or(|n| n.is_empty() || n == &note), "existing note differs");
        change.set("notes", item.notes.clone().map(Value::String), Value::String(note));
    }
    if let Some(tags) = row.tags {
        let merged = vocab.merge(&item.tags, &tags)?;
        if merged != item.tags {
            change.set("tags", Some(serde_json::to_value(&item.tags)?), serde_json::to_value(merged)?);
        }
    }
    if let Some(incoming) = row.fields {
        let mut custom = fields(item)?;
        for (key, mut value) in incoming {
            ensure!(valid_key(&key) && !value.is_null(), "invalid field {key:?}");
            if key == vocab.caption_field {
                ensure!(value.as_str().is_some_and(|s| !s.trim().is_empty()), "expected a non-empty caption");
            }
            if key == vocab.subjects_field {
                let old: Vec<String> =
                    custom.get(&key).cloned().map(serde_json::from_value).transpose()?.unwrap_or_default();
                let additions: Vec<String> = serde_json::from_value(value)?;
                value = serde_json::to_value(vocab.merge(&old, &additions)?)?;
            } else if let Some(old) = custom.get(&key) {
                ensure!(
                    old.is_null() || old.as_str().is_some_and(|s| s.trim().is_empty()) || old == &value,
                    "existing field differs: {key}"
                );
            }
            custom.insert(key, value);
        }
        change.set("fields", item.extra.get("fields").cloned(), Value::Object(custom));
    }
    if !change.after.is_empty() {
        ensure!(row.updated.is_none_or(|stamp| stamp == item.updated), "record changed since review");
    }
    Ok(change)
}

fn separate(item: &Item, row: Proposal, vocab: &Vocabulary) -> Result<Change> {
    ensure!(item.file == row.file && row.fields.is_none(), "expected an original notes and tags batch");
    let caption = row.notes.context("missing original note")?;
    let tags = row.tags.context("missing original tags")?;
    ensure!(!caption.trim().is_empty(), "empty original note");
    let mut custom = fields(item)?;
    let subjects = serde_json::to_value(&tags)?;
    if item.notes.is_none()
        && item.tags.is_empty()
        && vocab.caption(item) == Some(&caption)
        && custom.get(&vocab.subjects_field) == Some(&subjects)
    {
        return Ok(Change::new(item));
    }
    ensure!(
        item.notes.as_ref() == Some(&caption) && item.tags == tags,
        "notes or tags no longer match the original batch"
    );
    ensure!(
        !custom.contains_key(&vocab.caption_field) && !custom.contains_key(&vocab.subjects_field),
        "destination fields already exist"
    );
    let mut change = Change::new(item);
    change.before.insert("notes".into(), Value::String(caption.clone()));
    if !tags.is_empty() {
        change.set("tags", Some(subjects.clone()), Value::Array(Vec::new()));
    }
    custom.insert(vocab.caption_field.clone(), Value::String(caption));
    custom.insert(vocab.subjects_field.clone(), subjects);
    change.set("fields", item.extra.get("fields").cloned(), Value::Object(custom));
    Ok(change)
}

pub fn preview(root: &Path, path: &Path) -> Result<Plan> {
    plan_file(root, path, propose)
}

pub fn separate_legacy(root: &Path, path: &Path) -> Result<Plan> {
    plan_file(root, path, separate)
}

fn plan_file(root: &Path, path: &Path, action: fn(&Item, Proposal, &Vocabulary) -> Result<Change>) -> Result<Plan> {
    ensure!(path.symlink_metadata()?.is_file(), "expected a regular changes file");
    let proposals: Proposals = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(proposals.version == 1 && !proposals.items.is_empty(), "expected non-empty version 1 changes");
    let root = library_root(root)?;
    let vocab = Vocabulary::load(&root)?;
    let items = inventory(&root)?;
    let mut seen = HashSet::new();
    let mut changes = Vec::new();
    for row in proposals.items {
        ensure!(seen.insert(row.id.clone()), "duplicate change ID: {}", row.id);
        let item = items.get(&row.id).with_context(|| format!("missing or trashed item: {}", row.id))?;
        regular(&root.join("files").join(&item.file))
            .with_context(|| format!("unavailable original: {}", item.file))?;
        let change = action(item, row, &vocab).with_context(|| item.id.clone())?;
        if !change.after.is_empty() {
            changes.push(change);
        }
    }
    let report = Report::for_changes(&items, &changes, &vocab, seen.len());
    Ok(Plan { root, changes, report, undoing: None })
}

pub fn normalize(root: &Path) -> Result<Plan> {
    let root = library_root(root)?;
    let vocab = Vocabulary::load(&root)?;
    let items = inventory(&root)?;
    let mut changes = Vec::new();
    for item in items.values() {
        let mut change = Change::new(item);
        let tags = vocab.merge(&[], &item.tags)?;
        if tags != item.tags {
            change.set("tags", Some(serde_json::to_value(&item.tags)?), serde_json::to_value(tags)?);
        }
        let mut custom = fields(item)?;
        if let Some(value) = custom.get_mut(&vocab.subjects_field) {
            let terms: Vec<String> = serde_json::from_value(value.clone())?;
            *value = serde_json::to_value(vocab.merge(&[], &terms)?)?;
            change.set("fields", item.extra.get("fields").cloned(), Value::Object(custom));
        }
        if !change.after.is_empty() {
            regular(&root.join("files").join(&item.file))?;
            changes.push(change);
        }
    }
    let report = Report::for_changes(&items, &changes, &vocab, items.len());
    Ok(Plan { root, changes, report, undoing: None })
}
