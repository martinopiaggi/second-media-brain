import os
from pathlib import Path
import plistlib
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zipfile

import release

PACKAGING = Path(__file__).resolve().parent


class Repository(unittest.TestCase):
    """A small repository with what release.py reads, so tests can commit, tag and break it."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "source"
        environment = {name: value for name, value in os.environ.items()
                       if not name.startswith(("GIT_", "MACOS_")) and name != "BUILD_NUMBER"}
        environment |= {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1",
                        "GIT_AUTHOR_NAME": "a", "GIT_AUTHOR_EMAIL": "a@example.com",
                        "GIT_COMMITTER_NAME": "a", "GIT_COMMITTER_EMAIL": "a@example.com"}
        patch = mock.patch.dict(os.environ, environment, clear=True)
        patch.start()
        self.addCleanup(patch.stop)
        for path in ("LICENSE", "Cargo.toml", "Cargo.lock", "packaging/arch/PKGBUILD"):
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(release.ROOT / path, self.root / path)
        for path in ("extension", ".agents"):
            shutil.copytree(release.ROOT / path, self.root / path, ignore=shutil.ignore_patterns("__pycache__"))
        for name in release.TELEGRAM_FILES | {".gitignore"}:
            path = Path("telegram") / name
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(release.ROOT / path, self.root / path)
        self.git("init", "--quiet", "--initial-branch=main")
        self.commit()
        self.version = release.identity(self.root)["version"]

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

    def commit(self):
        self.git("add", "--all")
        self.git("commit", "--quiet", "--allow-empty", "-m", "change")

    def publish(self):
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def replace(self, path, old, new):
        text = (self.root / path).read_text(encoding="utf-8")
        self.assertIn(old, text)
        (self.root / path).write_text(text.replace(old, new), encoding="utf-8")


class Identity(Repository):
    def test_the_build_number_is_the_commit_count(self):
        self.assertEqual(release.identity(self.root)["build"], "1")
        self.commit()
        self.assertEqual(release.identity(self.root)["tag"], f"v{self.version}-build.2")

    def test_a_shallow_clone_needs_an_explicit_build_number(self):
        self.commit()
        clone = self.root.parent / "shallow"
        self.git("clone", "--quiet", "--depth=1", self.root.as_uri(), str(clone))
        with self.assertRaisesRegex(SystemExit, "full Git history"):
            release.identity(clone)
        with mock.patch.dict(os.environ, BUILD_NUMBER="70"):
            self.assertEqual(release.identity(clone)["build"], "70")

    def test_a_build_number_must_fit_an_installer_version_field(self):
        for number in ("0", "65536", "1.2", "07"):
            with mock.patch.dict(os.environ, BUILD_NUMBER=number), self.assertRaisesRegex(SystemExit, "1 to 65535"):
                release.identity(self.root)

    def test_every_version_in_the_source_must_agree(self):
        self.replace("packaging/arch/PKGBUILD", f"pkgver={self.version}", "pkgver=9.9.9")
        with self.assertRaisesRegex(SystemExit, "PKGBUILD says version 9.9.9"):
            release.identity(self.root)

    def test_a_release_comes_from_main(self):
        self.publish()
        release.check_release(release.identity(self.root), self.root)
        self.commit()
        with self.assertRaisesRegex(SystemExit, "origin/main"):
            release.check_release(release.identity(self.root), self.root)

    def test_a_release_upgrades_every_earlier_one(self):
        self.publish()
        ident = release.identity(self.root)
        self.git("tag", ident["tag"])
        release.check_release(ident, self.root)
        self.commit()
        self.publish()
        ident = release.identity(self.root)
        release.check_release(ident, self.root)
        # The same build number on another commit, and a later patch version: an MSI version has no patch.
        major, minor, patch = self.version.split(".")
        for tag in (ident["tag"], f"v{major}.{minor}.{int(patch) + 1}-build.2"):
            self.git("tag", tag, "HEAD~1")
            with self.assertRaisesRegex(SystemExit, "would not upgrade"):
                release.check_release(ident, self.root)
            self.git("tag", "--delete", tag)


class Archives(Repository):
    def setUp(self):
        super().setUp()
        self.output = self.root.parent / "output"
        printed = mock.patch("builtins.print")
        printed.start()
        self.addCleanup(printed.stop)

    def test_archives_hold_the_committed_files_and_nothing_else(self):
        (self.root / "extension/untracked.js").touch()
        (self.root / "telegram/config.json").write_text("private")
        self.replace("extension/manifest.json", "{", "{ ")
        release.write_archives(self.output, self.root)
        with zipfile.ZipFile(self.output / release.EXTENSION) as archive:
            self.assertEqual(archive.read("LICENSE"), (self.root / "LICENSE").read_bytes())
            self.assertIn("manifest.json", archive.namelist())
            self.assertNotIn("untracked.js", archive.namelist())
            self.assertFalse(archive.read("manifest.json").startswith(b"{ "))
        with zipfile.ZipFile(self.output / release.SKILL) as archive:
            self.assertEqual(archive.read("second-media-brain/LICENSE"), (self.root / "LICENSE").read_bytes())
            self.assertIn("second-media-brain/SKILL.md", archive.namelist())
            self.assertIn("second-media-brain/scripts/catalog.py", archive.namelist())

        with zipfile.ZipFile(self.output / release.TELEGRAM) as archive:
            self.assertEqual(archive.read("telegram/LICENSE"), (self.root / "LICENSE").read_bytes())
            self.assertIn("telegram/bot.py", archive.namelist())
            self.assertIn("telegram/importer.py", archive.namelist())
            self.assertNotIn("telegram/config.json", archive.namelist())
            self.assertNotIn("telegram/.gitignore", archive.namelist())

    def test_telegram_does_not_package_unexpected_tracked_files(self):
        (self.root / "telegram/config.json").write_text("private")
        self.git("add", "-f", "telegram/config.json")
        self.commit()
        with self.assertRaisesRegex(SystemExit, "Unexpected Telegram"):
            release.write_archives(self.output, self.root)
        self.assertFalse((self.output / release.TELEGRAM).exists())

    def test_telegram_requires_all_scripts(self):
        (self.root / "telegram/setup.py").unlink()
        self.commit()
        with self.assertRaisesRegex(SystemExit, "Telegram inbox is missing"):
            release.write_archives(self.output, self.root)

    def test_an_archive_from_another_commit_is_refused(self):
        release.write_archives(self.output, self.root)
        self.replace("extension/style.css", "{", "{ ")
        self.commit()
        with self.assertRaisesRegex(SystemExit, "style.css differs"):
            release.check_archive(self.output / release.EXTENSION, self.root)

    def test_the_manifest_must_name_files_that_exist(self):
        (self.root / "extension/icons/icon48.png").unlink()
        self.commit()
        with self.assertRaisesRegex(SystemExit, "icon48.png"):
            release.write_archives(self.output, self.root)

    def write_release(self, ident, build):
        release.write_archives(self.output, self.root)
        for name in ("Second-Media-Brain-x64.msi", "Second-Media-Brain-arm64.msi",
                     f"second-media-brain-{ident['version']}-{ident['build']}-x86_64.pkg.tar.zst"):
            (self.output / name).write_bytes(b"package")
        major, minor, patch = map(int, ident["version"].split("."))
        version = struct.pack("<4I", 0xFEEF04BD, 0x00010000, major << 16 | minor, patch << 16 | int(build))
        for arch in ("x64", "arm64"):
            with zipfile.ZipFile(self.output / f"Second-Media-Brain-{arch}-portable.zip", "w") as archive:
                archive.writestr("second-media-brain.exe", b"MZ" + version)
        plist = {"CFBundleShortVersionString": ident["version"], "CFBundleVersion": ident["build"]}
        with zipfile.ZipFile(self.output / "Second-Media-Brain-macOS-universal.zip", "w") as archive:
            archive.writestr("Second Media Brain.app/Contents/Info.plist", plistlib.dumps(plist))

    def test_checksums_cover_the_complete_release(self):
        ident = release.identity(self.root)
        self.write_release(ident, ident["build"])
        release.write_checksums(self.output, ident, self.root)
        lines = (self.output / "SHA256SUMS.txt").read_text().splitlines()
        self.assertEqual(len(lines), 9)
        self.assertTrue(any(line.endswith(release.TELEGRAM) for line in lines))
        release.write_checksums(self.output, ident, self.root)
        (self.output / "Second-Media-Brain-arm64.msi").unlink()
        with self.assertRaisesRegex(SystemExit, "missing: .*arm64.msi"):
            release.write_checksums(self.output, ident, self.root)

    def test_an_executable_from_another_build_is_refused(self):
        ident = release.identity(self.root)
        other_build = str(int(ident["build"]) + 1)
        self.write_release(ident, other_build)
        with self.assertRaisesRegex(SystemExit, rf"x64-portable.zip holds .*\.{other_build}, not"):
            release.write_checksums(self.output, ident, self.root)


@unittest.skipIf(sys.platform == "win32", "needs a Unix shell")
class MacSigning(unittest.TestCase):
    """build-macos.sh with stand-ins for Apple's tools and Cargo, which record how they are called."""

    TOOL = """#!/bin/bash
echo "$(basename "$0") $*" >> "$CALLS"
case "$(basename "$0") $1" in
    'cargo pkgid') echo 'path+file:///source#second-media-brain@0.1.0' ;;
    'ditto -c') touch "${@: -1}" ;;
    'xcrun stapler') exit "${STAPLER_STATUS:-0}" ;;
esac
"""

    def build(self, **settings):
        with tempfile.TemporaryDirectory() as temp:
            temp = Path(temp)
            (temp / "target").mkdir()
            (temp / "target/NOTICE.txt").write_text("Third-party notices")
            (temp / "bin").mkdir()
            for tool in ("cargo", "lipo", "sips", "iconutil", "plutil", "codesign", "ditto", "xcrun", "spctl",
                         "shasum"):
                (temp / "bin" / tool).write_text(self.TOOL)
                (temp / "bin" / tool).chmod(0o755)
            environment = {"PATH": f"{temp}/bin:{os.environ['PATH']}", "CALLS": f"{temp}/calls", "BUILD_NUMBER": "60",
                           "CARGO_TARGET_DIR": f"{temp}/target", **settings}
            result = subprocess.run(["bash", PACKAGING / "build-macos.sh"], env=environment, capture_output=True,
                                    text=True)
            calls = temp / "calls"
            built = (temp / "target/installer/Second-Media-Brain-macOS-universal.zip").exists()
            return result, calls.read_text() if calls.exists() else "", built

    IDENTITY = "Developer ID Application: Someone (TEAM)"
    NOTARY = {"MACOS_NOTARY_KEY": "/key.p8", "MACOS_NOTARY_KEY_ID": "KEY", "MACOS_NOTARY_ISSUER": "ISSUER"}

    def test_the_default_is_ad_hoc(self):
        result, calls, built = self.build()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(built)
        self.assertIn("codesign --force --sign - ", calls)
        self.assertNotIn("xcrun", calls)

    def test_an_identity_signs_with_the_hardened_runtime(self):
        result, calls, _ = self.build(MACOS_SIGN_IDENTITY=self.IDENTITY)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"codesign --force --options runtime --timestamp --sign {self.IDENTITY} ", calls)
        self.assertNotIn("xcrun", calls)

    def test_a_notarized_app_is_stapled_before_it_is_archived(self):
        result, calls, built = self.build(MACOS_SIGN_IDENTITY=self.IDENTITY, **self.NOTARY)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(built)
        order = [calls.index(call) for call in ("codesign --force", "xcrun notarytool submit", "xcrun stapler staple",
                                                "spctl --assess", "Second-Media-Brain-macOS-universal.zip")]
        self.assertEqual(order, sorted(order))

    def test_an_app_apple_rejected_is_not_archived(self):
        result, _, built = self.build(MACOS_SIGN_IDENTITY=self.IDENTITY, STAPLER_STATUS="65", **self.NOTARY)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(built)

    def test_incomplete_notary_settings_stop_before_building(self):
        complete = {"MACOS_SIGN_IDENTITY": self.IDENTITY, **self.NOTARY}
        for missing in complete:
            result, calls, _ = self.build(**{name: value for name, value in complete.items() if name != missing})
            self.assertNotEqual(result.returncode, 0, missing)
            self.assertEqual(calls, "", missing)


if __name__ == "__main__":
    unittest.main()
