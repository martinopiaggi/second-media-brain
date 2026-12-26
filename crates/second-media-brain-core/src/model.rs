use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::time::Millis;

/// `metadata/items/<file>.json`. References use `id`, never the filename.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default, deserialize_with = "filename")]
    pub file: String,
    /// Omit inferred values only for new imports and records that already omit `file`.
    #[serde(skip)]
    pub compact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "number::optional")]
    pub duration: Option<f64>,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default)]
    pub rating: u8,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posted: Option<Millis>,
    pub created: Millis,
    pub updated: Millis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed: Option<Millis>,
    /// Preserve unknown fields when editing a record.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn filename<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let file = String::deserialize(deserializer)?;
    if file.is_empty() {
        return Err(serde::de::Error::custom("file must be omitted or name the original"));
    }
    Ok(file)
}

pub fn kind_of(ext: &str) -> &'static str {
    match ext {
        "gif" => "gif",
        "jpg" | "jpeg" | "png" | "webp" | "bmp" | "avif" | "heic" | "heif" | "tif" | "tiff" => "image",
        "mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v" => "video",
        _ => "file",
    }
}

impl Item {
    fn default_name(&self) -> &str {
        std::path::Path::new(&self.file).file_stem().and_then(|s| s.to_str()).unwrap_or(&self.file)
    }

    fn default_kind(&self) -> &'static str {
        kind_of(&self.ext().unwrap_or_default())
    }

    pub(crate) fn resolve(&mut self, file: &str) {
        if self.file.is_empty() {
            self.file = file.into();
            self.compact = true;
        }
        if self.name.is_empty() {
            self.name = self.default_name().into();
        }
        if self.kind.is_empty() {
            self.kind = self.default_kind().into();
        }
    }

    /// The file's extension, lowercased: what the media is, for items that have media.
    pub fn ext(&self) -> Option<String> {
        let (_, ext) = self.file.rsplit_once('.')?;
        Some(ext.to_ascii_lowercase())
    }
}

pub(crate) struct ItemRecord<'a>(pub &'a Item);

impl Serialize for ItemRecord<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let item = self.0;
        if !item.compact {
            return item.serialize(serializer);
        }
        let mut record = serde_json::to_value(item).map_err(serde::ser::Error::custom)?;
        if let Value::Object(fields) = &mut record {
            fields.retain(|key, _| match key.as_str() {
                "file" => false,
                "name" => item.name != item.default_name(),
                "type" => item.kind != item.default_kind(),
                "source" => !item.source.is_empty(),
                "size" => item.size != 0,
                "rating" => item.rating != 0,
                "tags" => !item.tags.is_empty(),
                "folders" => !item.folders.is_empty(),
                _ => true,
            });
        }
        record.serialize(serializer)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, with = "number")]
    pub order: f64,
    pub created: Millis,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    pub mode: String,
    #[serde(default)]
    pub view: Option<BoardView>,
    #[serde(default)]
    pub spots: BTreeMap<String, BoardSpot>,
    #[serde(default)]
    pub z_order: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden: BTreeSet<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoardView {
    #[serde(with = "number")]
    pub x: f64,
    #[serde(with = "number")]
    pub y: f64,
    #[serde(with = "number")]
    pub s: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoardSpot {
    #[serde(with = "number")]
    pub x: f64,
    #[serde(with = "number")]
    pub y: f64,
    #[serde(with = "number")]
    pub w: f64,
    #[serde(with = "number")]
    pub h: f64,
}

/// `metadata/settings.json`: one key per shared setting.
pub type Settings = Map<String, Value>;

/// Write whole coordinates as integers to avoid noisy changes when saving a board.
mod number {
    use serde::{Deserialize, Deserializer, Serializer};

    const LARGEST_EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

    pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        if value.fract() == 0.0 && value.abs() < LARGEST_EXACT_INTEGER {
            serializer.serialize_i64(*value as i64)
        } else {
            serializer.serialize_f64(*value)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        f64::deserialize(deserializer)
    }

    pub mod optional {
        use serde::{Deserialize, Deserializer, Serializer};

        pub fn serialize<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
            match value {
                Some(number) => super::serialize(number, serializer),
                None => serializer.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
            Option::<f64>::deserialize(deserializer)
        }
    }
}
