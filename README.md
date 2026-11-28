# Abacus desktop

Native Abacus, built with GPUI. This repository is private because the port is unfinished and GPUI's API is still moving. The library format and the migration tool stay in the [abacus](https://github.com/martinopiaggi/abacus) checkout, on `gpui-port`. This crate reads that checkout beside it (`../abacus`).

```
cargo run --release -- "C:\path\to\library"
cargo run --release -- --check
```

A library is either the new layout (`metadata/` and `files/`) or the old one (`library.db` and `thumbs/`). Without an argument the app opens `ABACUS_LIBRARY`, else the library it opened last, else the one `../abacus/data/data-location.json` points to. Edits are written straight to the library, in the same shape the web app writes them.

## What it does

- **Browse:** All, Uncategorized, Untagged, Trash, nested folders and tags, with counts. Waterfall, justified or grid layout, with or without names. Search reads names, notes, post text and tags (`#tag` matches tags only). Sort, type and rating filters.
- **Select and edit:** click, Ctrl+click, Shift+click, a rubber band, Ctrl+A, arrow keys. Rating, name, tags, notes and folders for one item or many. Trash, restore, delete forever, empty the trash.
- **Folders:** create, nest, rename, colour, move by dragging, delete. Drag tiles onto a folder to add them, onto Trash to trash them.
- **Right-click** on items, folders and the grid for every command that applies there.
- **Viewer:** the thumbnail at once, then the original decoded to fit the window; wheel zoom, drag to pan. Videos, AVIF and HEIC show the still Windows makes of them; Enter opens them in the default app.
- **Boards:** a folder's board, saved in the web app's format, or a board of the selection. Drag to arrange, drag the corner to resize, wheel to zoom.
- **Import:** drop files on the window, or right-click, Import. Drag tiles out to other apps.
- Press `?` in the app for every shortcut.

Grid thumbnails are 256 px JPEGs kept in `%LOCALAPPDATA%\Abacus\thumbs\256`, made once from the library's thumbnails, or from the file when there is none. Preferences live in `%LOCALAPPDATA%\Abacus\desktop.json`.

## Not ported yet

Importing links (X posts, Are.na, web pages): those importers live in the web server. Playing videos inside the app. Masonry and grid modes on boards. Settings: appearance, providers, semantic search, API keys.

`cargo run --release --example probe` decodes every video, AVIF and SVG in the default library and reports what fails.
