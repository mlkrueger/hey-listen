#!/bin/sh
# Package macos/build/hey-listen.app (from build-app.sh) as a disk image with the
# usual "drag to Applications" layout: macos/build/hey-listen-<version>.dmg
set -eu

here=$(cd "$(dirname "$0")" && pwd)
app="$here/build/hey-listen.app"
[ -d "$app" ] || { echo "run macos/build-app.sh first" >&2; exit 1; }
version=$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$app/Contents/Info.plist")
dmg="$here/build/hey-listen-$version.dmg"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$dmg"
hdiutil create -quiet -volname "hey-listen" -srcfolder "$stage" -format UDZO "$dmg"
echo "Built $dmg"
