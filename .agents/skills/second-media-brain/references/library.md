# Library lookup and edits

Use the approved library root, not an export. Never read credentials, device preferences or unrelated files. Keep notes and source details private unless requested.

## Direct edits

1. Read `FORMAT.md` if available. Match the permanent ID and exact filename. Stop on duplicate IDs or ambiguous targets. For bulk edits, close other writers and back up `metadata/` outside the library.
2. Change only requested keys. Merge individual `fields` properties. Use `notes` for personal notes, not `description`. Validate folder IDs and avoid parent cycles.
3. Preserve IDs, `created` and unrelated fields. Set `updated` on changed items. Recheck the original bytes and stop on concurrent edits. Write a temporary file in the same directory and replace the record atomically.
4. Read back the result and verify the differences. Report conflicts. A batch can fail after some files have changed.

For imports, copy the original without overwriting files, then create its JSON with a unique ID and both timestamps. For Trash, set `trashed` to a timestamp. Remove that key to restore. Metadata edits never change originals.

## Optional lookup helper

Run from the skill folder. Use approved paths and literal arguments. Never build shell commands from metadata.

```sh
python3 -I scripts/catalog.py '/path/to/library' --folders
python3 -I scripts/catalog.py '/path/to/library' --folder-id light_01 --limit 12
python3 -I scripts/catalog.py '/path/to/library' --tag lighting --offset 12 --limit 12
python3 -I scripts/catalog.py '/path/to/library' --id frame_01
```

Lookup is read-only. It returns `total`, `skipped` (invalid records) and `results` sorted by record filename. Filters combine. Tags match exactly, ignoring case. Offset starts at zero. The default limit is 24, maximum 100. Don't treat one page as a representative sample.

## Save a batch

The helper fills empty notes and adds tags. Use [direct edits](#direct-edits) for other changes.

1. Copy the [changes template](changes.json) outside the library. Keep it private.
2. For each item, use its exact `id` and `file` from lookup. Supply `notes`, `tags` or both. Optional `number` is for review only.
3. Preview and check `matched` and `changes`. Use the second command only for authorized edits.

```sh
python3 -I scripts/catalog.py '/path/to/library' --changes '/path/to/changes.json'
python3 -I scripts/catalog.py '/path/to/library' --changes '/path/to/changes.json' --apply
```

Validation stops on conflicting notes, duplicate IDs, filename mismatches and unavailable items or originals. Don't force an overwrite. Repeat the preview to verify `changes: 0`. Use **Ctrl+R** if the app needs a refresh.

## Record layout

Use regular files under the approved root. Skip symlinks, path traversal, `.sync-conflict-` copies and unrelated Trash. Missing originals may still be syncing.

- **JSON:** UTF-8. Use unique IDs of 1–80 ASCII letters, digits, `_` or `-`. Times are UTC with milliseconds, for example `2026-12-25T10:00:00.000Z`.
- **Items:** `metadata/items/Frame.jpg.json` describes `files/Frame.jpg`. Required: `id`, `created` and `updated`. If present, `file` must match exactly. `name` is a title. `folders` lists folder IDs. `rating` ranges from 0 (unrated) to 5.
- **Tags:** Trim and collapse whitespace, normalize to NFC and compare using Unicode lowercase. Keep the first spelling. Use `art/lighting/neon` for nested tags; don't add parent tags unless explicitly requested. Trim each segment. Limit new flat tags to 40 characters and full nested paths to 256. Preserve existing labels.
- **Folders:** `metadata/folders/Lighting.json` requires `id`, `name` and `created`. Optional `parent` is a folder ID. Rename via `name`, not the filename.
- **Boards:** `metadata/boards/Lighting.json` uses the folder's exact filename. Only `mode` is required: `free`, `grid` or `masonry`.

```json
{
  "mode": "free",
  "view": {"x": 0, "y": 0, "s": 1},
  "spots": {"frame_01": {"x": 20, "y": 30, "w": 320, "h": 180}},
  "zOrder": ["frame_01"]
}
```

Camera offsets are numeric and scale `s` is positive. Use `spots` only for free layout. Keep saved placements and stacking order, but display only current non-trashed members outside `hidden`. To remove from the board alone, add the ID to `hidden`.

For temporary boards or live selections, ask for an export. Export keys `layout` and `spot` don't belong in saved boards.
