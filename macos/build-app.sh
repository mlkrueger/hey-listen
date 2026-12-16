#!/bin/sh
# Build hey-listen.app: the Rust core as a static library, the Swift app around it,
# then the bundle, signed.
#
#   macos/build-app.sh            # build into macos/build/hey-listen.app
#   SIGN_IDENTITY="Developer ID Application: …" macos/build-app.sh
#
# The signing identity (a name or SHA-1 from `security find-identity -p codesigning`)
# comes from SIGN_IDENTITY, or else from the first line of macos/.signing, which git
# ignores. With neither, the app is signed ad hoc. That runs fine, but macOS then
# ties the permissions (microphone, Input Monitoring, Accessibility) to this exact
# build, so they have to be granted again after every rebuild. Any certificate,
# even a self-signed one, keeps them across rebuilds; giving the app to other
# people needs a Developer ID certificate and notarization.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
bundle_id=${BUNDLE_ID:-com.hey-listen.app}
identity=${SIGN_IDENTITY:-}
if [ -z "$identity" ] && [ -f "$here/.signing" ]; then
    identity=$(head -1 "$here/.signing")
fi
identity=${identity:--}
app="$here/build/hey-listen.app"

cd "$root"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

echo "==> Rust core"
# whisper.cpp needs cmake the first time; borrow one through uv if none is installed.
if [ -z "${CMAKE:-}" ] && ! command -v cmake >/dev/null && command -v uvx >/dev/null; then
    CMAKE=$(uvx --from cmake which cmake)
    export CMAKE
fi
cargo rustc --lib --release --crate-type staticlib

echo "==> Swift app"
swift build --package-path "$here" -c release -Xlinker "-L$root/target/release"
binary="$(swift build --package-path "$here" -c release --show-bin-path)/HeyListen"

echo "==> Bundle"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/HeyListen"
sed -e "s/__BUNDLE_ID__/$bundle_id/" -e "s/__VERSION__/$version/g" \
    "$here/Info.plist" > "$app/Contents/Info.plist"
cp "$here"/Resources/* "$app/Contents/Resources/"

echo "==> Sign ($identity)"
codesign --force --options runtime --entitlements "$here/HeyListen.entitlements" \
    --sign "$identity" "$app"
codesign --verify --strict "$app"

echo "Built $app"
