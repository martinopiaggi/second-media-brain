#!/usr/bin/env bash
# The checks every package has to pass first. Run all of them on Linux, or name some:
#
#   bash packaging/verify.sh [scripts] [rust] [minimum]
#
# scripts: Python, JavaScript, shell syntax and versions. Needs Python 3.11+, FFmpeg, Node.js 22+ and Git.
# rust:    formatting, lint, debug tests and the example library. Needs libmpv and FFmpeg, so no video test is skipped.
# minimum: a build check with the oldest Rust that Cargo.toml allows, which rustup downloads.
set -euo pipefail
cd "$(dirname "$0")/.."
export PYTHONDONTWRITEBYTECODE=1

scripts() {
    python3 -m unittest discover -s tests -v
    python3 -m unittest discover -s packaging -v
    (cd telegram && python3 -m unittest discover -s tests -v)
    local file
    for file in extension/*.js; do
        echo "syntax: $file"
        node --input-type=module --check < "$file"
    done
    compgen -G 'tests/*.mjs' # Node.js passes when there is nothing to run.
    node --test tests/*.mjs
    for file in packaging/*.sh packaging/arch/PKGBUILD; do
        echo "syntax: $file"
        bash -n "$file"
    done
    python3 packaging/release.py identity
    python3 packaging/release.py archives
}

rust() {
    pkg-config --exists mpv
    command -v ffmpeg
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --all-targets --locked
    cargo run --locked --bin second-media-brain -- docs/library-format/example --check | grep '^catalog: 3 items '
}

minimum() {
    local version
    version=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml)
    rustup toolchain install "$version" --profile minimal --no-self-update
    cargo "+$version" check --workspace --all-targets --locked
}

[[ $# -gt 0 ]] || set -- scripts rust minimum
for check in "$@"; do
    case $check in
        scripts | rust | minimum) "$check" ;;
        *) echo "unknown check: $check" >&2; exit 2 ;;
    esac
done
