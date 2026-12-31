# Second Media Brain

<p align="center">
    <img src="./docs/second-media-brain.webp" alt="Browsing film stills and arranging them on a floating board">
</p>

> A local library for images, GIFs and videos. Think [Obsidian](https://obsidian.md/), but for media files.

- **Collect**: Drag and drop files, paste from your clipboard or save media with the [browser extension](extension/README.md) or [Telegram bot](telegram/README.md).
- **Find**: Search titles, notes and custom fields. Filter by colour, tag or rating.
- **Arrange**: Put references on a board and float it above another app.
- **Review**: Export contact sheets with numbers or item names. Ask an [agent](.agents/skills/second-media-brain/SKILL.md) to tag and organize your collection.
- **Keep your files**: Your originals are in `files/`, and their metadata is in plain JSON files under `metadata/items/`. You can read both without the app.

## Quick Start

[Download Second Media Brain](https://github.com/martinopiaggi/second-media-brain/releases/latest) for Windows, macOS or Arch Linux. See the [installation guide](docs/GUIDE.md#installation) for the right file.

## Documentation

[Desktop guide](docs/GUIDE.md) · [Library format](docs/FORMAT.md)<br>
[Browser extension](extension/README.md) · [Telegram setup](telegram/README.md)<br>
[Agent Skill](.agents/skills/second-media-brain/SKILL.md)

## Background

[More about this project](https://martino.im/Second-Media-Brain)

## Build from source

Install Rust 1.95+ and the [platform dependencies](docs/RELEASING.md#build-from-source), then run:

```sh
git clone https://github.com/martinopiaggi/second-media-brain.git
cd second-media-brain
cargo run --release --locked
```

[Testing and packaging](docs/RELEASING.md)

## License

[0BSD](LICENSE). Use, modify and distribute the code, including commercially, without attribution. Third-party assets and dependencies have their own terms. Desktop packages include `NOTICE.txt`.
