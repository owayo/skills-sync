#!/bin/bash
set -euo pipefail

source_bundle=${1:?Missing test bundle}
root=$(mktemp -d "${TMPDIR:-/tmp}/skills-sync-test.XXXXXXXX")
root=$(cd "$root" && pwd -P)
trap 'find "$root" -type d ! -perm -0200 -exec chmod u+w {} +; rm -rf -- "$root"' EXIT
export HOME="$root/test home"
directory="$HOME/Applications 日本語"
app="$directory/Skills Sync.app"
executable="$app/Contents/MacOS/skills-sync"
agent="$HOME/Library/LaunchAgents/dev.skills-sync.desktop.plist"
installer=(bash packaging/local-macos.sh)
mkdir -p "$HOME/.skills-sync" "$HOME/Library/LaunchAgents"
echo "unchanged" > "$HOME/.skills-sync/settings.json"
plutil -create xml1 "$agent"
plutil -insert ProgramArguments -array "$agent"
plutil -insert ProgramArguments.0 -string "$executable" "$agent"

"${installer[@]}" install-bundle "$directory" "$source_bundle"
old=$(stat -f %i "$executable")
"${installer[@]}" install-bundle "$directory" "$source_bundle"
[[ $(stat -f %i "$executable") != "$old" ]]
[[ $(stat -f %i "$HOME"/.Trash/*/"Skills Sync.app/Contents/MacOS/skills-sync") == "$old" ]]
codesign --verify --strict "$app"
cmp "$executable" "$source_bundle/Contents/MacOS/skills-sync"
cmp LICENSE "$app/Contents/Resources/LICENSE"
[[ -f $agent ]]

# A package installed by an administrator can be read-only inside a writable
# Applications folder. The old bundle must survive the exchange intact.
old=$(stat -f %i "$executable")
chmod a-w "$app"
"${installer[@]}" install-bundle "$directory" "$source_bundle"
[[ $(stat -f %i "$executable") != "$old" ]]
cmp "$executable" "$source_bundle/Contents/MacOS/skills-sync"
codesign --verify --strict "$app"
previous=("$directory"/.skills-sync.*.app)
[[ ${#previous[@]} == 1 && -d ${previous[0]} ]]
[[ $(stat -f %i "${previous[0]}/Contents/MacOS/skills-sync") == "$old" ]]
codesign --verify --strict "${previous[0]}"

# A failed signature check must leave the installed version untouched.
ditto "$source_bundle" "$root/broken.app"
echo tampered >> "$root/broken.app/Contents/Resources/AppIcon.icns"
if "${installer[@]}" install-bundle "$directory" "$root/broken.app" 2>"$root/error"; then
    echo "Accepted an invalid signature" >&2
    exit 1
fi
codesign --verify --strict "$app"
"${installer[@]}" uninstall "$directory"
[[ ! -e $app && ! -e $agent ]]
[[ $(cat "$HOME/.skills-sync/settings.json") == unchanged ]]

for kind in unrelated symlink; do
    if [[ $kind == unrelated ]]; then
        mkdir "$app"
    else
        rmdir "$app"
        ln -s "$source_bundle" "$app"
    fi
    if "${installer[@]}" install-bundle "$directory" "$source_bundle" 2>"$root/error" ||
       "${installer[@]}" uninstall "$directory" 2>"$root/error"; then
        echo "Modified a protected destination ($kind)" >&2
        exit 1
    fi
    [[ -d $app ]]
done
echo "macOS installation checks passed."
