#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
pkg-config --exists mpv
cargo build --release --locked --bins
target/release/smb --help
ldd target/release/second-media-brain | grep 'libmpv.so'
export BUILD_NUMBER="${BUILD_NUMBER:-$(git rev-list --count HEAD)}"
export PKGDEST="$PWD/target/installer"
mkdir -p "$PKGDEST"
cd packaging/arch
PKGEXT=.pkg.tar.zst makepkg --force --nodeps --clean
pacman -Qip "$PKGDEST"/*.pkg.tar.zst
