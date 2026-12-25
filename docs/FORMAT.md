# Second Media Brain library

The library is this folder. All paths are relative to it. JSON is UTF-8. Times are UTC ISO 8601 strings with millisecond precision. No index or application is needed to read the collection.

- `files/` holds the original media, one file per item, including items in the trash.
- `metadata/items/<filename>.json` describes `files/<filename>`. Include the full extension: `Dune.jpg.json` and `Dune.png.json` are different records. `file` is exactly the filename, never a path. `name` is an editable display title, not a path. Renaming a file manually requires renaming the JSON and updating `file` too.
- `metadata/folders/<label>.json` describes a virtual folder. `name` is its display name, `parent` is a folder ID or absent at the top level, and `order` controls sorting. Filenames may have suffixes to distinguish identically named folders.
- `metadata/boards/<label>.json`, if present, uses the **same filename** as its folder record. `spots` maps item IDs to rectangles (`x`, `y`, `w`, `h`). `zOrder` lists item IDs in stacking order. `view` stores camera position and scale. Rename a folder's two JSON files together.
- `metadata/settings.json` stores shared preferences. Device caches can be rebuilt from the originals.

Item and folder records have permanent unique `id` strings (1–80 ASCII letters, digits, `_` or `-`). Build lookup tables by reading the JSON files, not by guessing IDs from paths. An item's `folders` lists folder IDs; multiple folders can reference one original. `tags` is a list of strings. `rating` is 0–5. `created` and `updated` refer to the entry, `posted` to the source. A `trashed` timestamp hides an item without removing it. Optional fields include `notes`, source URLs, authorship, dimensions and duration. Preserve unknown fields when editing.

Use single, portable filename components up to 250 UTF-8 bytes before the `.json` suffix. Avoid reserved device names, trailing spaces or periods, control characters, `<>:"/\|?*`, `.sync-conflict-` and names differing only in case or Unicode normalization. Never overwrite another original. Use `name (2).ext`, `name (3).ext`, etc. for collisions. Publish media before the JSON; replace edited JSON atomically. Keep sync-conflict copies for manual review. Use one writer per record. Atomic replacement prevents torn JSON, not simultaneous edits; a batch of files is not a transaction.

## Item JSON

For `files/Frame.jpg`, the smallest complete record is `metadata/items/Frame.jpg.json` with these seven required keys:

```json
{
  "id": "frame_01",
  "file": "Frame.jpg",
  "name": "Engine room",
  "type": "image",
  "source": "upload",
  "created": "2026-12-25T10:00:00.000Z",
  "updated": "2026-12-25T10:00:00.000Z"
}
```

These optional keys can go in the same object:

```json
{
  "notes": "I like how the light catches the cat's ear.",
  "tags": ["lighting", "reference"],
  "fields": {
    "caption": "An orange cat peers through a metal grille.",
    "subjects": ["cat", "grille"],
    "Lens (mm)": 35
  }
}
```

`notes` is the editable **Add a note** text. Only `tags` populate the tag sidebar and match `#` searches. `description` is optional source text, not the editable note.

`fields` is optional and has no required keys. Use any labels and JSON values. The inspector displays them separately; plain and regex searches include their values. `caption` and `subjects` are examples, not special fields. Edit these in the item JSON. Never replace an existing record with the minimal example: preserve its ID and all unrelated fields.

## Selection export (version 1)

An export is a review snapshot, not another library. `manifest.json` contains `version: 1`, `context` (`gallery`, `preview` or `board`) and an ordered `items` array. The desktop captures IDs and positions when export starts, then checks each record against disk as it generates the sheets. A missing, re-assigned or newly trashed record aborts the export. An unavailable original keeps its numbered slot with `preview: false`.

Each entry has a one-based `number` (continuous across sheets), `sheet` (a sibling JPEG such as `sheet-001.jpg`), `preview`, stable item `id`, `name`, `type`, `tags` and `rating`. The app lays out up to 16 previews per sheet, left to right then top to bottom. In board context, `layout` is `Free`, `Grid` or `Waterfall` and the entry's `spot` is its rectangle in board coordinates. The sheets don't reproduce spatial positions. Editing the export has no effect on the library.
