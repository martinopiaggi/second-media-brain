import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import stat
import sys
import tempfile
import unicodedata


def media_type(filename):
    ext = Path(filename).suffix.lower()
    if ext == ".gif":
        return "gif"
    if ext in {".jpg", ".jpeg", ".png", ".webp", ".bmp", ".avif", ".heic", ".heif", ".tif", ".tiff"}:
        return "image"
    if ext in {".mp4", ".mov", ".webm", ".mkv", ".avi", ".m4v"}:
        return "video"
    return "file"


def records(root, folders):
    directory = root / "metadata" / ("folders" if folders else "items")
    if directory.resolve() != directory:
        raise ValueError("Linked metadata directories are not supported")
    if folders and not directory.exists():
        return
    timestamps = ("created",) if folders else ("created", "updated")
    seen = set()
    for path in sorted(directory.glob("*.json")):
        if ".sync-conflict-" in path.name or path.is_symlink() or not path.is_file():
            continue
        try:
            record = json.loads(path.read_text(encoding="utf-8"))
            if not isinstance(record, dict) or not isinstance(record.get("name", ""), str):
                raise ValueError
            key = record.get("id")
            if not isinstance(key, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,80}", key):
                raise ValueError
            for field in timestamps:
                stamp = record.get(field)
                if not isinstance(stamp, str) or datetime.fromisoformat(stamp.replace("Z", "+00:00")).tzinfo is None:
                    raise ValueError
            if folders:
                if "name" not in record:
                    raise ValueError
            else:
                if record.get("file", path.stem) != path.stem or "\\" in path.stem or path.stem in {".", ".."}:
                    raise ValueError
                for field in ("tags", "folders"):
                    values = record.get(field, [])
                    if not isinstance(values, list) or not all(isinstance(s, str) for s in values):
                        raise ValueError
        except (ValueError, OSError):
            yield None
            continue
        if key in seen:
            raise ValueError(f"Duplicate ID: {key}")
        seen.add(key)
        if record.get("trashed") is None:
            yield path, record


def tag_label(tag):
    # Python also treats four ASCII separators as whitespace; Rust uses Unicode White_Space.
    spaced = re.sub(r"[^\S\x1c-\x1f]+", " ", tag).strip(" ")
    label = unicodedata.normalize("NFC", spaced)
    parts = [part.strip(" ") for part in label.split("/")]
    return "/".join(parts) if all(parts) else label


def tag_labels(tags):
    labels = {}
    for tag in tags:
        label = tag_label(tag)
        if label:
            labels.setdefault(label.lower(), label)
    return labels


def lookup(args):
    root = args.library.resolve(strict=True)
    if not (root / "metadata" / "items").is_dir():
        raise ValueError("Expected a library containing metadata/items")
    wanted = tag_label(args.tag).lower() if args.tag is not None else None
    total = skipped = 0
    results = []
    for pair in records(root, args.folders):
        if pair is None:
            skipped += 1
            continue
        path, item = pair
        if args.id and item["id"] != args.id:
            continue
        if args.folder_id and args.folder_id not in item.get("folders", []):
            continue
        labels = {} if args.folders else tag_labels(item.get("tags", []))
        if wanted is not None and wanted not in labels:
            continue
        total += 1
        if total <= args.offset or len(results) >= args.limit:
            continue
        result = {"id": item["id"], "name": item.get("name") or Path(path.stem).stem}
        if args.folders:
            result.update(parent=item.get("parent"), record=path.name)
        else:
            source = root / "files" / path.stem
            available = source.is_file() and source.resolve() == source
            result.update(type=item.get("type") or media_type(path.stem), rating=item.get("rating", 0),
                          tags=list(labels.values()), file=path.stem if available else None)
        results.append(result)
    return {"total": total, "skipped": skipped, "results": results}


