#!/bin/bash
set -euo pipefail

target=${1:?Pass a Rust target}
release="target/$target/release"
case "$target" in
  *-apple-darwin)
    sh packaging/bundle-macos.sh "$release/skills-sync"
    COPYFILE_DISABLE=1 tar -czf "skills-sync-$target.tar.gz" -C "$release" "Skills Sync.app"
    ;;
  x86_64-pc-windows-msvc)
    (cd "$release" && 7z a -tzip "../../../skills-sync-$target.zip" skills-sync.exe)
    ;;
  *) exit 1 ;;
esac
