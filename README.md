# Second Media Brain

A local library for images, GIFs and videos. Collect references, find them by colour or tag, and keep a board open over your work.

I wrote about why I made it, and how the library works, in [Second Media Brain](https://martino.im/Second-Media-Brain) on my blog.

## Get started

[Download a release](https://github.com/martinopiaggi/second-media-brain/releases) for Windows (x64 or ARM64), macOS 13+ (Intel or Apple silicon) or Arch Linux (x86-64). See [installation and prerequisites](docs/GUIDE.md#installation) for the right file, checksum verification and the optional browser extension.

**Before upgrading:** quit the app everywhere and back up the entire library. Build 58 introduced compact item records that older readers such as Build 55 cannot open. Upgrade every device and any library tools before importing or syncing new items. To roll back, restore the backup as well as the old app.

<p align="center">
  <img src="docs/gallery.webp" width="864" alt="A library of original landscape illustrations with a selected image, colour palette, tags and folders">
</p>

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

For a visual review, [export the selection](docs/GUIDE.md#visual-review) and share only the resulting folder. With library access, an agent can edit metadata, organize folders and arrange saved boards directly in JSON. New libraries include `FORMAT.md` and `AGENTS.md`. The [Agent Skill](.agents/skills/second-media-brain/SKILL.md) is optional. No MCP server or dedicated CLI is required.

## Build from source

Install Rust 1.95 or later and the [platform dependencies](docs/GUIDE.md#installation). From the repository root:

```sh
cargo run --release --locked
```

For a particular build, check out its `v<version>-build.<number>` tag first. See [release checks and distribution](docs/RELEASING.md) for testing and packaging.

## License

Second Media Brain’s original code is available under the [Zero-Clause BSD license (0BSD)](LICENSE). You can use, modify and distribute it, including commercially, without attribution. Third-party dependencies and assets retain their own terms. Desktop packages include third-party notices in `NOTICE.txt`.

[Desktop guide](docs/GUIDE.md) · [Library format](docs/FORMAT.md) · [Browser extension](extension/README.md) · [Blog post](https://martino.im/Second-Media-Brain)
