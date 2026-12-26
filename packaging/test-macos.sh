#!/bin/bash
# Unpack the macOS archive as a user would and check that the app inside is signed and runs on each architecture.
#
#   bash packaging/test-macos.sh
set -euo pipefail
cd "$(dirname "$0")/.."

archive="${CARGO_TARGET_DIR:-target}/installer/Second-Media-Brain-macOS-universal.zip"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
ditto -x -k "$archive" "$stage"
app="$stage/Second Media Brain.app"
codesign --verify --strict --all-architectures --verbose=2 "$app"
test -s "$app/Contents/Resources/NOTICE.txt"
cmp LICENSE "$app/Contents/Resources/LICENSE"

ran=0
for arch in arm64 x86_64; do
    if ! arch "-$arch" /usr/bin/true 2>/dev/null; then
        echo "This Mac cannot run $arch, so that half is not tested."
        continue
    fi
    arch "-$arch" "$app/Contents/MacOS/second-media-brain" docs/library-format/example --check |
        grep '^catalog: 3 items '
    ran=$((ran + 1))
done
[[ $ran -gt 0 ]]
