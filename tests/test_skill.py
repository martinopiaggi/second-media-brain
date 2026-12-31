import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / ".agents/skills/second-media-brain/scripts/catalog.py"


class LibrarySkill(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.items = self.root / "metadata/items"
        self.items.mkdir(parents=True)
        (self.root / "files").mkdir()

    def record(self, name, **fields):
        date = "2021-01-01T00:00:00.000Z"
        data = {"id": name, "file": name + ".jpg", "name": name, "type": "image",
                "created": date, "updated": date, **fields}
        (self.items / (name + ".jpg.json")).write_text(json.dumps(data), encoding="utf-8")

    def run_helper(self, *args, success=True):
        result = subprocess.run([sys.executable, "-I", SCRIPT, self.root, *args], capture_output=True, text=True)
        if success:
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        return result.stderr

    def test_minimal_record_keeps_its_added_date_and_uses_the_sidecar_filename(self):
        record = {"id": "a", "created": "2022-01-01T00:00:00.000Z", "updated": "2022-01-01T00:00:00.000Z"}
        path = self.items / "Frame.2.JPG.json"
        path.write_text(json.dumps(record))
        (self.root / "files/Frame.2.JPG").touch()
        entry = self.run_helper()["results"][0]
        self.assertEqual((entry["file"], entry["name"], entry["type"]), ("Frame.2.JPG", "Frame.2", "image"))
        wrong = self.changes({"id": "a", "file": "other.jpg", "notes": "wrong"})
        self.run_helper(*wrong, "--apply", success=False)
        self.assertEqual(json.loads(path.read_bytes()), record)
        args = self.changes({"id": "a", "file": entry["file"], "notes": "New note"})
        self.assertEqual(self.run_helper(*args, "--apply")["written"], 1)
        saved = json.loads(path.read_bytes())
        self.assertNotEqual(saved["updated"], record["updated"])
        self.assertEqual(saved, dict(record, updated=saved["updated"], notes="New note"))

    def test_scoped_read_only_page(self):
        self.record("A", tags=["Light"], folders=["x"])
        self.record("B", tags=["LIGHT"], folders=["x"], notes="private", url="private", extra="private")
        self.record("C", tags=["Light"], folders=["y"])
        self.record("D", tags=["Light"], folders=["x"], trashed="2026-04-04T00:00:00.000Z")
        (self.root / "files/B.jpg").write_bytes(b"not decoded")
        before = {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()}
        page = self.run_helper("--tag", "light", "--folder-id", "x", "--limit", "1", "--offset", "1")
        self.assertEqual(page["total"], 2)
        self.assertEqual(page["results"], [{"id": "B", "name": "B", "type": "image", "tags": ["LIGHT"], "rating": 0, "file": "B.jpg"}])
        self.assertEqual(before, {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()})

    def test_malformed_missing_conflicts_and_duplicates(self):
        self.record("a")
        self.record("escape", file="../secret")
        self.record("no_date", created=None)
        self.record("a.sync-conflict-copy", id="a")
        (self.items / "partial.json").write_text("{")
        page = self.run_helper()
        self.assertEqual((page["total"], page["skipped"]), (1, 3))
        self.assertIsNone(page["results"][0]["file"])
        self.record("other", id="a")
        self.assertIn("Duplicate ID", self.run_helper(success=False))

    def test_links_do_not_expand_scope(self):
        self.record("outside")
        source = self.root / "files/outside.jpg"
        try:
            source.symlink_to(self.items / "outside.jpg.json")
            (self.items / "alias.jpg.json").symlink_to(self.items / "outside.jpg.json")
        except OSError as error:
            self.skipTest(str(error))
        page = self.run_helper()
        self.assertEqual((page["total"], page["skipped"]), (1, 0))
        self.assertIsNone(page["results"][0]["file"])

    def changes(self, *rows):
        path = self.root / "changes.json"
        path.write_text(json.dumps({"version": 1, "items": rows}), encoding="utf-8")
        return ["--changes", path]

    def test_changes_template_previews_without_writing(self):
        template = SCRIPT.parents[1] / "references/changes.json"
        self.record("Frame", id="frame_01")
        path = self.items / "Frame.jpg.json"
        (self.root / "files/Frame.jpg").touch()
        before = path.read_bytes()
        result = self.run_helper("--changes", template)
        self.assertEqual(result, {"matched": 1, "changes": 1, "written": 0})
        self.assertEqual(path.read_bytes(), before)

    def test_preview_apply_and_repeat(self):
        self.record("A", rating=4, folders=["x"], tags=["Light"], description="source", extra={"x": 1})
        source = self.root / "files/A.jpg"
        source.write_bytes(b"original")
        path = self.items / "A.jpg.json"
        before = path.read_bytes()
        args = self.changes({"number": 1, "id": "A", "file": "A.jpg", "notes": "Café at dusk.",
                             "tags": ["light", " café ", "CAFÉ"]})
        self.assertEqual(self.run_helper(*args), {"matched": 1, "changes": 1, "written": 0})
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual(self.run_helper(*args, "--apply")["written"], 1)
        saved = path.read_bytes()
        result = json.loads(saved)
        self.assertRegex(result["updated"], r"T\d\d:\d\d:\d\d\.\d{3}Z$")
        original = json.loads(before)
        self.assertNotEqual(result["updated"], original["updated"])
        self.assertEqual(result, dict(original, updated=result["updated"], notes="Café at dusk.", tags=["Light", "café"]))
        self.assertEqual(self.run_helper(*args, "--apply")["written"], 0)
        self.assertEqual(path.read_bytes(), saved)
        self.assertEqual(source.read_bytes(), b"original")
        self.assertEqual(list(self.items.iterdir()), [path])

    def test_unicode_tag_lookup_and_additions_share_one_identity(self):
        long_tag = "a" * 40 + "b"
        original = ["  CAFE\u0301\tNOIR ", "café noir", "Straße", long_tag]
        self.record("A", tags=original)
        self.record("B", tags=["café noir", "STRASSE"])
        (self.root / "files/A.jpg").touch()
        found = self.run_helper("--tag", "  Café\u00a0 noir  ")
        self.assertEqual(found["total"], 2)
        self.assertEqual(found["results"][0]["tags"], ["CAFÉ NOIR", "Straße", long_tag])
        self.assertEqual(self.run_helper("--tag", "café")["total"], 0)
        self.assertEqual(self.run_helper("--tag", "strasse")["total"], 1)
        self.assertEqual(self.run_helper("--tag", long_tag[:-1])["total"], 0)
        args = self.changes({"id": "A", "file": "A.jpg", "tags": [
            "café noir", "STRASSE", long_tag, "  E\u0301te\u0301\tbleu ", "ÉTÉ BLEU",
            "e\u0301" * 41, "É" * 42, "x" * 39 + " more",
        ]})
        self.assertEqual(self.run_helper(*args, "--apply")["written"], 1)
        saved = json.loads((self.items / "A.jpg.json").read_bytes())
        self.assertEqual(saved["tags"], original + ["STRASSE", "Été bleu", "é" * 40, "x" * 39])
        self.assertEqual(self.run_helper(*args)["changes"], 0)

    def test_nested_tags_round_trip_without_adding_parents_or_shortening_paths(self):
        self.record("A", tags=["Art / Ink"])
        (self.root / "files/A.jpg").touch()
        path = "Art/Ink/" + "a" * 50
        change = {"id": "A", "file": "A.jpg", "tags": ["#art/ink", path, "Art // Sky /"]}
        self.assertEqual(self.run_helper(*self.changes(change), "--apply")["written"], 1)
        item = self.run_helper("--tag", path)["results"][0]
        self.assertEqual(item["tags"], ["Art/Ink", path, "Art/Sky"])
        self.assertEqual(self.run_helper("--tag", "art")["total"], 0)
        self.run_helper(*self.changes(dict(change, tags=["x/" + "a" * 255])), "--apply", success=False)

    def test_batch_preflight_rejects_conflicts_before_writing(self):
        self.record("A")
        self.record("B", notes="private")
        self.record("C", trashed="2026-04-04T00:00:00.000Z")
        self.record("D")
        for name in ("A", "B", "C"):
            (self.root / "files" / (name + ".jpg")).touch()
        first = {"id": "A", "file": "A.jpg", "notes": "New note"}
        second = {"id": "B", "file": "B.jpg", "tags": ["daylight"]}
        before = {p: p.read_bytes() for p in self.items.iterdir()}
        for bad in (first, dict(second, notes="Different"), dict(second, file="../B.jpg"),
                    dict(second, rating=1), dict(second, tags=[None]), dict(second, id="C", file="C.jpg"),
                    dict(second, id="D", file="D.jpg"), dict(second, id="missing")):
            with self.subTest(bad=bad):
                self.run_helper(*self.changes(first, bad), "--apply", success=False)
        self.run_helper("--apply", success=False)
        self.run_helper(*self.changes(first), "--apply", "--limit", "1", success=False)
        self.assertEqual(before, {p: p.read_bytes() for p in self.items.iterdir()})
        self.assertEqual(self.run_helper(*self.changes(second), "--apply")["written"], 1)
        self.assertEqual(json.loads((self.items / "B.jpg.json").read_bytes())["notes"], "private")

    def test_edits_reject_links_and_duplicate_ids(self):
        self.record("A")
        source = self.root / "files/A.jpg"
        target = self.items / "A.jpg.json"
        before = target.read_bytes()
        args = self.changes({"id": "A", "file": "A.jpg", "tags": ["night"]})
        try:
            source.symlink_to(target)
        except OSError as error:
            self.skipTest(str(error))
        self.run_helper(*args, "--apply", success=False)
        source.unlink()
        source.touch()
        self.record("B", id="A")
        self.assertIn("Duplicate ID", self.run_helper(*args, "--apply", success=False))
        self.assertEqual(target.read_bytes(), before)

    def test_folder_record_and_bounds(self):
        folders = self.root / "metadata/folders"
        folders.mkdir()
        folder = {"id": "x", "name": "New label", "created": "2026-12-25T10:00:00.000Z"}
        (folders / "Light (2).json").write_text(json.dumps(folder))
        page = self.run_helper("--folders", "--id", "x")
        self.assertEqual(page["results"], [{"id": "x", "name": "New label", "parent": None, "record": "Light (2).json"}])
        self.run_helper("--limit", "101", success=False)

    def test_folder_requires_a_timestamp_with_a_timezone(self):
        folders = self.root / "metadata/folders"
        folders.mkdir()
        for name, fields in {
            "missing": {}, "null": {"created": None}, "bad": {"created": "not a date"},
            "naive": {"created": "2026-12-25T10:00:00"}, "offset": {"created": "2026-12-25T11:00:00+01:00"},
        }.items():
            (folders / (name + ".json")).write_text(json.dumps({"id": name, "name": name, **fields}))
        page = self.run_helper("--folders")
        self.assertEqual((page["total"], page["skipped"]), (1, 4))
        self.assertEqual(page["results"][0]["id"], "offset")


if __name__ == "__main__":
    unittest.main()
