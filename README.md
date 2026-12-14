# Second Media Brain

A native media library built with GPUI. This repository is private because the port is unfinished and GPUI's API is still moving. The library format is `crates/second-media-brain-core`, copied from the [abacus](https://github.com/martinopiaggi/abacus) checkout's `gpui-port` branch so that this repository builds on its own; the migration tool stays there, with its own copy.

```
cargo run --release -- "C:\path\to\library"
cargo run --release -- --check
```

To make an installer:

```
powershell -File packaging/build-installer.ps1
```

It writes `target\installer\Second-Media-Brain-<version>-x64.msi`, a per-user installer that needs no administrator rights: the app goes in `%LOCALAPPDATA%\Programs\Second Media Brain`, with an entry in the Start menu and one in Settings, Apps, which uninstalls it. A newer build installs over an older one. Uninstalling leaves the preferences and thumbnails in `%LOCALAPPDATA%\Second Media Brain`. Building it needs the .NET SDK (WiX 5 comes as a tool of this repository, restored into the NuGet cache). The MSI is for x64, which Windows on ARM runs through emulation; it isn't signed, so SmartScreen may warn the first time. The icon is drawn by `assets/icons/generate-icon.ps1`.

The Windows release workflow is in `packaging/release.yml`. To enable automatic private releases, move it to `.github/workflows/release.yml` and push to `main` with GitHub workflow permission. Until then, build the installer locally with the command above.

A library is either the new layout (`metadata/` and `files/`) or the old one (`library.db` and `thumbs/`). Without an argument the app opens `SECOND_MEDIA_BRAIN_LIBRARY`, else the library it opened last, else, when it runs from this checkout, the one `../abacus/data/data-location.json` points to. With none of these, or when the library is missing, it asks for one: open a library, or make a new one in an empty folder. Edits are written straight to the library, in the same shape the web app writes them.

Upgrading from Abacus keeps your library, preferences, extension token and thumbnails in place. For each data or cache folder, the app uses the existing `Abacus` directory if the new one does not exist. The old environment variables `ABACUS_LIBRARY`, `ABACUS_PORT` and `ABACUS_BENCH` still work when their new equivalents are unset.

## What it does