def merge_changes(item, change, filename):
    if change.get("file") != filename:
        raise ValueError(f"Filename mismatch: {item['id']}")
    if set(change) - {"number", "id", "file", "notes", "tags"} or not {"notes", "tags"} & change.keys():
        raise ValueError("Only notes and tags can be edited")
    updated = item.copy()
    if "notes" in change:
        note = change["notes"]
        if not isinstance(note, str) or not note.strip():
            raise ValueError("Expected a non-empty note")
        if item.get("notes") not in (None, "", note):
            raise ValueError(f"Existing note differs: {item['id']}")
        updated["notes"] = note
    tags = change.get("tags", [])
    if not isinstance(tags, list) or not all(isinstance(t, str) for t in tags):
        raise ValueError("Expected a list of non-empty tags")
    merged = list(item.get("tags", []))
    seen = set(tag_labels(merged))
    for tag in tags:
        label = tag_label(tag)
        if label.lower() in seen:
            continue
        parts = (part.strip(" ") for part in label.lstrip("#").split("/"))
        label = "/".join(part for part in parts if part)
        if not label:
            raise ValueError("Expected a list of non-empty tags")
        if "/" not in label:
            label = label[:40].rstrip(" ")
        elif len(label) > 256:
            raise ValueError("Nested tags must be at most 256 characters")
        if label.lower() not in seen:
            merged.append(label)
            seen.add(label.lower())
    if merged:
        updated["tags"] = merged
    return updated


def replace_record(path, original, updated):
    updated["updated"] = datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
    data = (json.dumps(updated, ensure_ascii=False, indent=2, allow_nan=False) + "\n").encode()
    if path.resolve() != path or not path.is_file():
        raise ValueError(f"Record unavailable: {original['id']}")
    handle = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    temp = Path(handle.name)
    try:
        with handle:
            handle.write(data)
        temp.chmod(stat.S_IMODE(path.lstat().st_mode))
        if path.resolve() != path or json.loads(path.read_bytes()) != original:
            raise ValueError(f"Record changed during edit: {original['id']}")
        temp.replace(path)
        if path.read_bytes() != data:
            raise ValueError(f"Could not verify edit: {original['id']}")
    finally:
        temp.unlink(missing_ok=True)


def edit_items(args):
    root = args.library.resolve(strict=True)
    batch = json.loads(args.changes.read_text(encoding="utf-8"))
    if not isinstance(batch, dict) or batch.get("version") != 1 or not isinstance(batch.get("items"), list):
        raise ValueError("Invalid changes file. Use the template in references/changes.json.")
    pending = {}
    for change in batch["items"]:
        key = change.get("id") if isinstance(change, dict) else None
        if not isinstance(key, str) or not key or key in pending:
            raise ValueError("Missing or duplicate change ID")
        pending[key] = change
    if not pending:
        raise ValueError("No changes supplied")

    plan = []
    for pair in records(root, False):
        if pair is None:
            raise ValueError("Invalid library record; check the library before editing")
        path, item = pair
        change = pending.pop(item["id"], None)
        if change is None:
            continue
        source = root / "files" / path.stem
        if source.resolve() != source or not source.is_file():
            raise ValueError(f"Original unavailable: {item['id']}")
        updated = merge_changes(item, change, path.stem)
        if updated != item:
            plan.append((path, item, updated))
    if pending:
        raise ValueError(f"Missing or unavailable item: {next(iter(pending))}")
    if args.apply:
        for path, item, updated in plan:
            replace_record(path, item, updated)
    return {"matched": len(batch["items"]), "changes": len(plan), "written": len(plan) if args.apply else 0}


def main():
    parser = argparse.ArgumentParser(description="List records or save notes and tags.", allow_abbrev=False)
    parser.add_argument("library", type=Path)
    parser.add_argument("--folders", action="store_true", help="List folders instead of items")
    parser.add_argument("--id", help="Exact item or folder ID")
    parser.add_argument("--folder-id", help="Direct members of this folder")
    parser.add_argument("--tag", help="Exact tag, ignoring case")
    parser.add_argument("--limit", type=int)
    parser.add_argument("--offset", type=int)
    parser.add_argument("--changes", type=Path, help="Preview a JSON batch of notes and tags")
    parser.add_argument("--apply", action="store_true", help="Write the supplied changes after validation")
    args = parser.parse_args()
    if args.changes:
        if args.folders or any(v is not None for v in (args.id, args.folder_id, args.tag, args.limit, args.offset)):
            parser.error("--changes cannot be combined with lookup options")
    else:
        if args.apply:
            parser.error("--apply requires --changes")
        if args.folders and (args.folder_id or args.tag):
            parser.error("--folder-id and --tag apply only to items")
        args.limit = 24 if args.limit is None else args.limit
        args.offset = args.offset or 0
        if not 1 <= args.limit <= 100 or args.offset < 0:
            parser.error("use --limit 1..100 and --offset >= 0")
    try:
        print(json.dumps(edit_items(args) if args.changes else lookup(args)))
    except (OSError, ValueError) as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()
