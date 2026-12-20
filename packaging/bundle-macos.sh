#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
binary=${1:?Pass the path to the release executable}
test "$(lipo -archs "$binary")" = arm64 || { echo "Expected an Apple Silicon executable" >&2; exit 1; }
bundle="$(dirname "$binary")/Skills Sync.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
version=$(awk -F '"' '/^version = / { print $2; exit }' Cargo.toml)
test -n "$version"
plist="$bundle/Contents/Info.plist"
cp packaging/Info.plist "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"

# Derive both scales directly from the app artwork, including the 1024px Retina slot.
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
icons="$stage/AppIcon.iconset"
mkdir "$icons"
master=assets/app-icon.png
for size in 16 32 128 256 512; do
    dest="$icons/icon_${size}x${size}"
    sips -Z "$size" "$master" --out "$dest.png" >/dev/null
    sips -Z "$((size * 2))" "$master" --out "$dest@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$stage/AppIcon.icns"
install -m 644 "$stage/AppIcon.icns" "$bundle/Contents/Resources/AppIcon.icns"
install -m 644 LICENSE "$bundle/Contents/Resources/LICENSE"
for language in en ja; do
    resources="$bundle/Contents/Resources/$language.lproj"
    mkdir -p "$resources"
    install -m 644 "packaging/$language.lproj/InfoPlist.strings" "$resources/"
done
install -m 755 "$binary" "$bundle/Contents/MacOS/skills-sync"
codesign --force --sign "${CODESIGN_IDENTITY:--}" "$bundle"
# Finder caches the icon when an existing bundle is rebuilt in place.
touch "$bundle"
codesign --verify --strict "$bundle"
printf '%s\n' "$bundle"
