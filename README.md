# Second Media Brain

A native library for pictures, GIFs and videos, built with GPUI. This repository is private because the port is unfinished and GPUI's API is still moving. The library format is `crates/second-media-brain-core`, copied from the [abacus](https://github.com/martinopiaggi/abacus) checkout's `gpui-port` branch so that this repository builds on its own; the migration tool stays there, with its own copy.

```
cargo run --release -- "C:\path\to\library"
cargo run --release -- --check
```

## macOS

Download [Second-Media-Brain-macOS-universal.zip](https://github.com/martinopiaggi/second-media-brain/releases/latest/download/Second-Media-Brain-macOS-universal.zip), unzip it and drag **Second Media Brain.app** into Applications. The bundle targets macOS 13 or later on Intel and Apple silicon. It is ad-hoc signed, not notarized. If Gatekeeper blocks it, verify the ZIP against `SHA256SUMS.txt` before using **System Settings → Privacy & Security → Open Anyway**.

Use Command for the Ctrl shortcuts below (Option for Alt). Command+W closes the active window; Command+Q quits. Preferences and the extension token are in `~/Library/Application Support/Second Media Brain`, thumbnails in `~/Library/Caches/Second Media Brain/thumbs`. Video support depends on the codecs available to AVFoundation.

To build the universal ZIP on a Mac with Rust, Git and the Xcode Command Line Tools:

```sh
rustup target add x86_64-apple-darwin aarch64-apple-darwin
./packaging/build-macos.sh
```

The script builds both architectures, combines them, generates the icon, signs and verifies the app, and writes the ZIP to `target/installer/`. Set `BUILD_NUMBER` to override the Git commit count or build from a source archive.

## Windows

To make an installer:

```
powershell -File packaging/build-installer.ps1
```

It writes `target\installer\Second-Media-Brain-<version>-x64.msi`, a per-user installer that needs no administrator rights: the app goes in `%LOCALAPPDATA%\Programs\Second Media Brain`, with an entry in the Start menu and one in Settings, Apps, which uninstalls it. A newer build installs over an older one. Uninstalling leaves the preferences and thumbnails in `%LOCALAPPDATA%\Second Media Brain`. Building it needs the .NET SDK (WiX 5 comes as a tool of this repository, restored into the NuGet cache). The MSI is for x64, which Windows on ARM runs through emulation; it isn't signed, so SmartScreen may warn the first time. The icon master is `assets/icons/brain-1024.png`. After replacing it, run `powershell -File assets/icons/generate-icon.ps1` to refresh the embedded app, Windows and browser extension icons.

The [latest x64 installer](https://github.com/martinopiaggi/second-media-brain/releases/latest/download/Second-Media-Brain-x64.msi) and earlier releases are private like the repository.

## Libraries

A library is either the new layout (`metadata/` and `files/`) or the old one (`library.db` and `thumbs/`). Without an argument the app opens `SECOND_MEDIA_BRAIN_LIBRARY`, else the library it opened last, else, when it runs from this checkout, the one `../abacus/data/data-location.json` points to. With none of these, or when the library is missing, it asks for one: open a library, or make a new one in an empty folder. Edits are written straight to the library, in the same shape the web app writes them.

Upgrading from Abacus keeps your library, preferences, extension token and thumbnails in place. For each data or cache folder, the app uses the existing `Abacus` directory if the new one does not exist. The old environment variables `ABACUS_LIBRARY`, `ABACUS_PORT` and `ABACUS_BENCH` still work when their new equivalents are unset.

## What it does

- **Browse:** All, Uncategorized, Untagged, Trash, folders and tags, with counts. Waterfall, justified or grid layout, with or without names. Search reads names, notes, post text and tags (`#tag` matches tags only). Sort and filter by type, rating and colour. Click the format and size line in the inspector to expand file details. Original links remain available from the link icon and context menu.
- **Regex search:** click the `.*` button in Search or press Alt+R while typing. The entire input becomes one case-insensitive regular expression, matched against each field separately, including tags and filenames. For example, `^sketch [0-9]+\.(jpg|png)$` finds numbered sketches. Use `(?-i)` for case-sensitive patterns. An incomplete pattern shows an explanation; switch back to plain search without losing the text.
- **Search by colour:** the web app's swatches in the Filter menu, or any code (`#1e88e5`, `#f00`, `rgb(30, 136, 229)`). It finds the pictures that hold the colour, most of it first, as the web app does: each picture's colours are read once a session from its thumbnail, into a histogram in OKLab, in about half a second for four thousand pictures. The inspector shows a picture's main colours, found as the web server finds them; clicking one searches it, Alt+click copies its code.
- **Workspace:** Ctrl+B toggles the sidebar. I hides or shows the details panel for a selection, folder or nonempty Trash. Use the controls at the bottom right to resize tiles; click the pixel size to reset it. Hover over the toolbar icons for their names.
- **Scroll:** the wheel glides; the scrollbar drags; Page Up, Page Down, Home and End jump. Tiles never show up empty, however fast or far the grid moves (see below).
- **Folders nest:** open and close them in the sidebar (it remembers which are open), see a folder's subfolders as cards above its items, go back up through the path in the toolbar. Create, rename (double-click), colour, delete. Drag a folder onto another to nest it, onto FOLDERS for the top level.
- **Select and edit:** click, Ctrl+click, Shift+click, a rubber band, Ctrl+A, arrow keys. Rating, name, tags, notes and folders for one item or many, in text fields with a cursor, selection and the clipboard. Trash, restore, delete forever, empty the trash.
- **Drag tiles** onto a folder, a subfolder card or a tag to file them, onto Trash to trash them, out of the window to copy the files.
- **Right-click** on items, folders and the grid for every command that applies there.
- **Viewer:** step through items with the arrow keys or the arrows beside the item count. Drag with the left, right or middle button to pan, even at fit. Scroll to zoom around the pointer or use + and −. Double-click to zoom in or return to fit. F fits and recenters; click the percentage or press Ctrl+0 for 100%. Higher-resolution stills load as needed; GIFs play. AVIF and HEIC show the still Windows makes of them; Enter opens an item in the default app.
- **Videos** play in the viewer, looping, with their sound, using Windows Media Engine, macOS AVFoundation or Linux libmpv. On Linux, install the libmpv development package and pkg-config before building, and FFmpeg for thumbnails. The clips X makes of GIFs play muted. A click or K plays and pauses, M mutes, a click along the bar at the bottom jumps there.
- **Telegram inbox:** with the companion importer running on the PC, SQLite libraries beside a `telegram-inbox/` directory pick up newly indexed Telegram photos and videos without reopening the gallery. The VPS writes media and delivery manifests, not the database.
- **Boards:** press B in a folder to open its saved board, or select several items first for a temporary board. Waterfall and Grid lay out the images automatically. Moving or resizing an image switches to Free without rearranging the others. Folder boards save the layout, positions and camera in the web app's format.
  - **Navigate:** right-drag or middle-drag anywhere to pan, including over an image. A right-click without dragging opens the context menu. Hand (H) pans with the left button too. Scroll to zoom at the pointer. Zoom (Z) lets you click to zoom in, Alt-click to zoom out or draw a box around an area. F frames the selection, Home fits everything and Ctrl+0 resets the zoom to 100%.
  - **Arrange:** Select (V) moves an image or selected group. Drag empty space to box-select, or use Marquee (M) to start the box on top of an image. Shift adds to a box selection, Ctrl subtracts; Ctrl-click toggles individual images. Drag a selected image's lower-right corner to resize it, holding Shift to keep its proportions.
  - **Wobbly windows:** board images bend as you drag and spring back on release. The effect also follows floating boards where the desktop reports window movement. It never changes the saved layout. This device-only setting is on by default; turn it off in Appearance.
  - **Fine adjustments:** G toggles 16-unit grid snapping; start a drag with Alt to bypass it. Arrow keys nudge by one unit, Shift+arrows by ten. Esc cancels an active drag. Ctrl+Z and Ctrl+Shift+Z undo and redo layout edits for the open board.
- **Float a board over other apps** (Shift+B, or Float) as a frameless reference window. The background starts clear. Use the background button, right-click menu or `[` and `]` to change it from 0% to 100%; the pictures and controls stay opaque. Move the pointer over the board to see the bar and selection handles. Drag the bar to move the board, the edges to resize it. Double-click zooms onto a picture, decoded again from the original as it grows. Drop or paste (Ctrl+V) pictures, files or links on a folder's floating board to add them to the folder; the board follows the folder as it changes.
  - **Pin** (T) keeps the board on top on Windows, macOS, composited X11 and Wayland desktops with layer shell. On Wayland without layer shell, use **Window…** to choose the desktop's own keep-above option if available. Dock returns the board to the gallery. The background, pin and window bounds are remembered.
  - **Click-through** (Ctrl+Shift+T) sends clicks to the app underneath. It's separate from transparency: by default you can still right-drag the clear background to pan. Press Ctrl+Shift+T in the gallery or choose **Take clicks back** from the Second Media Brain menu to make all boards interactive again.
- **Appearance**, in the Second Media Brain menu, as the web app's Settings, Appearance: light, dark or the system's (followed when it changes), the Classic, Graphite, Slate or Sepia theme, black for OLED screens, rounded or squared corners, and an accent, one of the web app's or any code. It is kept in the library, so the web app and every device that opens the library wear it too, and the desktop app wears what they chose. The title bar follows it. The sidebar's frosted finish is a separate, local preference: the sliders at the bottom left open Appearance. It uses compositor blur where available, a solid tint on X11, and switches off for OLED black. The media canvas stays opaque.
- **Import:** drop files on the window, Ctrl+O, or right-click, Import: into the open folder. Ctrl+V pastes what was copied: files, a picture, or links: the photos, GIFs and videos of X posts (with the author, text and date), and pictures and videos by their address. Only pictures, GIFs and videos get in: other files, pages and notes are refused. What is already in the library is skipped.
- **Save from Chrome:** the extension in `extension/` saves pictures, GIFs and videos into the library on screen while the app is open: right-click one, or pick them from the page's list (see `extension/README.md`). Its options take the token under Second Media Brain menu, Browser extension…, where New token stops the old one. The app answers only on this computer, on port 8095 (`SECOND_MEDIA_BRAIN_PORT` sets another), and only with the token (kept in `%LOCALAPPDATA%\Second Media Brain\extension-token`). A save shows in the window at once.
- Press `?` in the app for every shortcut.

## How it stays fast

The library opens without asking the disk about each file: on Windows that alone took more than a second and a half for four thousand items. Thumbnails come from threads below normal priority, so the grid always gets the processor first: those on screen, then the screens the grid is heading towards, then every other item in the background, into a memory budget of an eighth of the RAM (between 0.5 and 4 GB; the GPU holds a copy of the same size). A library that fits is entirely in memory a few seconds after it opens: with 32 GB, that is about ten thousand items. Every item also keeps a tiny preview that never leaves memory, so a tile whose thumbnail isn't ready shows a soft version of itself rather than a hole.

Only what is on screen is built each frame, found with a binary search over the layout, which is computed again only when it changes. The window is split into views that GPUI caches: scrolling redraws the grid and nothing else.

Thumbnails are JPEGs with as many pixels as a 224, 320 or 448 pixel square, whichever is the smallest that fills the tiles, kept in `%LOCALAPPDATA%\Second Media Brain\thumbs\a224`, `a320` and `a448`, made once from the library's thumbnails, or from the file when there is none. The previews of a library are one file beside them, `previews-<hash>.bin`, read at startup. Deleting any of these only costs the time to make them again. Preferences live in `%LOCALAPPDATA%\Second Media Brain\desktop.json`, and a crash is written to `crash.log` beside them.

To measure:

- `cargo run --release --example bench` times opening the library and making every thumbnail. Run it twice: the first run may be filling the cache, the second reads it.
- `SECOND_MEDIA_BRAIN_BENCH=scroll` makes the app scroll itself, a long glide and then jumps like a dragged scrollbar, and print how long frames took and how many tiles were drawn sharp, as a preview, or blank.
- `cargo run --release --example probe` decodes every video, AVIF and SVG in the default library and reports what fails.
- `cargo run --release --example links -- <library> <links>` imports the media behind links as Ctrl+V does and prints what each became; try it on a new library.
- `cargo run --release --example colors` times reading every picture's colours and, for an old library whose server indexed them, compares the matches with the web app's. On the library this was built with they agree on 84 to 96% of the pictures for each swatch.

## Not ported yet

Importing links through an import provider such as cobalt (YouTube, TikTok, Instagram). Semantic search, which needs an embedding service. The server's own settings: import providers, API keys, JPEG XL thumbnails.
