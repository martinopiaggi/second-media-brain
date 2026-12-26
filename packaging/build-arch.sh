#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -z ${BUILD_NUMBER:-} && $(git rev-parse --is-shallow-repository) != false ]]; then
    echo 'The build number is the commit count: fetch the full Git history or set BUILD_NUMBER.' >&2
    exit 1
fi
pkg-config --exists mpv
cargo build --release --locked --bin second-media-brain
ldd target/release/second-media-brain | grep 'libmpv.so'
export BUILD_NUMBER="${BUILD_NUMBER:-$(git rev-list --count HEAD)}"
export PKGDEST="$PWD/target/installer"
mkdir -p "$PKGDEST"
cd packaging/arch
PKGEXT=.pkg.tar.zst makepkg --force --nodeps --clean
pacman -Qip "$PKGDEST"/*.pkg.tar.zst
