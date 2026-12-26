use std::collections::HashSet;

use super::*;

pub struct SavedItems {
    pub tiles: Vec<Tile>,
    pub undo: ItemEdit,
}

/// The two sides of the field actually written, not the gallery's possibly stale copy of the item.
pub struct ItemEdit {
    pub field: Field,
    changes: Vec<Change>,
}

struct Change {
    id: String,
    file: String,
    created: Millis,
    trashed: Option<Millis>,
    expected: Contents,
    restore: Contents,
}

#[derive(PartialEq)]
enum Contents {
    Name(String),
    Notes(Option<String>),
    Rating(u8),
    Tags(Vec<String>),
    Folders(Vec<String>, Option<Value>),
    Trashed(Option<Millis>),
}

impl Contents {
    fn read(item: &Item, field: Field) -> Self {
        match field {
            Field::Name => Self::Name(item.name.clone()),
            Field::Notes => Self::Notes(item.notes.clone()),
            Field::Rating => Self::Rating(item.rating),
            Field::Tags => Self::Tags(item.tags.clone()),
            Field::Folders => Self::Folders(item.folders.clone(), item.extra.get("folderAdded").cloned()),
            Field::Trashed => Self::Trashed(item.trashed),
        }
    }

    fn apply(&self, item: &mut Item) {
        match self {
            Self::Name(name) => item.name.clone_from(name),
            Self::Notes(notes) => item.notes.clone_from(notes),
            Self::Rating(rating) => item.rating = *rating,
            Self::Tags(tags) => item.tags.clone_from(tags),
            Self::Folders(folders, dates) => {
                item.folders.clone_from(folders);
                if let Some(dates) = dates {
                    item.extra.insert("folderAdded".into(), dates.clone());
                } else {
                    item.extra.remove("folderAdded");
                }
            }
            Self::Trashed(stamp) => item.trashed = *stamp,
        }
    }
}

impl ItemEdit {
    pub fn count(&self) -> usize {
        self.changes.len()
    }

    pub fn imported(tiles: &[Tile]) -> Self {
        let now = Millis::now();
        let changes = tiles
            .iter()
            .filter_map(|tile| {
                Some(Change {
                    id: tile.id.clone(),
                    file: tile.file.as_ref()?.file_name()?.to_str()?.to_owned(),
                    created: Millis(tile.created),
                    trashed: None,
                    expected: Contents::Trashed(None),
                    restore: Contents::Trashed(Some(now)),
                })
            })
            .collect();
        Self { field: Field::Trashed, changes }
    }
}

impl Store {
    /// Check the entire batch before writing. Undo must not create conflict drafts, replace other fields,
    /// edit a different item under the same filename or restore a membership in a deleted folder.
    pub fn replay(&self, edit: &ItemEdit) -> anyhow::Result<SavedItems> {
        let folders = if edit.field == Field::Folders {
            load_folders(&self.root)?.into_iter().map(|folder| folder.id).collect::<HashSet<_>>()
        } else {
            HashSet::new()
        };
        let prepared = edit
            .changes
            .par_iter()
            .map(|change| -> anyhow::Result<_> {
                let item = self.library.read_item(&change.file)?;
                if item.id != change.id
                    || item.created != change.created
                    || item.trashed != change.trashed
                    || Contents::read(&item, edit.field) != change.expected
                {
                    bail!("{} changed on disk; reload metadata before editing again", change.file);
                }
                let mut next = item.clone();
                change.restore.apply(&mut next);
                if edit.field == Field::Folders
                    && next.folders.iter().any(|id| !item.folders.contains(id) && !folders.contains(id))
                {
                    bail!("Cannot restore a folder that no longer exists");
                }
                Ok((item, next))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        self.write_changes(prepared, edit.field)
    }

    pub(super) fn write_changes(&self, prepared: Vec<(Item, Item)>, field: Field) -> anyhow::Result<SavedItems> {
        let results = prepared
            .into_par_iter()
            .map(|(original, mut next)| -> anyhow::Result<_> {
                let file = self.library.media_path(&original.file)?;
                if original == next {
                    return Ok((Tile::from_item(next, Some(file), None), None));
                }
                if self.library.read_item(&original.file)? != original {
                    let path = self.keep_conflict("items", &original.id, &next)?;
                    bail!(SavedConflict(format!(
                        "{} changed during the edit; your version is in {}",
                        original.file,
                        path.display()
                    )));
                }
                next.updated = Millis::now();
                self.library.update_item(&next)?;
                let change = Change {
                    expected: Contents::read(&next, field),
                    restore: Contents::read(&original, field),
                    id: original.id,
                    file: original.file,
                    created: original.created,
                    trashed: next.trashed,
                };
                Ok((Tile::from_item(next, Some(file), None), Some(change)))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut tiles = Vec::with_capacity(results.len());
        let mut changes = Vec::new();
        for (tile, change) in results {
            tiles.push(tile);
            changes.extend(change);
        }
        Ok(SavedItems { tiles, undo: ItemEdit { field, changes } })
    }
}