- **Browse:** All, Uncategorized, Untagged, Trash, folders and tags, with counts. Waterfall, justified or grid layout, with or without names. Search reads names, notes, post text and tags (`#tag` matches tags only). Sort; filter by type, source, rating and colour.
- **Search by colour:** the web app's swatches in the Filter menu, or any code (`#1e88e5`, `#f00`, `rgb(30, 136, 229)`). It finds the pictures that hold the colour, most of it first, as the web app does: each picture's colours are read once a session from its thumbnail, into a histogram in OKLab, in about half a second for four thousand pictures. The inspector shows a picture's main colours, found as the web server finds them; clicking one searches it, Alt+click copies its code.
- **Scroll:** the wheel glides; the scrollbar drags; Page Up, Page Down, Home and End jump. Tiles never show up empty, however fast or far the grid moves (see below).
- **Folders nest:** open and close them in the sidebar (it remembers which are open), see a folder's subfolders as cards above its items, go back up through the path in the toolbar. Create, rename (double-click), colour, delete. Drag a folder onto another to nest it, onto FOLDERS for the top level.
- **Select and edit:** click, Ctrl+click, Shift+click, a rubber band, Ctrl+A, arrow keys. Rating, name, tags, notes and folders for one item or many, in text fields with a cursor, selection and the clipboard. Trash, restore, delete forever, empty the trash.
- **Drag tiles** onto a folder, a subfolder card or a tag to file them, onto Trash to trash them, out of the window to copy the files.
- **Right-click** on items, folders and the grid for every command that applies there.
- **Viewer:** the thumbnail at once, then the original decoded to fit the window; GIFs play; wheel zoom, drag to pan, double-click for actual pixels. AVIF and HEIC show the still Windows makes of them; Enter opens an item in the default app.
- **Videos** play in the viewer, looping, with their sound, as in the web app, decoded by Windows' Media Engine; the clips X makes of GIFs play muted. A click or K plays and pauses, M mutes, a click along the bar at the bottom jumps there.
- **Boards:** a folder's board, saved in the web app's format, or a board of the selection. Waterfall or Grid lay the images out; Free keeps each where it is dragged, and the corner resizes it. Wheel to zoom, drag the background to pan, Fit to see it all. The arrangement, the hand-placed spots and the view are saved with the folder.
- **Float a board over other apps** (Shift+B, or Float in the board, the folder's menu and its panel) to keep it as a reference while working in another program: a frameless window that stays on top until unpinned, with a bar that shows under the pointer. Drag the bar to move it, the edges to resize it; set its opacity, pin it, dock it back, or right-click to let clicks through to the program below (Ctrl+Shift+T, or the Second Media Brain menu, takes them back). Double-click zooms onto a picture, decoded again from the original as it grows. Drop or paste (Ctrl+V) pictures, files or links on a folder's floating board to add them to the folder; the board follows the folder as it changes. The last opacity, pin and position are remembered.
- **Appearance**, in the Second Media Brain menu, as the web app's Settings, Appearance: light, dark or the system's (followed when it changes), the Classic, Graphite, Slate or Sepia theme, black for OLED screens, rounded or squared corners, and an accent, one of the web app's or any code. It is kept in the library, so the web app and every device that opens the library wear it too, and the desktop app wears what they chose. The title bar follows it.
- **Import:** drop files on the window, Ctrl+O, or right-click, Import: into the open folder. Ctrl+V pastes what was copied: files, a picture, or links, as the web app imports them: X posts (their photos, GIFs and videos, or the text of a post without media, with the author and date), pictures and videos by their address, and any other page as a link card with its title, description and picture. An Are.na channel export (the .zip) becomes a folder for each channel, its blocks the items in it. What is already in the library is skipped.
- **Save from Chrome:** the original Abacus extension for Chrome (`extensions/chrome` in the abacus checkout) saves into the library on screen while the app is open, as it saves to the web server: pages, links, pictures, screenshots, notes, Save all images, Drag to save, with folder and tag suggestions and the library's look. In the extension's options, set the Server URL to `http://127.0.0.1:8095` and the API token to the one under Second Media Brain menu, Browser extension…, where New token stops the old one. The app answers only on this computer, and only with the token (kept in `%LOCALAPPDATA%\Second Media Brain\extension-token`); `SECOND_MEDIA_BRAIN_PORT` sets another port. A save shows in the window at once.
- Press `?` in the app for every shortcut.

## How it stays fast

The library opens without asking the disk about each file: on Windows that alone took more than a second and a half for four thousand items. Thumbnails come from threads below normal priority, so the grid always gets the processor first: those on screen, then the screens the grid is heading towards, then every other item in the background, into a memory budget of an eighth of the RAM (between 0.5 and 4 GB; the GPU holds a copy of the same size). A library that fits is entirely in memory a few seconds after it opens: with 32 GB, that is about ten thousand items. Every item also keeps a tiny preview that never leaves memory, so a tile whose thumbnail isn't ready shows a soft version of itself rather than a hole.

Only what is on screen is built each frame, found with a binary search over the layout, which is computed again only when it changes. The window is split into views that GPUI caches: scrolling redraws the grid and nothing else.

Thumbnails are JPEGs with as many pixels as a 224, 320 or 448 pixel square, whichever is the smallest that fills the tiles, kept in `%LOCALAPPDATA%\Second Media Brain\thumbs\a224`, `a320` and `a448`, made once from the library's thumbnails, or from the file when there is none. The previews of a library are one file beside them, `previews-<hash>.bin`, read at startup. Deleting any of these only costs the time to make them again. Preferences live in `%LOCALAPPDATA%\Second Media Brain\desktop.json`, and a crash is written to `crash.log` beside them.

To measure:

- `cargo run --release --example bench` times opening the library and making every thumbnail. Run it twice: the first run may be filling the cache, the second reads it.
- `SECOND_MEDIA_BRAIN_BENCH=scroll` makes the app scroll itself, a long glide and then jumps like a dragged scrollbar, and print how long frames took and how many tiles were drawn sharp, as a preview, or blank.
- `cargo run --release --example probe` decodes every video, AVIF and SVG in the default library and reports what fails.
- `cargo run --release --example links -- <library> <links>` imports links as Ctrl+V does and prints what each became; try it on a new library.
- `cargo run --release --example colors` times reading every picture's colours and, for an old library whose server indexed them, compares the matches with the web app's. On the library this was built with they agree on 84 to 96% of the pictures for each swatch.

## Not ported yet

Importing links through an import provider such as cobalt (YouTube, TikTok, Instagram). Semantic search, which needs an embedding service. The server's own settings: import providers, API keys, JPEG XL thumbnails.
