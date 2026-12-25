import argparse
import json
from pathlib import Path
import re
import sys


def records(root, folders):
    directory = root / "metadata" / ("folders" if folders else "items")
    if directory.resolve() != directory:
        raise ValueError("Linked metadata directories are not supported")
    if folders and not directory.exists():
        return
    seen = set()
    for path in sorted(directory.glob("*.json")):
        if ".sync-conflict-" in path.name or path.is_symlink() or not path.is_file():
            continue
        try:
            record = json.loads(path.read_text(encoding="utf-8"))
            if not isinstance(record, dict) or not isinstance(record.get("name"), str):
                raise ValueError
            key = record.get("id")
            if not isinstance(key, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,80}", key):
                raise ValueError
            if not folders:
                if record.get("file") != path.stem or "\\" in path.stem:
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


def lookup(args):
    root = args.library.resolve(strict=True)
    if not (root / "metadata" / "items").is_dir():
        raise ValueError("Expected a library containing metadata/items")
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
        if args.tag and not any(tag.casefold() == args.tag.casefold() for tag in item.get("tags", [])):
            continue
        total += 1
        if total <= args.offset or len(results) >= args.limit:
            continue
        result = {"id": item["id"], "name": item["name"]}
        if args.folders:
            result.update(parent=item.get("parent"), record=path.name)
        else:
            source = root / "files" / path.stem
            available = source.is_file() and source.resolve() == source
            result.update(type=item.get("type"), rating=item.get("rating", 0), tags=item.get("tags", []),
                          file=path.stem if available else None)
        results.append(result)
    return {"total": total, "skipped": skipped, "results": results}


def main():
    parser = argparse.ArgumentParser(description="List a page of Second Media Brain records without writing any files.")
    parser.add_argument("library", type=Path)
    parser.add_argument("--folders", action="store_true", help="List folders instead of items")
    parser.add_argument("--id", help="Exact item or folder ID")
    parser.add_argument("--folder-id", help="Direct members of this folder")
    parser.add_argument("--tag", help="Exact tag, ignoring case")
    parser.add_argument("--limit", type=int, default=24)
    parser.add_argument("--offset", type=int, default=0)
    args = parser.parse_args()
    if args.folders and (args.folder_id or args.tag):
        parser.error("--folder-id and --tag apply only to items")
    if not 1 <= args.limit <= 100 or args.offset < 0:
        parser.error("use --limit 1..100 and --offset >= 0")
    try:
        print(json.dumps(lookup(args)))
    except (OSError, ValueError) as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()
