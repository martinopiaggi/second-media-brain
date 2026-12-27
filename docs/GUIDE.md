# Desktop guide

[Installation](#installation) · [Libraries](#libraries) · [Gallery](#gallery) · [Visual review](#visual-review) · [Boards](#boards) · [Settings](#settings)

## Installation

Choose a [download](https://github.com/martinopiaggi/second-media-brain/releases) below, or use Rust 1.95 or later and run `cargo run --release --locked` from the repository root. Press **?** to search keyboard and mouse shortcuts. To build an installer rather than run the app, [generate the third-party notices](RELEASING.md#third-party-notices) before running a packaging script.

### Release builds

| System | File |
| --- | --- |
| Windows 10 or 11, Intel or AMD | `Second-Media-Brain-x64.msi` or `Second-Media-Brain-x64-portable.zip` |
| Windows 11, ARM64 | `Second-Media-Brain-arm64.msi` or `Second-Media-Brain-arm64-portable.zip` |
| macOS 13 or later, Intel or Apple silicon | `Second-Media-Brain-macOS-universal.zip` |
| Arch Linux, x86-64 | `second-media-brain-<version>-<build>-x86_64.pkg.tar.zst` |
| Chrome or Helium, beside the app | `Second-Media-Brain-extension.zip` |
| AI agents, optional | `Second-Media-Brain-skill.zip` |
| Telegram inbox, optional Linux companion | `Second-Media-Brain-telegram.zip` |

Each release is tagged `v<version>-build.<build>`. The build number is that commit's position in the history, so a higher one is newer. Close the app on all devices, back up the entire library, then upgrade all readers before resuming imports or sync. Build 55 cannot read Build 58’s compact records. Downgrading the app alone does not convert your library: keep the pre-upgrade backup. `SHA256SUMS.txt` lists the checksums. `sha256sum --check --ignore-missing SHA256SUMS.txt` checks the files beside it.

Extract the extension ZIP into a folder you will keep and choose that folder in **Load unpacked**. If your release has no extension ZIP, extract its source archive and choose the `extension/` folder. See [Connect](../extension/README.md#connect). Extract the skill ZIP into your agent’s skills folder.

### Telegram inbox

The [optional Telegram inbox](../telegram/README.md) runs separately from the desktop app. Extract the Telegram ZIP or use the repository's `telegram/` folder. Pair a dedicated bot, then run the receiver against an existing library on Linux. For offline delivery through a server, sync just the inbox and run the importer on one desktop.

Search for `#telegram` to see deliveries. Telegram bot chats are not end-to-end encrypted. Captions are off by default. Keep the bot configuration outside the library, synced folders and Git. The hosted Bot API limits downloads to 20 MB.

### Linux

The app supports X11 and Wayland. On Arch Linux x86-64 install the release package with `sudo pacman -U ./second-media-brain-*.pkg.tar.zst`. It brings its own dependencies.

On other distributions build from source, with:

- `pkg-config` and the libmpv development package for video playback. If you add them after a build, the next one finds them.
- FFmpeg for video thumbnails.
- `xdg-desktop-portal` and a backend with a file chooser, such as `xdg-desktop-portal-gtk`, to choose files and folders. The Hyprland and wlroots backends don't have one.
- `xdg-utils` to open files, folders and links.

To package locally run `bash packaging/build-arch.sh` as a regular user with `base-devel`, Rust and the dependencies in `packaging/arch/PKGBUILD`.

### macOS

Use **Command** for **Ctrl** and **Option** for **Alt** throughout this guide. **Command+W** closes the active window and **Command+Q** quits.

To build a universal app for Intel and Apple silicon on macOS 13 or later, install the Xcode Command Line Tools and run:

```sh
rustup target add x86_64-apple-darwin aarch64-apple-darwin
./packaging/build-macos.sh
```

Unzip the archive in `target/installer/` and drag **Second Media Brain.app** into Applications. Playback uses AVFoundation.

Check the release notes for notarization status. The default local build is ad-hoc signed, so macOS may block a downloaded copy. Only if you have verified its origin and checksum, after trying to open it choose **System Settings → Privacy & Security → Open Anyway**. To sign and notarize your own build, set the variables described at the top of `packaging/build-macos.sh`.

### Windows

Build the x64 installer with the .NET SDK and the Visual Studio C++ build tools. For ARM64, install the ARM64 C++ tools and `rustup target add aarch64-pc-windows-msvc`, then append `-Arch arm64` to the command:

```powershell
powershell -File packaging/build-installer.ps1
```

Open the MSI in `target\installer\` or extract the portable zip beside it. The installer installs for the current user and adds a Start menu shortcut. It replaces an older build and refuses to replace a newer one. To go back to an older build, uninstall first. Uninstalling leaves your library and preferences in place.

New Windows packages link the C runtime statically. Older downloads through Build 58 may require the [Microsoft Visual C++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist) for your architecture. Playback uses Windows Media Engine. On Windows N, add the **Media Feature Pack** in **Settings → Optional features** and restart, or the app won’t start.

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

Filtering or searching removes hidden items from the gallery selection. Ratings, exports and Trash apply to what remains selected. Boards have their own selection; preview actions target the current item. Large rating changes save in the background. You can browse while they finish; wait before editing items, closing the window or switching libraries. If saving text fails, correct the problem and retry, or press Escape in the field to discard the draft.

- **Import:** drop files into the gallery or press **Ctrl+O**. **Ctrl+V** accepts copied files, images, direct media links and X posts. The [browser extension](../extension/README.md) saves media into the open library.
- **Organize:** drag items onto a folder or tag. Drag a folder onto another to nest it, or onto **Folders** to move it to the top level. Double-click a folder to rename it.
- **Select:** use **Ctrl+click** to toggle items, **Shift+click** for a range, or drag a box. **I** toggles the inspector. Edit multiple items together, assign **1–5** stars or press **0** to clear ratings.
- **Search:** press **/** and type a name, note, tag or [custom field value](FORMAT.md#item-json). Use `#tag` to match tags only. **Alt+R** toggles regular expressions. For example, `^sketch [0-9]+\.(jpg|png)$` matches numbered sketches.
- **Colour:** choose a swatch in **Filter**, enter a value such as `#1e88e5`, or click a colour in the inspector. **Alt+click** copies its code.
- **Layout:** choose Grid, Justified or Waterfall. Waterfall can give higher-rated images more space. Adjust the strength in **Settings → On this device**. Zoom with **Ctrl+scroll**, a pinch or **+** and **−**. **Ctrl+0** resets the tile size.
- **Preview:** press **Space** or double-click. Use the arrows to step through items, drag to pan, scroll to zoom and press **F** to fit. For video, **K** toggles playback and **M** toggles sound.
- **Tags:** click a tag name in the inspector to filter by that exact tag. Other search terms and filters stay active. Click the **×** beside the tag to remove it from the selected items.
- **Trash:** in the gallery, **Delete** moves selected items to Trash. From Trash, restore them or delete them permanently.

### Undo and redo

Press **Ctrl+Z** to undo and **Ctrl+Shift+Z** or **Ctrl+Y** to redo. On a Mac use **Command** instead of **Ctrl**. A focused text field handles its own typing history. After you save and leave the field, undo acts on the saved change.

The app keeps up to 64 recent changes in memory: titles, notes, tags, ratings, folder assignments, folder renames, moves and colours, Trash and Restore, desktop imports and board edits. One batch counts as one step, even if you have since selected other items. Undoing an import moves only the newly added items to Trash; redo restores them without downloading again.

An open board undoes its own changes. Close it to undo other library edits. Closing a board ends its layout history. Search, navigation, settings, folder creation and permanent deletion aren't undoable. Switching libraries, quitting, deleting a folder or permanently deleting items clears the history.

## Visual review

1. Select images, GIFs or videos in the gallery or on a docked board. **Ctrl+E** exports those items, or just the current item in preview. You can also right-click the selection and choose **Export contact sheets…**.
2. Choose a destination **outside the library**. The app creates a fresh `Selection-…` folder there and reveals it when done. Nothing is uploaded. You can delete this folder without affecting the library.
3. Review the numbered JPEG sheets and `manifest.json` before sharing. They include thumbnails, titles (which may be filenames), tags, ratings, types and stable IDs, not original files, notes, URLs, library paths or search text. A board export includes the layout mode and selected rectangles, even on a temporary board. Video and GIF previews are single frames. A cross means no preview was available.

**Agent Skill.** Pi discovers [`.agents/skills/second-media-brain/`](../.agents/skills/second-media-brain/) in this project. Use `/reload` in an existing session. For another compatible client or project, copy the **whole** skill directory into its skills folder. The optional library helper requires Python 3.9+ and no packages. The Skill provides instructions, not a filesystem sandbox. To limit access, grant the agent only the export folder, not the library. Hosted models may receive any media you give them.

- **Review:** `/skill:second-media-brain Compare the lighting in /path/to/Selection-abc123. Cite the printed numbers and suggest tags.`
- **Save:** `/skill:second-media-brain Inspect the images in the Lighting folder of /path/to/library. Save a visual description in each empty note and add relevant tags.`
- **Organize:** `/skill:second-media-brain In /path/to/library, add the images tagged night to the existing Lighting folder. Keep other memberships.`

With filesystem access, agents can [edit JSON directly](../.agents/skills/second-media-brain/references/library.md#direct-edits), including custom fields, ratings, folder membership and saved board layouts. The optional Python helper can also [preview and apply notes and tags](../.agents/skills/second-media-brain/references/library.md#save-a-batch). Close other writers and back up `metadata/` before bulk edits.

An export is a snapshot, not a live connection. Current selections, unsaved boards and window state aren't in the library. Use the app to export a selection or control the interface.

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
| Remove from board only | **Delete** or **Backspace** |
| Move to Trash throughout the library | **Shift+Delete** |

Right-click an item on a docked or floating board for **Remove from board** and **Move to trash**. Removing an item from a board keeps its original, metadata and folder memberships. Folder boards remember removals when reopened. To bring everything back, right-click empty board space and choose **Show removed items**. This does not restore items from Trash.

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
