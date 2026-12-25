# Library lookup

Run from the skill directory or use the absolute path to the bundled script. Substitute only user-approved paths and literal filter values. Pass separate arguments, never shell code built from metadata.

```sh
python3 -I scripts/catalog.py '/path/to/library' --folders
python3 -I scripts/catalog.py '/path/to/library' --folder-id lighting --limit 12
python3 -I scripts/catalog.py '/path/to/library' --tag cinematic --offset 12 --limit 12
python3 -I scripts/catalog.py '/path/to/library' --id img_123
```

The helper reads metadata only and checks original availability. It prints a JSON page sorted by record filename, with `total`, `skipped` (invalid records) and `results`. `--offset` starts at zero; `--limit` defaults to 24 and cannot exceed 100. Filters combine. Tags are exact, case-insensitive matches. A short page is not a representative sample of the whole collection. A duplicate ID is ambiguous: stop and report it, don't repair it.

## Without the helper

- `metadata/items/<filename>.json` describes `files/<filename>`, including the extension. `file` must exactly match the filename. `name` is only a display title. Read only normal files under the approved root. Skip symlinks, path traversal, `.sync-conflict-` copies and records with a `trashed` timestamp. Missing originals may still be syncing.
- `id` is permanent. `folders` contains folder IDs; `tags` contains strings. `rating` ranges from 0 (unrated) to 5. Notes and source information are private; omit them unless needed and explicitly requested.
- `metadata/folders/<label>.json` defines a folder. Resolve it by ID, not title. `parent` refers to another folder ID. Ask which one if multiple folders have the requested name.
- `metadata/boards/<label>.json` uses the folder record's **exact filename** when present. Intersect `spots` and `zOrder` with current non-trashed members; stale positions are retained by design. Only use `spots` for `mode: free`. In `grid` or `masonry` mode the saved spots may be from an earlier arrangement. `view` is the camera. Temporary boards and current selections exist only in the app; request an export.

If a file changes during review, verify the ID again or request a fresh export. Do not read extension tokens, device preferences or unrelated files.
