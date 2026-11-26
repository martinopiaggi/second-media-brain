# Abacus desktop

Native Abacus, built with GPUI. This repository is private because the port is unfinished and GPUI's API is still moving. The library format and the migration tool stay in the [abacus](https://github.com/martinopiaggi/abacus) checkout, on `gpui-port`. This crate reads that checkout beside it (`../abacus`).

What this build does: open the library and scroll a grid of thumbnails. Decoding happens off the UI thread, down to the size of a tile, and only a few new images are handed to the GPU each frame. The web app is unchanged.

```
cargo run -p abacus-desktop -- "C:\path\to\library"
cargo run -p abacus-desktop -- --check
```

A library is either the new layout (`metadata/` and `files/`) or the old one (`library.db` and `thumbs/`). With no argument, the app reads `../abacus/data/data-location.json`.

Not in this build yet: the viewer, tagging, import, the board, drag-out to other apps, and video playback. Thumbnails are still the 720 px WebP files the server already made; smaller levels, kept on disk, are what will make scrolling instant.
