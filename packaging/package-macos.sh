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
mkdir -p "$stage/packages" "$stage/app-scripts" "$stage/resources"
install -m 755 packaging/macos-app-scripts/preinstall "$stage/app-scripts/"
clang -Os -Wall -Wextra -Werror -arch arm64 -arch x86_64 -framework AppKit \
    packaging/stop-macos.m -o "$stage/app-scripts/stop-app"
pkgbuild --root "$stage/root" --component-plist "$components" \
    --identifier dev.skills-sync.desktop.pkg --version "$version" \
    --install-location /Applications --ownership recommended --scripts "$stage/app-scripts" \
    "$stage/packages/app.pkg"
pkgbuild --nopayload --identifier dev.skills-sync.desktop.launch --version "$version" \
    --scripts packaging/macos-launch-scripts "$stage/packages/launch.pkg"
for language in en ja; do
    mkdir "$stage/resources/$language.lproj"
    cp "packaging/$language.lproj/Localizable.strings" "$stage/resources/$language.lproj/"
done
sed "s/@VERSION@/$version/g" packaging/Distribution.xml > "$stage/Distribution.xml"
productbuild --distribution "$stage/Distribution.xml" --package-path "$stage/packages" \
    --resources "$stage/resources" "$output"

pkgutil --expand-full "$output" "$stage/check"
installed="$stage/check/app.pkg/Payload/Skills Sync.app"
test -x "$stage/check/app.pkg/Scripts/preinstall"
test -x "$stage/check/app.pkg/Scripts/stop-app"
test -x "$stage/check/launch.pkg/Scripts/postinstall"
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
