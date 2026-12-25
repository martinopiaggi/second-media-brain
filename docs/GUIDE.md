# Desktop guide

[Installation](#installation) · [Libraries](#libraries) · [Gallery](#gallery) · [Visual review](#visual-review) · [Boards](#boards) · [Settings](#settings)

## Installation

Use Rust 1.95 or later. Run `cargo run --release --locked` from the repository root to start the app. Press **?** to search keyboard and mouse shortcuts.

### Linux

The app supports X11 and Wayland. Install `pkg-config` and the libmpv development package before building to enable video playback. Install FFmpeg for video thumbnails. On Arch Linux x86-64 install the release package with `sudo pacman -U ./second-media-brain-*.pkg.tar.zst`. To package locally run `bash packaging/build-arch.sh` as a regular user with `base-devel`, Rust and the dependencies in `packaging/arch/PKGBUILD`.

### macOS

Use **Command** for **Ctrl** and **Option** for **Alt** throughout this guide. **Command+W** closes the active window and **Command+Q** quits.

To build a universal app for Intel and Apple silicon on macOS 13 or later, install the Xcode Command Line Tools and run:

```sh
rustup target add x86_64-apple-darwin aarch64-apple-darwin
./packaging/build-macos.sh
```

Unzip the archive in `target/installer/` and drag **Second Media Brain.app** into Applications. The build is ad-hoc signed, not notarized. Playback uses AVFoundation.

### Windows

Build the x64 installer (or pass `-Arch arm64` after the script name) with the .NET SDK and the Visual Studio C++ build tools:

```powershell
powershell -File packaging/build-installer.ps1
```

Open the MSI in `target\installer\` or extract the portable zip beside it. Both include `smb.exe`. Install the matching Rust target (`rustup target add aarch64-pc-windows-msvc` for ARM64) and Visual Studio C++ tools for that architecture before building. It installs for the current user and adds a Start menu shortcut. Uninstalling leaves your library and preferences in place. Playback uses Windows Media Engine.

## Libraries

Choose **New library** and select an empty folder, or open a library that already contains `metadata/items/`. You can also pass its path at launch:

```sh
cargo run --release --locked -- "/path/to/library"
cargo run --release --locked -- "/path/to/library" --check
```

The second command checks the catalogue without opening a window. With no path, the app uses `SECOND_MEDIA_BRAIN_LIBRARY`, then the last library you opened.

A file named `Dune.jpg` lives at `files/Dune.jpg`. Its title, tags, rating and notes live in `metadata/items/Dune.jpg.json`. Changing the title leaves the original filename intact. Importing the same name and contents twice keeps one copy. Different contents get a suffix such as `Dune (2).jpg`. See [Library format](FORMAT.md) for the full layout.

### External edits

While a library is open, the app watches `metadata/` for changes to items, folders, open layouts and appearance. It keeps your filters and surviving selections. Changes wait while you edit a name or note. On network drives or if file notifications fail, use **Second Media Brain → Reload metadata** (**Ctrl+R**). A failed read leaves the last good view in place. Correct the file named in the error and reload.

Tag and folder membership edits apply additions and removals to the latest record. If the same title, note, folder name or layout changed elsewhere, the disk version wins and the app saves a `.sync-conflict-` copy of your draft beside the record for manual review. Stale ratings and trash changes are rejected. This isn't a multi-writer database: avoid simultaneous writes to the same record and close the app for bulk rewrites. See [Library format](FORMAT.md).

## Gallery

- **Import:** drop files into the gallery or press **Ctrl+O**. **Ctrl+V** accepts copied files, images, direct media links and X posts. The [browser extension](../extension/README.md) saves media into the open library.
- **Organize:** drag items onto a folder or tag. Drag a folder onto another to nest it, or onto **Folders** to move it to the top level. Double-click a folder to rename it.
- **Select:** use **Ctrl+click** to toggle items, **Shift+click** for a range, or drag a box. **I** toggles the inspector. Edit multiple items together, assign **1–5** stars or press **0** to clear ratings.
- **Search:** press **/** and type a name, note or tag. Use `#tag` to match tags only. **Alt+R** toggles regular expressions. For example, `^sketch [0-9]+\.(jpg|png)$` matches numbered sketches.
- **Colour:** choose a swatch in **Filter**, enter a value such as `#1e88e5`, or click a colour in the inspector. **Alt+click** copies its code.
- **Layout:** choose Grid, Justified or Waterfall. Waterfall can give higher-rated images more space. Adjust the strength in **Settings → On this device**. Zoom with **Ctrl+scroll**, a pinch or **+** and **−**. **Ctrl+0** resets the tile size.
- **Preview:** press **Space** or double-click. Use the arrows to step through items, drag to pan, scroll to zoom and press **F** to fit. For video, **K** toggles playback and **M** toggles sound.
- **Trash:** **Delete** moves selected items to Trash. From Trash, restore them or delete them permanently.

## Visual review

1. Select images, GIFs or videos in the gallery or on a docked board. **Ctrl+E** exports those items, or just the current item in preview. You can also right-click the selection and choose **Export contact sheets…**.
2. Choose a destination **outside the library**. The app creates a fresh `Selection-…` folder there and reveals it when done. Nothing is uploaded. You can delete this folder without affecting the library.
3. Review the numbered JPEG sheets and `manifest.json` before sharing. They include thumbnails, titles (which may be filenames), tags, ratings, types and stable IDs, not original files, notes, URLs, library paths or search text. A board export includes the layout mode and selected rectangles, even on a temporary board. Video and GIF previews are single frames. A cross means no preview was available.

**Agent Skill.** Pi discovers [`.agents/skills/second-media-brain/`](../.agents/skills/second-media-brain/) in this project. Use `/reload` in an existing session. For another compatible client or project, copy the **whole** skill directory into its skills folder. The optional library helper requires Python 3.9+ and no packages. The Skill provides instructions, not a filesystem sandbox. To limit access, grant the agent only the export folder, not the library. Hosted models may receive any media you give them.

- **Review:** `/skill:second-media-brain Compare the lighting in /path/to/Selection-abc123. Cite the printed numbers and suggest tags.`
- **Save:** `/skill:second-media-brain Inspect unclassified images in the Lighting folder of /path/to/library. Save searchable captions and subjects without changing my notes or tags.`

### Review and undo changes

The app does not generate captions or send anything to a model. A person or a vision agent can prepare a [changes file](FORMAT.md#changes-version-1). Choose **Second Media Brain → Review changes…** to see a random sample with before/after values, page through all edits or reshuffle. Discard closes the preview without modifying the proposal or library. Check warnings before applying: repeated, very short or generic captions and a large number of new terms are heuristics, not proof of quality. **Undo last batch…** previews a reversal, including for CLI edits.

### Headless workflow

Build with `cargo build --locked --release --bin smb`. Use the resulting `target/release/smb` (Windows: `smb.exe`; macOS bundle: `Contents/MacOS/smb`). Run from the library root or put `--library PATH` before the command. An explicit path takes priority over `SECOND_MEDIA_BRAIN_LIBRARY`, then the working directory. Close other writers and back up metadata before bulk edits.

```sh
smb init-guides
smb audit
smb review --unclassified --folder Lighting --since 7d --limit 64 --out /private/output
smb apply changes.json --dry-run
smb apply changes.json
smb undo --dry-run
```

New libraries include `AGENTS.md` and `FORMAT.md`. `init-guides` installs missing guides without overwriting existing ones. Review selects active images newest first; `--folder` matches one exact folder name, `--folder-id` resolves ambiguity and `--since` uses import time (days, UTC date or ISO timestamp). Use `--offset` to page a fixed selection, not a shrinking queue. The output parent must exist outside the library. The manifest contains filenames; keep it private.

`--unclassified` means missing or blank [caption field](FORMAT.md#custom-fields-and-vocabulary), not empty notes. Add `--skip-noted` to exclude images already annotated in personal notes. To move a former notes/tags batch into fields, use `smb separate ORIGINAL.json --dry-run` with that exact changes file. It refuses mismatches and occupied destinations. Nothing migrates automatically.

`smb audit` shows term counts and suggests aliases. Review these yourself, add only the mappings you want to `metadata/vocabulary.json`, then preview `smb normalize --dry-run`. This includes personal tags. For apply, separate, normalize and undo, remove `--dry-run` to save. Warnings require explicit `--allow-warnings`. Repeat the preview to verify. Use `smb undo BATCH-ID` for a specific batch or `smb undo` for the latest outstanding batch. These operations are atomic per file, not across the whole library. See [the skill](../.agents/skills/second-media-brain/references/library.md#save-a-batch) for the review process.

## Boards

Open a folder and press **B** to work on its saved board. Select two or more items first to create a temporary board instead. **Grid** and **Waterfall** arrange the images automatically. Moving or resizing an image switches to **Free** without moving the others.

| Action | Controls |
| --- | --- |
| Move or resize | **V**, then drag an image or its lower-right corner. Hold **Shift** to keep its proportions. |
| Select a region | Drag empty space, or press **M** to start a marquee over an image. |
| Pan or zoom | Right-drag or middle-drag to pan. Scroll to zoom at the pointer. |
| Frame the selection, fit all, or zoom to 100% | **F**, **Home**, **Ctrl+0** |
| Snap to the grid | **G** toggles snapping. **Alt+drag** bypasses it. |
| Nudge | Arrow keys move one unit. **Shift+arrows** move ten. |
| Cancel, undo or redo | **Esc**, **Ctrl+Z**, **Ctrl+Shift+Z** |

### Floating boards

Press **Shift+B** or choose **Float**. Drag the toolbar to move the window and its edges to resize it. **[** and **]** adjust the background opacity without fading the images. Drop or paste media onto a floating folder board to add it to that folder.

**T** pins the board above other windows where supported. On Wayland without layer shell, use the desktop’s window menu. **Ctrl+Shift+T** passes clicks through to the app underneath. Press it again in the gallery to restore interaction. **Dock** brings the board back into the gallery.

## Settings

The library stores the theme, accent, corners and OLED setting. Sidebar blur, board motion, tile sizing and floating window position are local to each device.

| Platform | Preferences and extension token | Thumbnail cache |
| --- | --- | --- |
| Linux | `~/.local/share/Second Media Brain/` | `~/.cache/Second Media Brain/thumbs/` |
| macOS | `~/Library/Application Support/Second Media Brain/` | `~/Library/Caches/Second Media Brain/thumbs/` |
| Windows | `%LOCALAPPDATA%\Second Media Brain\` | `%LOCALAPPDATA%\Second Media Brain\thumbs\` |

Linux respects `XDG_DATA_HOME` and `XDG_CACHE_HOME`. The app rebuilds thumbnails from the originals. Keep `extension-token` private.
