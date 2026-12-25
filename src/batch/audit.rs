use super::*;

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub matched: usize,
    pub changes: usize,
    pub captions: usize,
    pub terms: usize,
    pub new_terms: usize,
    pub repeated: usize,
    pub generic: usize,
    pub warnings: Vec<String>,
}

fn terms<'a>(item: &'a Item, vocab: &Vocabulary) -> impl Iterator<Item = &'a str> {
    let subjects = item.extra.get("fields").and_then(|f| f.get(&vocab.subjects_field)).and_then(Value::as_array);
    item.tags.iter().map(String::as_str).chain(subjects.into_iter().flatten().filter_map(Value::as_str))
}

#[derive(Default)]
struct Counts {
    captions: BTreeMap<String, usize>,
    terms: BTreeMap<String, usize>,
    generic: usize,
}

impl Counts {
    fn add_caption(&mut self, text: &str) {
        let caption = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if caption.len() < 15
            || [
                "visual reference image",
                "original filename",
                "placeholder",
                "no description",
                "image unavailable",
                "unknown image",
            ]
            .iter()
            .any(|phrase| caption.contains(phrase))
        {
            self.generic += 1;
        }
        *self.captions.entry(caption).or_default() += 1;
    }

    fn add_term(&mut self, term: &str) {
        *self.terms.entry(term.to_lowercase()).or_default() += 1;
    }

    fn report(&self, matched: usize, changes: usize, new_terms: usize) -> Report {
        let repeated: usize = self.captions.values().filter(|&&n| n > 1).sum();
        let mut warnings = Vec::new();
        if repeated > 0 {
            warnings.push(format!("{repeated} entries share a caption with another entry"));
        }
        if self.generic > 0 {
            warnings.push(format!("{} short or generic captions", self.generic));
        }
        if new_terms >= 20 && new_terms * 2 > changes {
            warnings.push(format!("{new_terms} new terms for {changes} edits. Check vocabulary before applying."));
        }
        Report {
            matched,
            changes,
            captions: self.captions.values().sum(),
            terms: self.terms.values().sum(),
            new_terms,
            repeated,
            generic: self.generic,
            warnings,
        }
    }
}

impl Report {
    pub(super) fn for_changes(
        items: &BTreeMap<String, Item>,
        changes: &[Change],
        vocab: &Vocabulary,
        matched: usize,
    ) -> Self {
        let mut known = BTreeSet::new();
        for item in items.values() {
            known.extend(terms(item, vocab).map(str::to_lowercase));
        }
        let mut counts = Counts::default();
        for change in changes {
            let item = &items[&change.id];
            let fields = change.after.get("fields");
            let caption = fields.and_then(|f| f.get(&vocab.caption_field)).and_then(Value::as_str);
            if let Some(text) = caption.filter(|s| Some(*s) != vocab.caption(item)) {
                counts.add_caption(text);
            }
            if let Some(note) = change.after.get("notes").and_then(Value::as_str) {
                counts.add_caption(note);
            }
            for (list, previous) in [
                (change.after.get("tags"), change.before.get("tags")),
                (
                    fields.and_then(|f| f.get(&vocab.subjects_field)),
                    change.before.get("fields").and_then(|f| f.get(&vocab.subjects_field)),
                ),
            ] {
                for term in list.and_then(Value::as_array).into_iter().flatten() {
                    if !previous.and_then(Value::as_array).is_some_and(|old| old.contains(term))
                        && let Some(s) = term.as_str()
                    {
                        counts.add_term(s);
                    }
                }
            }
        }
        let new_terms = counts.terms.keys().filter(|term| !known.contains(*term)).count();
        counts.report(matched, changes.len(), new_terms)
    }
}

pub fn audit(root: &Path) -> Result<Value> {
    let root = library_root(root)?;
    let vocab = Vocabulary::load(&root)?;
    let items = inventory(&root)?;
    let mut counts = Counts::default();
    let mut missing = 0;
    let mut unclassified = 0;
    for item in items.values() {
        if item.kind == "image" && vocab.caption(item).is_none() {
            unclassified += 1;
        }
        if matches!(item.kind.as_str(), "image" | "gif" | "video")
            && regular(&root.join("files").join(&item.file)).is_err()
        {
            missing += 1;
        }
        if let Some(text) = vocab.caption(item).or(item.notes.as_deref()).filter(|s| !s.trim().is_empty()) {
            counts.add_caption(text);
        }
        for term in terms(item, &vocab) {
            counts.add_term(term);
        }
    }
    let mut candidates = BTreeMap::new();
    for term in counts.terms.keys() {
        if let Some(target) = vocab.aliases.get(term) {
            candidates.insert(term, target.as_str());
        } else if let Some(singular) = term.strip_suffix('s')
            && counts.terms.contains_key(singular)
        {
            candidates.insert(term, singular);
        }
    }
    Ok(serde_json::json!({"summary": counts.report(items.len(), 0, 0), "unclassifiedImages": unclassified,
        "missingOriginals": missing, "distinctTerms": counts.terms.len(), "singleUseTerms": counts.terms.values().filter(|&&v| v == 1).count(),
        "suggestedAliases": candidates, "termCounts": counts.terms}))
}
