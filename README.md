# Second Media Brain

A local library for images, GIFs and videos. Collect references, find them by colour or tag, and keep a board open over your work.

<p align="center">
  <img src="docs/second-media-brain.gif" width="864" alt="Browsing film stills, arranging a lighting board and floating it beside scene notes">
</p>

## Get started

Second Media Brain runs on Linux, macOS and Windows. It’s built with Rust and GPUI. Check the [platform requirements](docs/GUIDE.md#installation), then run from the project root with Rust 1.95 or later:

```sh
cargo run --release --locked
```

Create a library in an empty folder or open an existing one. Drop in a few images, select them and press **B** to open a board. **Shift+B** floats it over other apps.

| Task | Shortcut |
| --- | --- |
| Import files or paste media and links | **Ctrl+O** or **Ctrl+V** |
| Search names, notes and tags | **/** |
| Preview a selection | **Space** |
| Rate an item or clear its rating | **1–5** or **0** |
| Export numbered contact sheets and selection metadata | **Ctrl+E** |
| Reload metadata from disk | **Ctrl+R** |
| Find any shortcut | **?** |

On macOS, use **Command** instead of **Ctrl**.

## Your library

Originals live in `files/`. Each has a matching JSON record in `metadata/items/`. Folders and boards reference those originals without copying them. To move or back up a library, copy the whole folder.

For a visual review, [export the selection](docs/GUIDE.md#visual-review) and share only the resulting folder. The optional [Agent Skill](.agents/skills/second-media-brain/SKILL.md) can prepare [reviewable batches](docs/GUIDE.md#review-and-undo-changes) of searchable captions and subjects, separate from your own notes and tags. Use the desktop dialog or the bundled `smb` CLI to preview, apply or undo. No account, model, or MCP server is required to export.

[Desktop guide](docs/GUIDE.md) · [Library format](docs/FORMAT.md) · [Browser extension](extension/README.md) · [Project background](https://martino.im)
