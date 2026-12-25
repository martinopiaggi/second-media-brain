use super::*;

#[derive(Serialize, Deserialize)]
struct Journal {
    version: u8,
    changes: Vec<Change>,
}

fn history(root: &Path) -> Result<PathBuf> {
    let path = root.join(".smb-history");
    if path.try_exists()? {
        ensure!(path.canonicalize()? == path && path.is_dir(), "linked or invalid history directory");
    } else {
        ensure!(!path.is_symlink(), "linked history directory");
    }
    Ok(path)
}

fn latest(dir: &Path) -> Result<String> {
    ensure!(dir.is_dir(), "no batch to undo");
    fs::read_dir(dir)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_suffix(".json")?;
            (is_valid_id(id) && entry.file_type().ok()?.is_file()).then(|| id.to_owned())
        })
        .max()
        .context("no batch to undo")
}

fn validate(change: &Change, items: &BTreeMap<String, Item>) -> Result<()> {
    let item = items.get(&change.id).context("missing or trashed item")?;
    ensure!(item.file == change.file, "filename does not match ID");
    ensure!(
        change.before != change.after
            && change
                .before
                .keys()
                .chain(change.after.keys())
                .all(|k| matches!(k.as_str(), "notes" | "tags" | "fields")),
        "invalid history fields"
    );
    Ok(())
}

fn snapshot(record: &Object, change: &Change) -> Object {
    record
        .iter()
        .filter(|(k, _)| change.before.contains_key(*k) || change.after.contains_key(*k))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn read_record(root: &Path, change: &Change) -> Result<(PathBuf, Vec<u8>, Object)> {
    let path = root.join("metadata/items").join(format!("{}.json", change.file));
    regular(&path)?;
    regular(&root.join("files").join(&change.file))?;
    let bytes = fs::read(&path)?;
    let record: Object = serde_json::from_slice(&bytes)?;
    ensure!(
        record.get("id").and_then(Value::as_str) == Some(&change.id)
            && record.get("file").and_then(Value::as_str) == Some(&change.file)
            && record.get("trashed").is_none_or(Value::is_null),
        "record moved or trashed: {}",
        change.id
    );
    Ok((path, bytes, record))
}

pub fn undo(root: &Path, id: Option<&str>) -> Result<Plan> {
    let root = library_root(root)?;
    let dir = history(&root)?;
    let id = match id {
        Some(id) => id.to_owned(),
        None => latest(&dir)?,
    };
    ensure!(is_valid_id(&id), "invalid batch ID");
    let path = dir.join(format!("{id}.json"));
    regular(&path)?;
    let journal: Journal = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(journal.version == 1, "unsupported history version");
    let items = inventory(&root)?;
    let mut changes = Vec::new();
    let mut seen = HashSet::new();
    for mut change in journal.changes {
        validate(&change, &items)?;
        ensure!(seen.insert(change.id.clone()), "duplicate history ID");
        let (_, _, record) = read_record(&root, &change)?;
        let current = snapshot(&record, &change);
        if current == change.before {
            continue;
        }
        ensure!(current == change.after, "{} changed since the batch; not reverting", change.file);
        std::mem::swap(&mut change.before, &mut change.after);
        changes.push(change);
    }
    let report = Report { matched: seen.len(), changes: changes.len(), ..Default::default() };
    Ok(Plan { root, changes, report, undoing: Some(id) })
}

impl Plan {
    pub fn commit(self) -> Result<Option<String>> {
        let root = library_root(&self.root)?;
        let dir = history(&root)?;
        if self.changes.is_empty() && self.undoing.is_none() {
            return Ok(None);
        }
        if !dir.is_dir() {
            fs::create_dir(&dir)?;
        }
        let lock_path = dir.join("writer.lock");
        if lock_path.try_exists()? || lock_path.is_symlink() {
            regular(&lock_path)?;
        }
        let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(lock_path)?;
        lock.try_lock().context("another batch is running")?;
        let items = inventory(&root)?;
        let mut writes = Vec::new();
        let mut journal = Journal { version: 1, changes: self.changes };
        let now = Millis::now();
        for change in &mut journal.changes {
            validate(change, &items)?;
            let (path, bytes, mut record) = read_record(&root, change)?;
            let current = snapshot(&record, change);
            if self.undoing.is_none() {
                // Preserve absent vs. null notes and omitted default tags on undo.
                if current.get("notes").is_some_and(Value::is_null) {
                    change.before.entry("notes").or_insert(Value::Null);
                }
                if !current.contains_key("tags")
                    && change.before.get("tags").is_some_and(|v| v == &serde_json::json!([]))
                {
                    change.before.remove("tags");
                }
            }
            ensure!(current == change.before, "{} changed after preview; preview again", change.file);
            for key in change.before.keys() {
                record.remove(key);
            }
            record.extend(change.after.clone());
            record.insert("updated".into(), serde_json::to_value(now)?);
            let data = to_json(&record)?;
            let _: Item = serde_json::from_slice(&data)?;
            writes.push((path, bytes, data));
        }
        // Publish the inverse first. If interrupted, undo skips records still in their original state.
        let id = match &self.undoing {
            Some(id) => {
                regular(&dir.join(format!("{id}.json")))?;
                id.clone()
            }
            None => {
                let suffix = getrandom::u64().map_err(|e| anyhow::anyhow!("batch id: {e}"))?;
                let id = format!("{}-{suffix:016x}", now.0);
                create_atomic(&dir.join(format!("{id}.json")), &to_json(&journal)?)?;
                id
            }
        };
        for (path, before, after) in writes {
            regular(&path)?;
            ensure!(fs::read(&path)? == before, "record changed during batch {id}: {}", path.display());
            write_atomic(&path, &after).with_context(|| format!("writing batch {id}"))?;
            ensure!(fs::read(&path)? == after, "read-back failed in batch {id}: {}", path.display());
        }
        if self.undoing.is_some() {
            fs::rename(dir.join(format!("{id}.json")), dir.join(format!("{id}.undone")))?;
        }
        Ok(Some(id))
    }
}
