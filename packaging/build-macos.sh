#!/bin/bash
# Build the universal macOS app. It is ad-hoc signed unless these are set:
#
#   MACOS_SIGN_IDENTITY     a "Developer ID Application" certificate in the keychain: signs with the hardened runtime
#   MACOS_NOTARY_KEY        an App Store Connect API key file (.p8), to notarize as well. It needs the identity above and
#   MACOS_NOTARY_KEY_ID     the key's ID and
#   MACOS_NOTARY_ISSUER     the issuer's ID
set -euo pipefail
cd "$(dirname "$0")/.."

identity=${MACOS_SIGN_IDENTITY:--}
notarize=
if [[ -n ${MACOS_NOTARY_KEY:-}${MACOS_NOTARY_KEY_ID:-}${MACOS_NOTARY_ISSUER:-} ]]; then
    : "${MACOS_SIGN_IDENTITY:?notarizing needs a Developer ID identity}" "${MACOS_NOTARY_KEY:?}"
    : "${MACOS_NOTARY_KEY_ID:?}" "${MACOS_NOTARY_ISSUER:?}"
    notarize=1
fi
if [[ -z ${BUILD_NUMBER:-} && $(git rev-parse --is-shallow-repository) != false ]]; then
    echo 'The build number is the commit count: fetch the full Git history or set BUILD_NUMBER.' >&2
    exit 1
fi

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

cp LICENSE "$CARGO_TARGET_DIR/NOTICE.txt" "$app/Contents/Resources/"
cargo build --locked --release --bin "$bin" --target x86_64-apple-darwin --target aarch64-apple-darwin
exe="$app/Contents/MacOS/$bin"
lipo -create "$CARGO_TARGET_DIR"/{x86_64,aarch64}-apple-darwin/release/"$bin" -output "$exe"
lipo "$exe" -verify_arch x86_64 arm64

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

if [[ $identity == - ]]; then
    codesign --force --sign - "$app"
else
    codesign --force --options runtime --timestamp --sign "$identity" "$app"
fi
codesign --verify --strict --all-architectures "$app"
if [[ $notarize ]]; then
    ditto -c -k --keepParent "$app" "$stage/notarize.zip"
    xcrun notarytool submit "$stage/notarize.zip" --wait --timeout 45m \
        --key "$MACOS_NOTARY_KEY" --key-id "$MACOS_NOTARY_KEY_ID" --issuer "$MACOS_NOTARY_ISSUER"
    # Stapling fails unless Apple accepted the app, and lets it open without a network connection.
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    spctl --assess --type execute --verbose=2 "$app"
fi
archive=Second-Media-Brain-macOS-universal.zip
ditto -c -k --keepParent "$app" "$stage/$archive"
mv "$stage/$archive" "$out/$archive"
shasum -a 256 "$out/$archive"
