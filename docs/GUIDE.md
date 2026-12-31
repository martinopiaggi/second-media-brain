# Desktop guide

[Install](#installation) · [Libraries](#libraries) · [Gallery](#gallery) · [Boards](#boards) · [Undo](#undo-and-redo) · [Share a selection](#visual-review) · [Settings](#settings)

Press **?** in the app to find a shortcut. On macOS, use **Command** for **Ctrl** and **Option** for **Alt**.

## Installation

[Download the app](https://github.com/martinopiaggi/second-media-brain/releases/latest) for your computer. You only need one desktop file.

| System | Download |
| --- | --- |
| Windows 10 or 11, Intel or AMD | `Second-Media-Brain-x64.msi` or `Second-Media-Brain-x64-portable.zip` |
| Windows 11, ARM64 | `Second-Media-Brain-arm64.msi` or `Second-Media-Brain-arm64-portable.zip` |
| macOS 13+, Intel or Apple silicon | `Second-Media-Brain-macOS-universal.zip` |
| Arch Linux, x86-64 | The file ending in `-x86_64.pkg.tar.zst` |

To verify a download, compare its SHA-256 hash with `SHA256SUMS.txt` from the same release. On Linux, put both files in one directory and run `sha256sum --check --ignore-missing SHA256SUMS.txt` there.

### Windows

Run the MSI to add the app to your Start menu, or extract the portable ZIP and open `second-media-brain.exe`. Uninstalling leaves your library and preferences in place.

On Windows N, install **Media Feature Pack** under **Settings → Optional features** and restart.

### macOS

Unzip the download and drag **Second Media Brain.app** into **Applications**.

Check the release notes for notarization. If macOS blocks an unidentified developer, verify the source and checksum before using **System Settings → Privacy & Security → Open Anyway**. Don't bypass malware or damaged-app warnings.

### Linux

On Arch, run `sudo pacman -U ./second-media-brain-*.pkg.tar.zst` in a folder containing just the package you want. On other distributions, [build from source](RELEASING.md#build-from-source). Both X11 and Wayland are supported.

### Optional tools

| Task | Tool |
| --- | --- |
| Save from Chrome or Helium | [Browser extension](../extension/README.md) |
| Send media from your phone | [Telegram inbox](../telegram/README.md) on Linux |
| Review or organize with an agent | [Agent Skill](#agent-skill) |

## Libraries

Choose **New library** and select an empty folder. To open an existing library, choose the folder containing `files/` and `metadata/`, not the `files/` folder itself.

Drop in a few images. Select two or more, press **B** to open a board, then **Shift+B** to float it.

Each original has a matching JSON file. Changing the title leaves the filename alone. Importing the same name and contents twice keeps one copy. Different contents get a name like `Frame (2).jpg`.

### Backups and updates

Close the app on all devices and copy the **whole library** before updating. Update every device and library tool before resuming imports or sync. To roll back, restore the backup too.

### External edits

The app picks up [metadata changes](FORMAT.md) automatically. Finish editing the current field first. If changes don't appear, press **Ctrl+R**. If a file fails to load, fix it and reload. The app keeps the last good view.

- Avoid editing the same record in two places. Close the app before bulk edits.
- Tag and folder membership changes merge. Conflicting ratings and Trash actions are rejected.
- If a title, note, folder name or board changed on disk, the app keeps that change and saves your draft in a `.sync-conflict-` file beside it. Compare the two before deleting either.

## Gallery

| Task | How |
| --- | --- |
| Import | Drop files, press **Ctrl+O**, or paste files, images, media links or X posts with **Ctrl+V**. |
| Select | **Ctrl+click** toggles an item. **Shift+click** selects a range. Drag to draw a box. |
| Edit | **I** opens the inspector. Use **1–5** to rate the selection or **0** to clear ratings. |
| Organize | Drag items onto a folder or tag. Drag folders to nest them or onto **Folders** to move them to the top level. Double-click to rename. |
| Search | Press **/** and type a title, note, tag or [custom value](FORMAT.md#item-json). Use `#tag` for tags only. **Alt+R** toggles regular expressions. |
| Search by tag | Click a tag name in the inspector to start a fresh library search. Matching items stay selected. Only **×** removes that tag from the selection. |
| Filter by colour | Pick a swatch in **Filter**, enter a hex code or click an inspector colour. **Alt+click** copies its code. |
| Change layout | Choose **Grid**, **Justified** or **Waterfall**. Adjust rating-based sizing in **Settings → On this device**. |
| Zoom | **Ctrl+scroll**, pinch or use **+** and **−**. **Ctrl+0** resets tile size. |
| Preview | **Space** or double-click. Use arrows to browse, drag to pan, scroll to zoom and **F** to fit. **K** toggles playback and **M** toggles sound. |
| Trash | **Delete** moves selected items to Trash. From there, restore them or delete permanently. |

**What gets edited?** Search and filters deselect hidden items. A preview targets only the current item. Boards have their own selection.

You can browse while a large rating change saves. Wait for it to finish before editing, closing or switching libraries. If a text save fails, fix the problem and retry. **Esc** in the field discards the draft.

### Nested tags

Type `art/lighting/neon` in **Add a tag** and press **Enter**. In the sidebar, expand or collapse a branch with its arrow. Click **art** to see everything below it, or **lighting** to narrow the results. Counts include each item only once. Dragging onto a tag adds its full path. Removing an explicit parent tag doesn't remove its children.

| Search | Matches |
| --- | --- |
| `#art` | Tags starting with `art`, including `artist` |
| `#art/` | `art` and its descendants, not `artist` |
| `#art/lighting` | That branch, including `art/lighting/neon` |
| `#=art/lighting` | Only items tagged directly with `art/lighting` |
| `#"art/soft light" #night/` | Both branches, including a label with a space |

## Boards

- **Saved board:** Open a folder and press **B** with nothing selected.
- **Temporary board:** Select two or more items and press **B**.
- **Floating board:** Press **Shift+B** or choose **Float**. Choose **Dock** to bring it back.

**Grid** and **Waterfall** arrange items automatically. Moving or resizing one switches to **Free** without moving the others.

| Task | Controls |
| --- | --- |
| Move or resize | **V**, then drag an image or its lower-right corner. Hold **Shift** to keep proportions. |
| Select a region | Drag empty space, or press **M** to start over an image. |
| Pan and zoom | Right-drag or middle-drag to pan. Scroll to zoom at the pointer. |
| Frame the view | **F** fits the selection, **Home** fits everything, **Ctrl+0** zooms to 100%. |
| Snap or nudge | **G** toggles snapping. **Alt+drag** bypasses it. Arrows move one unit, **Shift+arrows** move ten. |
| Remove from the board only | **Delete** or **Backspace** |
| Move to Trash across the library | **Shift+Delete** |

Removing an item from a board keeps its file, metadata and folders. Right-click empty space and choose **Show removed items** to bring it back, even after reopening a saved board. Items in Trash stay there.

### Floating boards

- Drag the toolbar to move the window or an edge to resize it. **[** and **]** adjust background opacity.
- **T** pins the board above other apps where supported. On Wayland, try the window menu if pinning is unavailable.
- **Ctrl+Shift+T** passes clicks to the app underneath. Press it again in the gallery to turn this off.
- Drop or paste media onto a floating folder board to add it to that folder.

## Undo and redo

**Ctrl+Z** undoes. **Ctrl+Shift+Z** or **Ctrl+Y** redoes.

- In a text field, undo changes your typing. Save and leave the field to undo the saved edit.
- An open board has its own history. Closing it clears layout history and returns you to library undo.
- The library remembers up to 64 changes, including metadata, folder edits, imports, Trash and Restore. A batch counts as one step, even after you change the selection.
- Undoing a desktop import moves only the new items to Trash. Redo restores them without downloading again.

You can't undo navigation, search, settings, folder creation or permanent deletion. Quitting, switching libraries, deleting a folder or permanently deleting items clears history.

## Visual review

1. Select items in the gallery or on a docked board. Press **Ctrl+E**. In preview this exports only the current item.
2. Choose a folder **outside the library**. The app creates a `Selection-…` folder with JPEG contact sheets and `manifest.json`. Nothing is uploaded.
3. Check the folder before sharing it. Videos and GIFs show one frame. A cross means no preview was available.

Two independent options under **Settings → On this device** apply to future exports from any library. Both are off by default.

- **Use item names instead of numbers on contact sheets** prints each item's display name under its preview. Long names wrap to two lines and may be shortened. The manifest keeps full names and item numbers even when names repeat.
- **Include original file paths in contact sheet manifests** adds absolute paths to `manifest.json`. Leave it off when sharing: paths can reveal your username and folders.

The export includes thumbnails, titles (possibly filenames), tags, ratings, types, IDs and board positions when applicable. It never copies original files, notes, URLs or search text. The JPEG sheets don't print paths. It's a snapshot: editing or deleting it doesn't change your library.

### Agent Skill

Extract `Second-Media-Brain-skill.zip` into your agent's skills directory. Pi also discovers the [skill in this repository](../.agents/skills/second-media-brain/SKILL.md) after `/reload`.

For review only, grant access to **just the export folder**. The skill doesn't restrict filesystem access. Hosted models may receive anything you share.

> Compare the lighting in these sheets. Cite the manifest numbers and suggest tags.

To save changes, grant access to the intended library. Back up `metadata/` first. Agents can [edit JSON](../.agents/skills/second-media-brain/references/library.md#direct-edits) or [preview a batch of notes and tags](../.agents/skills/second-media-brain/references/library.md#save-a-batch).

## Settings

Theme, accent, corners and OLED settings travel with the library. Sidebar blur, board motion, tile sizing and floating window position stay on each device.

| Platform | Preferences and extension token | Thumbnail cache |
| --- | --- | --- |
| Linux | `~/.local/share/Second Media Brain/` | `~/.cache/Second Media Brain/thumbs/` |
| macOS | `~/Library/Application Support/Second Media Brain/` | `~/Library/Caches/Second Media Brain/thumbs/` |
| Windows | `%LOCALAPPDATA%\Second Media Brain\` | `%LOCALAPPDATA%\Second Media Brain\thumbs\` |

Linux respects `XDG_DATA_HOME` and `XDG_CACHE_HOME`. Thumbnails can be rebuilt. Keep `extension-token` private.
