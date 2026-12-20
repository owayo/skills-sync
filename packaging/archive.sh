#!/bin/bash
set -euo pipefail

target=${1:?Pass a Rust target}
version=${2:?Pass the package version}
release="target/$target/release"
case "$target" in
  aarch64-apple-darwin)
    sh packaging/bundle-macos.sh "$release/skills-sync"
    COPYFILE_DISABLE=1 tar -czf "skills-sync-$version-$target.tar.gz" -C "$release" "Skills Sync.app"
    ;;
  x86_64-pc-windows-msvc)
    (cd "$release" && 7z a -tzip "../../../skills-sync-$version-$target.zip" skills-sync.exe)
    ;;
  *) exit 1 ;;
esac
