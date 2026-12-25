# Library lookup and edits

Run from the skill directory or use the absolute path to the bundled script. Substitute only user-approved paths and literal filter values. Pass separate arguments, never shell code built from metadata.

```sh
python3 -I scripts/catalog.py '/path/to/library' --folders
python3 -I scripts/catalog.py '/path/to/library' --folder-id lighting --limit 12
python3 -I scripts/catalog.py '/path/to/library' --tag cinematic --offset 12 --limit 12
python3 -I scripts/catalog.py '/path/to/library' --id img_123
```

Lookup reads metadata and checks original availability without writing. It prints a JSON page sorted by record filename, with `total`, `skipped` (invalid records) and `results`. `--offset` starts at zero; `--limit` defaults to 24 and cannot exceed 100. Filters combine. Tags are exact, case-insensitive matches. A short page is not a representative sample of the whole collection. A duplicate ID is ambiguous: stop and report it, don't repair it.

## Save a batch

Use a trusted `smb` binary with the explicit library root. `smb --library PATH audit` shows term counts and possible aliases. For the requested scope, use `smb --library PATH review --unclassified --limit 64 --out /private/output`. Add `--folder NAME`, `--since 7d` or `--skip-noted` as appropriate. Inspect the numbered sheets yourself. Export does not classify images.

Prepare a private UTF-8 changes file outside the library. Copy each exact ID, filename and, when available, `updated` from the manifest. Use the returned caption and subjects field names. Other keys in `fields` are user-defined. Example:

```json
{"version":1,"items":[{"id":"img_123","file":"Lake.jpg","fields":{"caption":"A canoe rests on a pebble beach beside a still lake.","subjects":["canoe","lake"]}}]}
```

Preview first. Check that `matched` and `changes` agree with the requested scope. For bulk edits, close other writers and back up `metadata/` outside the library before applying. Run the second command only for requested edits:

```sh
smb --library '/path/to/library' apply '/path/to/changes.json' --dry-run
smb --library '/path/to/library' apply '/path/to/changes.json'
```

Review samples against the pixels. Investigate duplicate, generic and vocabulary warnings; never bypass them automatically. The CLI fills empty fields, merges subjects and keeps personal notes and tags unless explicitly supplied. A different existing note, duplicate ID, filename mismatch, missing original or unavailable item stops the batch. Resolve conflicts with the user; don't force an overwrite.

Each changed record gets a UTC `updated` timestamp, an atomic replacement and a read-back check. The batch is not a transaction: on error, earlier writes may have succeeded. Repeat the preview to verify `changes: 0` or identify remaining work. Use **Ctrl+R** in the app if the view is stale. Verify a search and the inspector. Use `smb --library PATH undo ID --dry-run` before a requested reversal. The older Python `--changes` option is for notes and tags only and has no batch history; prefer the native CLI.

## Record layout

- `metadata/items/<filename>.json` describes `files/<filename>`, including the extension. `file` must exactly match the filename. `name` is only a display title. Use only regular files under the approved root. Skip symlinks, path traversal, `.sync-conflict-` copies and records with a `trashed` timestamp. Missing originals may still be syncing.
- `id` is permanent. `folders` contains folder IDs; `tags` contains strings. `rating` ranges from 0 (unrated) to 5. Notes and source information are private; omit them unless needed and explicitly requested.
- `metadata/folders/<label>.json` defines a folder. Resolve it by ID, not title. `parent` refers to another folder ID. Ask which one if multiple folders have the requested name.
- `metadata/boards/<label>.json` uses the folder record's **exact filename** when present. Intersect `spots` and `zOrder` with current non-trashed members; stale positions are retained by design. Only use `spots` for `mode: free`. In `grid` or `masonry` mode the saved spots may be from an earlier arrangement. `view` is the camera. Temporary boards and current selections exist only in the app; request an export.

If a file changes during review, verify the ID again or request a fresh export. Do not read extension tokens, device preferences or unrelated files.
