#!/bin/sh
# Build hey-listen.app: the Rust core as a static library, the Swift app around it,
# the cleanup model's helper program beside it, then the bundle, signed.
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
# The cleanup model runs in a program of its own (see src/bin/hey-listen-llm.rs).
cargo build --release --bin hey-listen-llm

echo "==> Swift app"
# swift build does not see that the Rust library changed, and would keep the old
# program; removing it makes the link run again.
rm -f "$(swift build --package-path "$here" -c release --show-bin-path)/HeyListen"
swift build --package-path "$here" -c release -Xlinker "-L$root/target/release" \
    -Xlinker -rpath -Xlinker @executable_path/../Frameworks
bin=$(swift build --package-path "$here" -c release --show-bin-path)

echo "==> Bundle"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Frameworks"
cp "$bin/HeyListen" "$app/Contents/MacOS/HeyListen"
cp "$root/target/release/hey-listen-llm" "$app/Contents/MacOS/hey-listen-llm"
# Sparkle (updates). -R keeps the framework's symlinks.
cp -R "$bin/Sparkle.framework" "$app/Contents/Frameworks/"
sed -e "s/__BUNDLE_ID__/$bundle_id/" -e "s/__VERSION__/$version/g" \
    "$here/Info.plist" > "$app/Contents/Info.plist"
cp "$here"/Resources/* "$app/Contents/Resources/"

echo "==> Sign ($identity)"
# The hardened runtime is needed for notarization, so only with a Developer ID. With
# any other certificate it would refuse to load Sparkle, which has no team to match.
case "$identity" in
    "Developer ID"*) runtime="--options runtime" ;;
    *) runtime="" ;;
esac
# Inside out: the cleanup helper, Sparkle's helpers, the framework, then the app.
# shellcheck disable=SC2086
codesign --force $runtime --sign "$identity" "$app/Contents/MacOS/hey-listen-llm"
sparkle="$app/Contents/Frameworks/Sparkle.framework"
# shellcheck disable=SC2086
for item in \
    "$sparkle/Versions/B/XPCServices/Installer.xpc" \
    "$sparkle/Versions/B/XPCServices/Downloader.xpc" \
    "$sparkle/Versions/B/Autoupdate" \
    "$sparkle/Versions/B/Updater.app" \
    "$sparkle"; do
    codesign --force $runtime --preserve-metadata=entitlements --sign "$identity" "$item"
done
# shellcheck disable=SC2086
codesign --force $runtime --entitlements "$here/HeyListen.entitlements" \
    --sign "$identity" "$app"
codesign --verify --strict --deep "$app"

echo "Built $app"
