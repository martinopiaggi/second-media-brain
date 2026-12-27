# Second Media Brain

<p align="center">
    <img alt="Browsing stills from Alien, arranging a lighting board and floating it beside scene notes" src="./docs/second-media-brain.webp">
</p>

> A local library for images, GIFs and videos. Find a frame by colour and keep it in sight while you write, draw or edit.

- **Collect**: Drop in files, paste links or save from your [browser](extension/README.md) or [Telegram](telegram/README.md).
- **Find**: Search titles, notes and custom fields. Filter by colour, tag or rating.
- **Arrange**: Put references on a board and float it above another app.
- **Review**: Export numbered contact sheets or ask an [agent](.agents/skills/second-media-brain/SKILL.md) to tag and organize your collection.
- **Keep your files**: Each original has a matching JSON file. Folders and boards share the same original.

## Quick Start

[Download Second Media Brain](https://github.com/martinopiaggi/second-media-brain/releases/latest) for Windows, macOS or Arch Linux. See the [installation guide](docs/GUIDE.md#installation) for the right file.

## Documentation

[Desktop guide](docs/GUIDE.md) · [Library format](docs/FORMAT.md) · [Browser extension](extension/README.md) · [Telegram setup](telegram/README.md) · [Agent Skill](.agents/skills/second-media-brain/SKILL.md)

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
