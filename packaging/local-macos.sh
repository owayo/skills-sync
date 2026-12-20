#!/bin/bash
set -euo pipefail

action=${1:?Missing action}
directory=${2:?Missing install directory}
if [[ $directory == \~/* ]]; then
    directory="$HOME/${directory:2}"
fi
if [[ $action == install || $action == install-bundle ]]; then
    mkdir -p "$directory"
fi
if [[ -d $directory ]]; then
    directory=$(cd -- "$directory" && pwd -P)
fi
profile=${3:-release}
name="Skills Sync.app"
app="$directory/$name"
executable="$app/Contents/MacOS/skills-sync"
id=dev.skills-sync.desktop

[[ $(uname -s) == Darwin ]] || { echo "This task requires macOS." >&2; exit 1; }

check_bundle() {
    local plist="$1/Contents/Info.plist"
    if [[ -L $1 || ! -f $plist ||
          $(plutil -extract CFBundleIdentifier raw "$plist") != "$id" ||
          $(plutil -extract CFBundleExecutable raw "$plist") != skills-sync ]]; then
        printf 'Not a Skills Sync bundle: %s\n' "$1" >&2
        exit 1
    fi
}

app_running() {
    /bin/ps -U "$UID" -ww -o comm= | awk -v path="$executable" '$0 == path { found=1 } END { exit !found }'
}

stop_app() {
    echo "Stopping Skills Sync..."
    # The running worker finishes pending writes and releases app.lock on exit.
    "$1/Contents/MacOS/skills-sync" --stop
    for ((attempt = 0; attempt < 150; attempt++)); do
        if ! app_running; then return 0; fi
        sleep 0.2
    done
    echo "Skills Sync did not exit. The installed app was left intact." >&2
    return 1
}

start_app() {
    local options=(-n)
    if [[ -n ${SKILLS_SYNC_HOME:-} ]]; then
        options+=(--env "SKILLS_SYNC_HOME=$SKILLS_SYNC_HOME")
    fi
    open "${options[@]}" "$app"
    for ((attempt = 0; attempt < 75; attempt++)); do
        sleep 0.2
        if app_running; then
            echo "Started Skills Sync."
            return 0
        fi
    done
    echo "Could not confirm startup of $app" >&2
    return 1
}

# Reuse the local installation's signing certificate when its key is available.
# Explicit CODESIGN_IDENTITY also works on the first install and in CI.
local_bundle() {
    local identity=${CODESIGN_IDENTITY:-} fingerprint
    if [[ -z $identity && -d $app ]]; then
        check_bundle "$app"
        fingerprint=$(codesign -d -r- "$app" 2>&1 |
            sed -n 's/.*certificate leaf = H"\([[:xdigit:]]*\)".*/\1/p' || true)
        if [[ -n $fingerprint ]]; then
            identity=$(security find-identity -v -p codesigning |
                awk -v hash="$fingerprint" 'tolower($2) == tolower(hash) { print $2 }')
        fi
    fi
    if [[ -z $identity ]]; then
        echo "Using an ad-hoc signature. Set CODESIGN_IDENTITY to select a local signing key." >&2
    fi
    CODESIGN_IDENTITY="${identity:--}" sh packaging/bundle-macos.sh "$output/skills-sync"
}

replace_bundle() {
    local mode=$1 candidate="$stage/$name"
    if [[ $mode == update && ! -w $app ]]; then
        # A package installed by root may not allow changing its parent.
        # Reserve a sibling without overwriting anything, then swap in place.
        "$stage/replace" new "$candidate" "$stage.app" || return 1
        if ! "$stage/replace" update "$stage.app" "$app"; then
            "$stage/replace" new "$stage.app" "$candidate" || true
            return 1
        fi
        printf 'Previous application retained at %s\n' "$stage.app" >&2
    else
        "$stage/replace" "$mode" "$candidate" "$app"
    fi
}

install_bundle() {
    local source=$1 mode=new stopped=false
    check_bundle "$source"
    codesign --verify --strict "$source"
    if [[ $source -ef $app ]]; then
        echo "Select an INSTALL_DIR outside Cargo's build directory." >&2
        exit 1
    fi
    keep=
    stage=$(mktemp -d "$directory/.skills-sync.XXXXXXXX")
    trap 'if [[ -z ${keep:-} ]]; then rm -rf -- "$stage"; fi' EXIT
    ditto "$source" "$stage/$name"
    check_bundle "$stage/$name"
    codesign --verify --strict "$stage/$name"
    cc -std=c11 -Wall -Wextra -Werror packaging/replace-macos.c -o "$stage/replace"
    if [[ -e $app || -L $app ]]; then
        check_bundle "$app"
        mode=update
    fi
    if [[ $action == install ]] && app_running; then
        stop_app "$stage/$name"
        stopped=true
    fi
    if ! replace_bundle "$mode"; then
        if [[ $stopped == true ]]; then start_app; fi
        exit 1
    fi
    if [[ $mode == update && -d $stage/$name ]]; then
        # If moving the old bundle fails, leave it in staging for recovery.
        keep=1
        if mkdir -p "$HOME/.Trash" && backup=$(mktemp -d "$HOME/.Trash/skills-sync.XXXXXXXX") &&
            mv "$stage/$name" "$backup/$name"; then
            keep=
            printf 'Previous application: %s\n' "$backup/$name"
        else
            printf 'Previous application retained at %s\n' "$stage/$name" >&2
        fi
    fi
    printf 'Installed: %s\n' "$app"
    if [[ $action == install ]]; then start_app; fi
}

uninstall_bundle() {
    [[ -e $app || -L $app ]] || return 0
    check_bundle "$app"
    if app_running; then
        echo "Quit Skills Sync from the menu bar before uninstalling." >&2
        exit 1
    fi
    mkdir -p "$HOME/.Trash"
    local backup agent="$HOME/Library/LaunchAgents/$id.plist"
    backup=$(mktemp -d "$HOME/.Trash/skills-sync.XXXXXXXX")
    mv "$app" "$backup/$name"
    if [[ -f $agent && ! -L $agent &&
          $(plutil -extract ProgramArguments.0 raw "$agent") == "$executable" ]]; then
        mv "$agent" "$backup/"
    fi
    printf 'Moved to Trash: %s\n' "$backup/$name"
}

case "$action" in
    install-bundle) install_bundle "${3:?Missing source bundle}"; exit ;;
    uninstall) uninstall_bundle; exit ;;
    verify-sign)
        check_bundle "$app"
        codesign --verify --strict --verbose=2 "$app"
        codesign -dv --verbose=2 "$app"
        exit ;;
    bundle|install|test-install) ;;
    *) echo "Unknown action: $action" >&2; exit 2 ;;
esac

target=$(cargo metadata --locked --format-version 1 --no-deps | plutil -extract target_directory raw -o - -)
output="${target:?No Cargo target directory}/$profile"
case "$action" in
    bundle) local_bundle ;;
    install) install_bundle "$output/$name" ;;
    test-install)
        CODESIGN_IDENTITY=- local_bundle
        bash packaging/test-install-macos.sh "$output/$name"
        ;;
esac
