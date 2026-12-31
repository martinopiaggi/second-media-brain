# Build and release

For downloads and installation, see the [desktop guide](GUIDE.md#installation).

## Build from source

Install Rust 1.95+ with rustup and the tools for your platform:

- **Linux:** `pkg-config`, libmpv development files for playback, FFmpeg for thumbnails and `xdg-utils` for opening files and links. Install `xdg-desktop-portal` with a file chooser backend such as `xdg-desktop-portal-gtk`.
- **macOS:** Xcode Command Line Tools.
- **Windows:** Visual Studio C++ build tools. Add the ARM64 tools for ARM64 builds and the .NET SDK for installers.

From the repository root:

```sh
cargo run --release --locked
```

Pass `-- "/path/to/library"` to open a library. Append `--check` to validate it without a window. With no path, the app checks `SECOND_MEDIA_BRAIN_LIBRARY`, then the last library opened.

## Verify

On Linux, run `bash packaging/verify.sh` as a regular user with Git, Python 3.11+, Node 22+, a system font (`ttf-dejavu` on Arch) and the build dependencies. It runs the tests and installs the minimum Rust toolchain for a compatibility check. GitHub also runs **Verify** on `main` and pull requests.

Before committing, review the staged diff and scan for secrets with `gitleaks git --staged --redact`. Never include credentials, personal identifiers, logs or private media. For Telegram package changes, keep `TELEGRAM_FILES` in `packaging/release.py` and `telegram/.gitignore` in sync.

## Local packages

### Third-party notices

Install [cargo-about](https://github.com/EmbarkStudios/cargo-about) 0.9.3. Generate notices before packaging locally and after changing dependencies. CI does this automatically.

```sh
mkdir -p target
cargo fetch --locked
cargo about generate --frozen --fail -c packaging/about.toml packaging/notices.hbs -o target/NOTICE.txt
```

### Package commands

Output goes to `target/installer/`.

| Target | Command |
| --- | --- |
| Arch Linux | Install `base-devel` and the [package dependencies](../packaging/arch/PKGBUILD). Run `bash packaging/build-arch.sh` as a regular user. |
| macOS universal | `rustup target add x86_64-apple-darwin aarch64-apple-darwin`, then `bash packaging/build-macos.sh` |
| Windows x64 | `powershell -File packaging/build-installer.ps1` |
| Windows ARM64 | `rustup target add aarch64-pc-windows-msvc`, then `powershell -File packaging/build-installer.ps1 -Arch arm64` |
| Extension, Agent Skill and Telegram | `python3 packaging/release.py archives` uses committed files only. |

## Candidate builds

1. Push the intended commit to `main`. With full Git history, run `python3 packaging/release.py identity --release` to check the commit, tag and upgrade order.
2. For Apple notarization, set `MACOS_NOTARIZE=true` in the repository variables and configure the secrets below. Otherwise the app is ad-hoc signed.
3. Run `gh workflow run release.yml --ref main`. **Desktop release builds** collects packages after verification and install tests pass. It does not publish them.

<details>
<summary>Apple signing secrets</summary>

Configure these only in a trusted build environment. See [the macOS build script](../packaging/build-macos.sh) for local signing.

- Certificate: `MACOS_CERTIFICATE_P12_BASE64`, `MACOS_CERTIFICATE_PASSWORD`, `MACOS_SIGN_IDENTITY`
- Notarization: `MACOS_NOTARY_KEY_P8`, `MACOS_NOTARY_KEY_ID`, `MACOS_NOTARY_ISSUER`

</details>

## Before publishing

Test the actual downloads on clean systems with disposable libraries. Check fresh installs, upgrades and shared imports.

| Target | Check |
| --- | --- |
| Windows x64 and ARM64 | MSI, downgrade refusal, portable launch, Windows N prerequisites and video contact sheets |
| macOS | Download warnings, floating window resizing, Delete keys and portrait video |
| Linux | File choosers and opening exports on X11 and Wayland |
| Browser extension | Fresh profile, partial saves and retry |
| Telegram | In the extracted `telegram/` directory, run `python3 -B -m unittest discover -s tests -v`. No live bot needed. |

- Confirm redistribution rights for the demo, icons, fixtures, examples and dependencies, including libmpv and FFmpeg. Check copyright notices, attribution and source availability.
- Include [0BSD](../LICENSE) in every package. Keep both Cargo manifests and Arch metadata consistent. Desktop packages also need `NOTICE.txt` beside the Windows executable, in macOS `Contents/Resources` or under `/usr/share/licenses/second-media-brain` on Arch.
- Match all nine files and `SHA256SUMS.txt` to the workflow output. Tag the exact tested commit using the tag from `identity`. Never reuse a tag for different binaries.
- Include prerequisites, signing status, limitations and [backup instructions](GUIDE.md#backups-and-updates) in the release notes.
