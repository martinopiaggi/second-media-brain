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

[More about this project](https://martino.im/Second-Media-Brain)

## Quick Start

[Download the latest release](https://github.com/martinopiaggi/second-media-brain/releases/latest) for Windows (x64 or ARM64), macOS 13+ (Intel or Apple silicon) or Arch Linux (x86-64). The [installation guide](docs/GUIDE.md#installation) covers prerequisites, checksums and browser setup.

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
