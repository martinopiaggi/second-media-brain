#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

export MACOSX_DEPLOYMENT_TARGET=13.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}"
version=$(cargo pkgid -p second-media-brain | awk -F'[#@]' '{print $NF}')
build=${BUILD_NUMBER:-$(git rev-list --count HEAD)}
name='Second Media Brain'
bin=second-media-brain
out="$CARGO_TARGET_DIR/installer"
mkdir -p "$out"
stage=$(mktemp -d "$out/mac.XXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/$name.app"
icons="$stage/Brain.iconset"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons"

cargo build --locked --release --bins --target x86_64-apple-darwin --target aarch64-apple-darwin
for program in "$bin" smb; do
    exe="$app/Contents/MacOS/$program"
    lipo -create "$CARGO_TARGET_DIR"/{x86_64,aarch64}-apple-darwin/release/"$program" -output "$exe"
    lipo "$exe" -verify_arch x86_64 arm64
done
codesign --force --sign - "$app/Contents/MacOS/smb"
"$app/Contents/MacOS/smb" --help

for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/icons/brain-1024.png --out "$icons/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" assets/icons/brain-1024.png --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/Brain.icns"

plist="$app/Contents/Info.plist"
plutil -create xml1 "$plist"
plutil -insert CFBundleIdentifier -string com.martinopiaggi.second-media-brain "$plist"
plutil -insert CFBundleName -string "$name" "$plist"
plutil -insert CFBundleDisplayName -string "$name" "$plist"
plutil -insert CFBundleExecutable -string "$bin" "$plist"
plutil -insert CFBundleIconFile -string Brain.icns "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$build" "$plist"
plutil -insert LSMinimumSystemVersion -string "$MACOSX_DEPLOYMENT_TARGET" "$plist"
plutil -insert NSHighResolutionCapable -bool YES "$plist"
plutil -lint "$plist"

codesign --force --sign - "$app"
codesign --verify --deep --strict --all-architectures "$app"
archive=Second-Media-Brain-macOS-universal.zip
ditto -c -k --keepParent "$app" "$stage/$archive"
mv "$stage/$archive" "$out/$archive"
shasum -a 256 "$out/$archive"
