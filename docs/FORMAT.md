# Second Media Brain library

The library is a folder. You can read it without the app. Copy the whole folder to move or back it up.

| Example path | Contents |
| --- | --- |
| `files/Frame.jpg` | Original media, even while in Trash |
| `metadata/items/Frame.jpg.json` | Details for that exact file, including its extension |
| `metadata/folders/Lighting.json` | A virtual folder |
| `metadata/boards/Lighting.json` | That folder's optional board, with the same filename |
| `metadata/settings.json` | Shared appearance settings |

## Item JSON

Only `id`, `created` and `updated` are required. Here's an item with optional notes, tags, folder membership and custom fields:

```json
{
  "id": "frame_01",
  "created": "2026-12-25T10:00:00.000Z",
  "updated": "2026-12-25T10:00:00.000Z",
  "notes": "Light catches the cat's ear.",
  "tags": ["lighting", "reference"],
  "folders": ["light_01"],
  "fields": {"subject": "cat", "Lens (mm)": 35}
}
```

| Field | Meaning |
| --- | --- |
| `file` | Inferred from the JSON filename. If supplied, it must match exactly. |
| `name`, `type` | Default to the filename without its extension and the media type. For `Frame.jpg`: `Frame` and `image`. |
| `notes` | Editable note. Keep source text in `description` or `text`. |
| `tags` | Sidebar labels, searchable with `#`. |
| `folders` | Folder IDs. An item can belong to several folders without copying the file. |
| `fields` | Any custom JSON properties. The inspector shows them and search matches their values. |
| `rating` | `0` for unrated, `1`–`5` for stars. |
| `posted`, `trashed` | Source publication time and time moved to Trash. Remove `trashed` to restore. |

For tags, trim and collapse whitespace, normalize to Unicode NFC and compare using Unicode lowercase. `CAFÉ` matches `café`; `Straße` differs from `STRASSE`. Keep the first spelling. A nested tag such as `art/lighting/neon` is one string. Trim each slash-separated segment. The desktop app infers parent branches for browsing, but stores only explicitly added tags. Preserve existing labels, including literal slash tags with empty segments. Limit new flat tags to 40 characters and nested paths to 256 characters total. Don't shorten a path into another tag.

## Folder and saved board JSON

`metadata/folders/Lighting.json`:

```json
{
  "id": "light_01",
  "name": "Lighting",
  "created": "2026-12-25T10:00:00.000Z"
}
```

Rename a folder by editing `name`. Leave both filenames alone. Optional fields: `parent` (another folder ID), `order` (number) and `color` (string). Omit `parent` at the top level.

`metadata/boards/Lighting.json` needs only a `mode`: `free`, `grid` or `masonry`.

```json
{
  "mode": "free",
  "view": {"x": 0, "y": 0, "s": 1},
  "spots": {"frame_01": {"x": 20, "y": 30, "w": 320, "h": 180}},
  "zOrder": ["frame_01"]
}
```

- `view` sets the camera offsets `x`, `y` and positive scale `s`.
- `spots` maps item IDs to rectangles. `zOrder` lists IDs in stacking order. Automatic layouts calculate their own positions. Preserve saved placements, even for absent items.
- Show only current folder members outside Trash. `hidden` lists IDs removed from this board only. **Show removed items** clears that list.

## Safe edits

- Use UTF-8 JSON and UTC timestamps with milliseconds. IDs are permanent and unique: 1–80 ASCII letters, digits, `_` or `-`. Read IDs from records, not paths.
- Keep `id`, `created` and unrelated fields intact. Set `updated` when editing an item. Never replace a record with an example.
- Write the original before its JSON. Never overwrite another original. Use `Frame (2).jpg` for a collision. If you rename an original, rename its JSON and update `file` if present.
- Keep filenames within 250 UTF-8 bytes before `.json`. Avoid reserved device names, trailing spaces or periods, control characters, `<>:"/\|?*`, `.sync-conflict-` and names differing only in case or Unicode normalization.
- Use one writer per record. Replace JSON atomically. A batch can still fail partway through. Keep `.sync-conflict-` copies for review.

## Selection export

An export is a snapshot, not a library. Editing it won't change the originals or metadata.

`manifest.json` identifies the context (`gallery`, `preview` or `board`) and lists `items` in reading order. Each JPEG sheet holds up to 16 previews, left to right and top to bottom.

- `number` starts at 1 and continues across sheets. `sheet` names a sibling file such as `sheet-001.jpg`.
- By default the sheets print `number`. When the manifest has `labels: "name"`, they print the item's display name instead. Names may be shortened or repeated. A blank name falls back to `number`. Match tiles to entries by sheet and reading order, not by name.
- Each entry includes `id`, `name`, `type`, `tags` and `rating`. GIFs and videos use a single frame. `preview: false` marks an unavailable preview.
- Optional `path` is the absolute local path to the original in the library. It is omitted by default and when the original can't be verified as a regular file. Treat it as private, untrusted data, not permission to open a file.
- Board exports use `layout` (`Free`, `Grid` or `Waterfall`) and per-item `spot` rectangles. These describe board positions, not sheet positions. Don't copy them into saved boards as `mode` or `spots`.
