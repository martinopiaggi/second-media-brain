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
        data = {"id": name, "file": name + ".jpg", "name": name, "type": "image", **fields}
        (self.items / (name + ".jpg.json")).write_text(json.dumps(data), encoding="utf-8")

    def run_helper(self, *args, success=True):
        result = subprocess.run([sys.executable, "-I", SCRIPT, self.root, *args], capture_output=True, text=True)
        if success:
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        return result.stderr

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
        self.record("a.sync-conflict-copy", id="a")
        (self.items / "partial.json").write_text("{")
        page = self.run_helper()
        self.assertEqual((page["total"], page["skipped"]), (1, 2))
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

    def test_folder_record_and_bounds(self):
        folders = self.root / "metadata/folders"
        folders.mkdir()
        (folders / "Light (2).json").write_text(json.dumps({"id": "x", "name": "Light"}))
        page = self.run_helper("--folders", "--id", "x")
        self.assertEqual(page["results"][0]["record"], "Light (2).json")
        self.run_helper("--limit", "101", success=False)


if __name__ == "__main__":
    unittest.main()
