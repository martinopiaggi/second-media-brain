#!/usr/bin/env python3
"""Tie release files to the commit they are built from. Run from anywhere in the checkout; needs Git and no packages.

  python3 packaging/release.py identity [--release]   Print the version, build number, tag and commit, after checking
                                                      that every version in the source agrees. --release also needs a
                                                      commit on origin/main that is newer than every released build.
  python3 packaging/release.py archives               Write the extension, Agent Skill and Telegram inbox ZIPs.
  python3 packaging/release.py checksums FOLDER       Check that FOLDER holds exactly this commit's release files,
                                                      then write SHA256SUMS.txt.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import struct
import subprocess
import sys
import time
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
EXTENSION = "Second-Media-Brain-extension.zip"
SKILL = "Second-Media-Brain-skill.zip"
TELEGRAM = "Second-Media-Brain-telegram.zip"
TELEGRAM_FILES = {
    "README.md", "setup.py", "bot.py", "inbox.py", "importer.py", "tests/test_inbox.py",
    "services/second-media-brain-telegram.service", "services/second-media-brain-import.service",
}
# Each archive's folder in the source, and the folder its files get in the ZIP. Chrome loads the folder that holds
# manifest.json, so the extension has none; a skill is installed as a folder of its own name.
ARCHIVES = {
    EXTENSION: ("extension/", ""),
    SKILL: (".agents/skills/second-media-brain/", "second-media-brain/"),
    TELEGRAM: ("telegram/", "telegram/"),
}


def git(*args, root=ROOT, check=True):
    result = subprocess.run(["git", *args], cwd=root, capture_output=True)
    if check and result.returncode:
        sys.exit(f"git {' '.join(args)}: {result.stderr.decode().strip()}")
    return result


def git_text(*args, root=ROOT):
    return git(*args, root=root).stdout.decode().strip()


def identity(root=ROOT):
    """The version, build number, tag and commit of the checkout."""
    version = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        sys.exit(f"Cargo.toml: the installers need a plain major.minor.patch version, not {version}")
    locked = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    found = {"Cargo.lock": next(p["version"] for p in locked if p["name"] == "second-media-brain")}
    pkgbuild = (root / "packaging/arch/PKGBUILD").read_text(encoding="utf-8")
    found["packaging/arch/PKGBUILD"] = re.search(r"^pkgver=(.+)$", pkgbuild, re.M)[1]
    for path, other in found.items():
        if other != version:
            sys.exit(f"{path} says version {other}, but Cargo.toml says {version}")
    build = os.environ.get("BUILD_NUMBER")
    if not build:
        if git_text("rev-parse", "--is-shallow-repository", root=root) != "false":
            sys.exit("The build number is the commit count: fetch the full Git history or set BUILD_NUMBER.")
        build = git_text("rev-list", "--count", "HEAD", root=root)
    if not re.fullmatch(r"[1-9]\d*", build) or int(build) > 65535:
        sys.exit(f"the build number must be 1 to 65535, not {build}")
    commit = git_text("rev-parse", "HEAD", root=root)
    return {"version": version, "build": build, "tag": f"v{version}-build.{build}", "commit": commit}


def check_release(ident, root=ROOT):
    """Released binaries come from the public default branch, and installers only accept a higher version."""
    if git("merge-base", "--is-ancestor", "HEAD", "origin/main", root=root, check=False).returncode:
        sys.exit("This commit is not on origin/main: push it there first, so the released source matches the binaries.")

    def installer_version(tag):
        match = re.fullmatch(r"v(\d+)\.(\d+)\.\d+-build\.(\d+)", tag)
        return match and tuple(map(int, match.groups()))

    for tag in git_text("tag", "--list", "v*", root=root).split():
        if not installer_version(tag) or git_text("rev-parse", f"{tag}^{{commit}}", root=root) == ident["commit"]:
            continue
        if installer_version(tag) >= installer_version(ident["tag"]):
            sys.exit(f"{ident['tag']} would not upgrade the released {tag}")


def archive_files(name, root=ROOT):
    """The archive's files as committed: {name in the ZIP: (mode, contents)}."""
    source, folder = ARCHIVES[name]
    files = {folder + "LICENSE": (0o100644, git("cat-file", "blob", "HEAD:LICENSE", root=root).stdout)}
    for entry in git("ls-tree", "-r", "-z", "HEAD", "--", source, root=root).stdout.decode().split("\0"):
        if entry:
            mode, _, blob, path = re.split(r"[ \t]", entry, maxsplit=3)
            relative = path.removeprefix(source)
            if name == TELEGRAM:
                if relative == ".gitignore":
                    continue
                if relative not in TELEGRAM_FILES or mode not in ("100644", "100755"):
                    sys.exit("Unexpected Telegram file or link: review the committed files before distribution.")
            contents = git("cat-file", "blob", blob, root=root).stdout
            files[folder + relative] = (int(mode, 8), contents)
    if name == TELEGRAM and not all(folder + path in files for path in TELEGRAM_FILES):
        sys.exit("Telegram inbox is missing required files")
    return files


