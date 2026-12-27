# Preparing a desktop release

## Before distribution

- The project's own code uses [0BSD](../LICENSE). Keep both Cargo manifests and the Arch package metadata in sync with it. Include `LICENSE` in all packages, separately from the third-party notices.
- Check the redistribution terms of linked system libraries, especially the distribution’s libmpv and FFmpeg builds. Review each third-party notice, source availability and attribution requirements against the exact release. Check the icon, test fixtures and examples for redistribution rights. Do not republish the old movie-stills demo without clearance, including by making historical commits public.
- Run `bash packaging/verify.sh` on Linux as a regular user with Git, Rust via rustup, Python 3.11+, Node 22+, libmpv, FFmpeg and the [desktop prerequisites](GUIDE.md#installation). This tests the workspace and scripts, checks the example and builds against the minimum Rust version. The minimum check installs that toolchain. The **Verify** workflow runs on main and pull requests.

## Third-party notices

For local packaging, install [cargo-about](https://github.com/EmbarkStudios/cargo-about) 0.9.3 and run from the project root:

```sh
mkdir -p target
cargo fetch --locked
cargo about generate --frozen --fail -c packaging/about.toml packaging/notices.hbs -o target/NOTICE.txt
```

Regenerate after dependency changes. The release workflow generates the file once for all desktop targets from the locked crates. It is installed beside the Windows executable, in the macOS app’s `Contents/Resources` and under `/usr/share/licenses/second-media-brain` on Arch. Check for missing copyright information in crates that ship without license texts. The extension, Agent Skill and Telegram inbox do not link the Rust dependencies.

## Candidate builds

1. After pushing the commit to `main`, run **Desktop release builds** on `main` (`gh workflow run release.yml --ref main`). The workflow builds packages and runs verification in parallel. It only collects packages after verification and install tests pass; it does not publish. For macOS distribution, configure `MACOS_NOTARIZE=true` as a repository variable and provide `MACOS_CERTIFICATE_P12_BASE64`, `MACOS_CERTIFICATE_PASSWORD`, `MACOS_SIGN_IDENTITY`, `MACOS_NOTARY_KEY_P8`, `MACOS_NOTARY_KEY_ID` and `MACOS_NOTARY_ISSUER` as secrets in a trusted build environment. Otherwise the app is ad-hoc signed. Do not describe it as notarized.
2. Test the actual downloads on clean systems. Use disposable libraries and test both upgrading from the last release and opening new imports on all devices. On Windows x64/ARM64 check install, downgrade refusal, portable launch, Windows N prerequisites and video contact sheets. On macOS check a quarantined download, resizing floating boards, both Delete keys and portrait video. On X11 and Wayland check both the file chooser and opening an exported folder. Load the packaged extension in a fresh browser profile, connect to a disposable library, and verify a mixed success/failure and retry. Check large selections and slow or read-only storage before making performance claims.
3. For an approved release, verify that the workflow used the intended commit on `origin/main`. No release branch is needed. Use the full history: `python3 packaging/release.py identity --release` checks the version, commit and monotonic build. MSI uses `major.minor.build`; the executable uses `major.minor.patch.build`.
4. Check the candidate’s nine files and `SHA256SUMS.txt` against the workflow output. Tag that same commit with the reported `v<version>-build.<build>` and include prerequisites, signing status, known limitations and the [backup and compatibility warning](GUIDE.md#release-builds) with the release. Never reuse an earlier tag for different binaries.

The Telegram ZIP contains only the reviewed scripts, service templates, synthetic tests, instructions and project license. Update `TELEGRAM_FILES` in `packaging/release.py` and `telegram/.gitignore` together if a file is added. Before pushing, review the staged diff and scan for secrets (for example, `gitleaks git --staged --redact`). Do not include live configuration, identifiers, media or logs. Test the extracted ZIP with its offline checks, not a production bot.
