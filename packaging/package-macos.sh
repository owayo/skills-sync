#!/bin/sh
set -eu

# Build an unsigned installer from the same executables as the portable builds.
arm=${1:?Pass the Apple Silicon executable}
intel=${2:?Pass the Intel executable}
output=${3:?Pass the destination .pkg}
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/root"
# Keep the input before -verify_arch and check one architecture per invocation across Xcode versions.
lipo "$arm" -verify_arch arm64
lipo "$intel" -verify_arch x86_64
lipo -create "$arm" "$intel" -output "$stage/skills-sync"
CODESIGN_IDENTITY=- sh "$(dirname "$0")/bundle-macos.sh" "$stage/skills-sync"
mv "$stage/Skills Sync.app" "$stage/root/"
app="$stage/root/Skills Sync.app"
version=$(plutil -extract CFBundleVersion raw "$app/Contents/Info.plist")

# Never relocate an update to an unrelated copy in Downloads or a mounted volume.
components="$stage/components.plist"
pkgbuild --analyze --root "$stage/root" "$components"
plutil -replace 0.BundleIsRelocatable -bool false "$components"
plutil -replace 0.BundleIsVersionChecked -bool true "$components"
plutil -replace 0.BundleOverwriteAction -string upgrade "$components"
pkgbuild --root "$stage/root" --component-plist "$components" \
    --identifier dev.skills-sync.desktop.pkg --version "$version" \
    --install-location /Applications --ownership recommended "$output"

pkgutil --expand-full "$output" "$stage/check"
installed="$stage/check/Payload/Skills Sync.app"
codesign --verify --strict --all-architectures "$installed"
for arch in arm64 x86_64; do
    lipo "$installed/Contents/MacOS/skills-sync" -verify_arch "$arch"
done
test "$(plutil -extract CFBundleShortVersionString raw "$installed/Contents/Info.plist")" = "$version"
icon=$(plutil -extract CFBundleIconFile raw "$installed/Contents/Info.plist")
cmp "$app/Contents/Resources/AppIcon.icns" "$installed/Contents/Resources/$icon"
for language in en ja; do
    strings="$installed/Contents/Resources/$language.lproj/InfoPlist.strings"
    plutil -lint "$strings"
    cmp "packaging/$language.lproj/InfoPlist.strings" "$strings"
done
iconutil -c iconset "$installed/Contents/Resources/$icon" -o "$stage/check.iconset"
for size in 16 32 128 256 512; do
    test -s "$stage/check.iconset/icon_${size}x${size}.png"
    test -s "$stage/check.iconset/icon_${size}x${size}@2x.png"
done