def check_extension(files):
    """Chrome refuses a folder whose manifest names a missing file."""
    manifest = json.loads(files["manifest.json"][1])
    named = [manifest["background"]["service_worker"], manifest["options_page"]]
    named += [*manifest["icons"].values(), *manifest["action"]["default_icon"].values()]
    named += [script for group in manifest["content_scripts"] for script in group["js"]]
    missing = [path for path in named if path not in files]
    if missing:
        sys.exit(f"extension/manifest.json names missing files: {', '.join(missing)}")


def check_archive(path, root=ROOT):
    """Compare a ZIP with the commit, file by file."""
    expected = {name: contents for name, (_, contents) in archive_files(path.name, root).items()}
    with zipfile.ZipFile(path) as archive:
        if sorted(archive.namelist()) != sorted(expected):
            sys.exit(f"{path.name} doesn't hold the committed files")
        for name, contents in expected.items():
            if archive.read(name) != contents:
                sys.exit(f"{path.name}: {name} differs from the commit")


def write_archives(folder, root=ROOT):
    folder.mkdir(parents=True, exist_ok=True)
    date = time.gmtime(int(git_text("show", "-s", "--format=%ct", "HEAD", root=root)))[:6]
    for name in ARCHIVES:
        files = archive_files(name, root)
        if name == EXTENSION:
            check_extension(files)
        elif name == SKILL and "second-media-brain/SKILL.md" not in files:
            sys.exit("the skill has no SKILL.md")
        with zipfile.ZipFile(folder / name, "w", zipfile.ZIP_DEFLATED) as archive:
            for path, (mode, contents) in files.items():
                info = zipfile.ZipInfo(path, date)
                info.compress_type = zipfile.ZIP_DEFLATED
                info.external_attr = mode << 16
                archive.writestr(info, contents)
        check_archive(folder / name, root)
        print(f"{folder / name}: {len(files)} files")


def exe_version(data):
    """The FILEVERSION in a Windows executable's fixed version block."""
    start = data.find(struct.pack("<II", 0xFEEF04BD, 0x00010000))
    if start < 0:
        return None
    high, low = struct.unpack_from("<II", data, start + 8)
    return f"{high >> 16}.{high & 0xFFFF}.{low >> 16}.{low & 0xFFFF}"


def write_checksums(folder, ident, root=ROOT):
    version, build = ident["version"], ident["build"]
    macos = "Second-Media-Brain-macOS-universal.zip"
    portable = [f"Second-Media-Brain-{arch}-portable.zip" for arch in ("x64", "arm64")]
    expected = {"Second-Media-Brain-x64.msi", "Second-Media-Brain-arm64.msi", *portable, macos, *ARCHIVES,
                f"second-media-brain-{version}-{build}-x86_64.pkg.tar.zst"}
    present = {path.name for path in folder.iterdir()} - {"SHA256SUMS.txt"}
    if present != expected:
        sys.exit(f"missing: {sorted(expected - present)}, unexpected: {sorted(present - expected)}")
    for name in portable:
        with zipfile.ZipFile(folder / name) as archive:
            found = exe_version(archive.read("second-media-brain.exe"))
        if found != f"{version}.{build}":
            sys.exit(f"{name} holds {found}, not {version}.{build}")
    with zipfile.ZipFile(folder / macos) as archive:
        plist = plistlib.loads(archive.read("Second Media Brain.app/Contents/Info.plist"))
    found = plist["CFBundleShortVersionString"], plist["CFBundleVersion"]
    if found != (version, build):
        sys.exit(f"{macos} holds {' build '.join(found)}, not {version} build {build}")
    for name in ARCHIVES:
        check_archive(folder / name, root)
    sums = [f"{hashlib.sha256((folder / name).read_bytes()).hexdigest()}  {name}\n" for name in sorted(expected)]
    (folder / "SHA256SUMS.txt").write_text("".join(sums), encoding="utf-8", newline="\n")
    print("".join(sums), end="")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("identity").add_argument("--release", action="store_true")
    commands.add_parser("archives")
    commands.add_parser("checksums").add_argument("folder", type=Path)
    args = parser.parse_args()
    if args.command == "identity":
        ident = identity()
        if args.release:
            check_release(ident)
        print("".join(f"{key}={value}\n" for key, value in ident.items()), end="")
    elif args.command == "archives":
        write_archives(ROOT / "target/installer")
    else:
        write_checksums(args.folder, identity())


if __name__ == "__main__":
    main()
