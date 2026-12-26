# Second Media Brain library

The library is this folder. All paths are relative to it. JSON is UTF-8. Times are UTC ISO 8601 strings with millisecond precision. No index or application is needed to read the collection.

- `files/` holds the original media, one file per item, including items in the trash.
- `metadata/items/<filename>.json` describes `files/<filename>`. Include the full extension: `Dune.jpg.json` and `Dune.png.json` are different records. If you rename the original, rename its JSON too and update `file` if present.
- `metadata/folders/<stem>.json` describes a virtual folder. Edit `name` to change the display label; keep the filename stable.
- `metadata/boards/<stem>.json`, if present, uses the **same filename** as its folder record. Neither filename needs to match the current display label.
- `metadata/settings.json` stores shared preferences. Device caches can be rebuilt from the originals.

Item and folder records have permanent unique `id` strings (1–80 ASCII letters, digits, `_` or `-`). Build lookup tables by reading the JSON files, not by guessing IDs from paths. An item's `folders` lists folder IDs; multiple folders can reference one original. `tags` is a list of strings. `rating` is 0–5. `posted` is the source publication date. A `trashed` timestamp hides an item without removing it. Optional fields include `notes`, source URLs, authorship, dimensions and duration. Preserve unknown fields when editing.

Use single, portable filename components up to 250 UTF-8 bytes before the `.json` suffix. Avoid reserved device names, trailing spaces or periods, control characters, `<>:"/\|?*`, `.sync-conflict-` and names differing only in case or Unicode normalization. Never overwrite another original. Use `name (2).ext`, `name (3).ext`, etc. for collisions. Publish media before the JSON; replace edited JSON atomically. Keep sync-conflict copies for manual review. Use one writer per record. Atomic replacement prevents torn JSON, not simultaneous edits; a batch of files is not a transaction.

## Item JSON

For `files/Frame.jpg`, only three keys are required in `metadata/items/Frame.jpg.json`:

```json
{
  "id": "frame_01",
  "created": "2026-12-25T10:00:00.000Z",
  "updated": "2026-12-25T10:00:00.000Z"
}
```

Keep `id` and `created` (when added) stable. Change `updated` on edits. Both timestamps can start out equal.

The JSON filename supplies `file` (if given, it must match exactly). The title defaults to `Frame` and the extension implies `image`. Use `name` or `type` to override those defaults. `source` is optional.

New imports omit redundant values but retain known details such as size, dimensions and source. Existing full records stay in the full format. Build 55 requires `file`, `name`, `type` and `source`; upgrade all readers before importing into a shared library.

Optional additions to the same object:

```json
{
  "notes": "I like how the light catches the cat's ear.",
  "tags": ["lighting", "reference"],
  "folders": ["light_01"],
  "fields": {
    "caption": "An orange cat peers through a metal grille.",
    "subjects": ["cat", "grille"],
    "Lens (mm)": 35
  }
}
```

`notes` is the editable **Add a note** text. `description` is optional source text, not the editable note.

Only `tags` populate the tag sidebar and match `#` prefix searches. Trim tags, collapse whitespace to single spaces and normalize to Unicode NFC. Compare by Unicode lowercase, not full case folding: `CAFÉ` and `café` match, but `Straße` and `STRASSE` do not. Count a tag once per item and keep the first spelling. Limit new tags to 40 Unicode characters after normalization; do not truncate existing tags.

`fields` is optional and has no required keys. Use any labels and JSON values. The inspector displays them separately; plain and regex searches include their values. `caption` and `subjects` are examples, not special fields. Edit these in the item JSON. Never replace an existing record with the minimal example: preserve its ID and all unrelated fields.

## Folder and saved board JSON

A minimal `metadata/folders/Lighting.json` requires `id`, `name` and `created`:

```json
{
  "id": "light_01",
  "name": "Lighting",
  "created": "2026-12-25T10:00:00.000Z"
}
```

Keep `id` and `created` stable. Optional `parent` is another folder ID (omit for a top-level folder), `order` is a number for sorting and `color` is a color string. Membership lives in each item's `folders` array, as in the example above.

A minimal `metadata/boards/Lighting.json` is `{"mode":"free"}`. Stored `mode` values are `free`, `grid` and `masonry`. For a free board containing `frame_01`, the optional camera and placement data look like this:

```json
{
  "mode": "free",
  "view": {"x": 0, "y": 0, "s": 1},
  "spots": {"frame_01": {"x": 20, "y": 30, "w": 320, "h": 180}},
  "zOrder": ["frame_01"]
}
```

`view` requires numeric offsets `x`, `y` and positive scale `s` when present. `spots` maps item IDs to rectangles; `zOrder` lists IDs in stacking order. Display only current, non-trashed folder members not listed in the optional `hidden` array of item IDs. **Remove from board** adds IDs to `hidden` without changing folder membership or trash status. **Show removed items** clears it. Older apps may display those items again. Preserve stale placements: `grid` and `masonry` compute positions automatically and may retain `spots` from a previous free layout.

## Selection export (version 1)

An export is a review snapshot, not another library. `manifest.json` contains `version: 1`, `context` (`gallery`, `preview` or `board`) and an ordered `items` array. The desktop captures IDs and positions when export starts, then checks each record against disk as it generates the sheets. A missing, re-assigned or newly trashed record aborts the export. An unavailable original keeps its numbered slot with `preview: false`.

Each entry has a one-based `number` (continuous across sheets), `sheet` (a sibling JPEG such as `sheet-001.jpg`), `preview`, stable item `id`, `name`, `type`, `tags` and `rating`. The app lays out up to 16 previews per sheet, left to right then top to bottom. In board context, export `layout` is `Free`, `Grid` or `Waterfall` and the entry's `spot` is its rectangle in board coordinates. These are not the saved board's `mode` and `spots` keys. The sheets don't reproduce spatial positions. Editing the export has no effect on the library.
