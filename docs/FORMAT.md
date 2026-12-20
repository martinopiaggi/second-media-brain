# Second Media Brain library

The library is this folder. All paths are relative to it. JSON is UTF-8. Times are UTC ISO 8601 strings with millisecond precision. No index or application is needed to read the collection.

- `files/` holds the original media, one file per item, including items in the trash.
- `metadata/items/<filename>.json` describes `files/<filename>`. Include the full extension: `Dune.jpg.json` and `Dune.png.json` are different records. `file` is exactly the filename, never a path. `name` is an editable display title, not a path. Renaming a file manually requires renaming the JSON and updating `file` too.
- `metadata/folders/<label>.json` describes a virtual folder. `name` is its display name, `parent` is a folder ID or absent at the top level, and `order` controls sorting. Filenames may have suffixes to distinguish identically named folders.
- `metadata/boards/<label>.json`, if present, uses the **same filename** as its folder record. `spots` maps item IDs to rectangles (`x`, `y`, `w`, `h`). `zOrder` lists item IDs in stacking order. `view` stores camera position and scale. Rename a folder's two JSON files together.
- `metadata/settings.json` stores shared preferences. Device caches can be rebuilt from the originals.

Item and folder records have permanent unique `id` strings (1–80 ASCII letters, digits, `_` or `-`). Build lookup tables by reading the JSON files, not by guessing IDs from paths. An item's `folders` lists folder IDs; multiple folders can reference one original. `tags` is a list of strings. `rating` is 0–5. `created` and `updated` refer to the entry, `posted` to the source. A `trashed` timestamp hides an item without removing it. Optional fields include `notes`, source URLs, authorship, dimensions and duration. Preserve unknown fields when editing.

Use single, portable filename components up to 250 UTF-8 bytes before the `.json` suffix. Avoid reserved device names, trailing spaces or periods, control characters, `<>:"/\|?*`, `.sync-conflict-` and names differing only in case or Unicode normalization. Never overwrite another original. Use `name (2).ext`, `name (3).ext`, etc. for collisions. Publish media before the JSON; replace edited JSON atomically. Keep sync-conflict copies for manual review.
