# Library lookup and edits

## Direct edits

Use regular file tools to read and write the library. The helper below is optional.

1. Read `FORMAT.md`. Match the item by ID and exact filename, including extension. For bulk writes, close other writers and back up the affected metadata outside the library.
2. Change only the requested keys. Merge custom properties into `fields`, preserving other keys. For example, setting `fields.lighting` to `"side light"` must not replace `fields.caption`. Use `notes` for **Add a note**, not the source `description`. Use existing folder IDs for membership. Validate references and avoid parent cycles.
3. Keep IDs and `created` stable. For changed items set `updated` to the current UTC ISO timestamp. Recheck the original bytes before replacing each record atomically with a temporary file in the same directory. Stop on concurrent changes. Read back the saved records, verify the intended differences and report conflicts. There is no multi-file transaction or built-in batch undo.
4. For requested imports, copy originals without overwriting existing files, then create the matching JSON with a new unique ID and both timestamps. Avoid changing originals for metadata work. Use `trashed` for moving an item to Trash and remove it for restore.

## Optional lookup helper

Run from the skill directory or use the absolute path to the bundled script. Substitute only user-approved paths and literal filter values. Pass separate arguments, never shell code built from metadata.

```sh
python3 -I scripts/catalog.py '/path/to/library' --folders
python3 -I scripts/catalog.py '/path/to/library' --folder-id lighting --limit 12
python3 -I scripts/catalog.py '/path/to/library' --tag cinematic --offset 12 --limit 12
python3 -I scripts/catalog.py '/path/to/library' --id img_123
```

Lookup reads metadata and checks original availability without writing. It prints a JSON page sorted by record filename, with `total`, `skipped` (invalid records) and `results`. `--offset` starts at zero; `--limit` defaults to 24 and cannot exceed 100. Filters combine. Tags are exact, case-insensitive matches. A short page is not a representative sample of the whole collection. A duplicate ID is ambiguous: stop and report it, don't repair it.

## Save a batch

This helper fills empty notes and merges tags. For other changes use [direct edits](#direct-edits). Use the explicit library root, not an export directory. Resolve each reviewed ID to the exact `file` from lookup. Prepare a private UTF-8 changes file outside the library. Each entry needs `id`, `file` and either `notes`, `tags` or both. An optional `number` is for review only. Example:

```json
{"version":1,"items":[{"id":"img_123","file":"Lake.jpg","notes":"A canoe rests on a pebble beach beside a still lake.","tags":["canoe","lake"]}]}
```

Preview first. Check that `matched` and `changes` agree with the requested scope. For bulk edits, close other writers and back up `metadata/` outside the library before applying. Run the second command only for requested edits:

```sh
python3 -I scripts/catalog.py '/path/to/library' --changes '/path/to/changes.json'
python3 -I scripts/catalog.py '/path/to/library' --changes '/path/to/changes.json' --apply
```

The helper validates the batch before writing. It fills empty notes, adds tags without case-insensitive duplicates and preserves source `description` and unknown fields. A different existing note, duplicate ID, filename mismatch, missing original or unavailable item stops the batch. Resolve conflicts with the user; don't force an overwrite.

Each changed record gets a UTC `updated` timestamp, an atomic replacement and a read-back check. The batch is not a transaction: on error, earlier writes may have succeeded. Repeat the preview to verify `changes: 0` or identify remaining work. Use **Ctrl+R** in the app if the view is stale.

## Record layout

- `metadata/items/<filename>.json` describes `files/<filename>`, including the extension. Only `id`, `created` and `updated` are required for an item. If present, `file` must exactly match the filename. Use the filename from lookup for changes even if the record omits `file`. `name` is only a display title. Use only regular files under the approved root. Skip symlinks, path traversal, `.sync-conflict-` copies and records with a `trashed` timestamp. Missing originals may still be syncing.
- `id` is permanent. `folders` contains folder IDs; `tags` contains strings. `rating` ranges from 0 (unrated) to 5. Notes and source information are private; omit them unless needed and explicitly requested.
- `metadata/folders/<label>.json` defines a folder. Resolve it by ID, not title. `parent` refers to another folder ID. Ask which one if multiple folders have the requested name.
- `metadata/boards/<label>.json` uses the folder record's **exact filename** when present. Intersect `spots` and `zOrder` with current non-trashed members; stale positions are retained by design. Only use `spots` for `mode: free`. In `grid` or `masonry` mode the saved spots may be from an earlier arrangement. `view` is the camera. Temporary boards and current selections exist only in the app; request an export.

If a file changes during review, verify the ID again or request a fresh export. Do not read extension tokens, device preferences or unrelated files.
