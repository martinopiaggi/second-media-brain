# Second Media Brain

<p align="center">
    <img alt="Browsing stills from Alien, arranging a lighting board and floating it beside scene notes" src="./docs/second-media-brain.webp">
</p>

> Collect images, GIFs and videos in a local library. Find a frame by colour and keep it in sight while you write, draw or edit.

- **Import**: Drop in files, paste images and links, or save from your browser with the [extension](extension/README.md).
- **[Telegram inbox](telegram/README.md)**: Send photos, GIFs and videos from your phone. Run your own bot on Linux or queue deliveries on a server while your PC is offline.
- **Search and filter**: Search titles, notes and custom fields. Narrow the results by colour, tag or rating.
- **Floating boards**: Arrange references on a canvas and pin it above another app.
- **Plain files and JSON**: Originals live in `files/`, with one JSON record per item in `metadata/items/`. A photo can appear in several folders and boards without extra copies.
- **Visual review**: Export numbered contact sheets or let an agent tag items and arrange boards directly in JSON. No MCP server required.

## Documentation

[Desktop guide](docs/GUIDE.md) · [Library format](docs/FORMAT.md) · [Browser extension](extension/README.md) · [Telegram setup](telegram/README.md) · [Agent Skill](.agents/skills/second-media-brain/SKILL.md)

## Background

[Why I built Second Media Brain](https://martino.im/Second-Media-Brain) · [Watch the full tour with *Alien*](https://martino.im/smb-00-tour.mp4)

## Quick Start

[Download the latest release](https://github.com/martinopiaggi/second-media-brain/releases/latest) for Windows (x64 or ARM64), macOS 13+ (Intel or Apple silicon) or Arch Linux (x86-64). The [installation guide](docs/GUIDE.md#installation) covers prerequisites, checksums and browser setup.

**Before upgrading:** Quit the app on all devices and back up the entire library. Build 58 introduced compact records that older readers such as Build 55 cannot open. Upgrade every device and library tool before importing or syncing new items. To roll back, restore the backup as well as the old app.

1. Create a library in an empty folder or open an existing one.
2. Drop in a few images. Select two or more and press **B** to open a board.
3. Press **Shift+B** to float the board beside your work. Press **T** to pin it above other windows where supported.

| Task | Shortcut |
| --- | --- |
| Import files or paste media and links | **Ctrl+O** or **Ctrl+V** |
| Search names, notes and tags | **/** |
| Preview a selection | **Space** |
| Rate an item or clear its rating | **1–5** or **0** |
| [Export contact sheets and selection metadata](docs/GUIDE.md#visual-review) | **Ctrl+E** |
| Reload metadata from disk | **Ctrl+R** |
| Find any shortcut | **?** |

On macOS, use **Command** instead of **Ctrl**.

## Build from source

Install Rust 1.95 or later and the [platform dependencies](docs/GUIDE.md#installation), then run:

```sh
git clone https://github.com/martinopiaggi/second-media-brain.git
cd second-media-brain
cargo run --release --locked
```

For a particular build, check out its `v<version>-build.<number>` tag first. See [release checks and distribution](docs/RELEASING.md) for testing and packaging.

## License

Second Media Brain’s original code is available under the [Zero-Clause BSD license (0BSD)](LICENSE). You can use, modify and distribute it, including commercially, without attribution. Third-party dependencies and assets retain their own terms. Desktop packages include third-party notices in `NOTICE.txt`.
