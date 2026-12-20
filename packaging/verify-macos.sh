#!/bin/bash
set -euo pipefail

pkg=${1:?Missing installer package}
app='/Applications/Skills Sync.app'
exe="$app/Contents/MacOS/skills-sync"
[[ ${RUNNER_ENVIRONMENT:-} == github-hosted && ! -e $app && ! -L $app ]] || {
    echo 'Expected a clean GitHub-hosted macOS runner' >&2
    exit 1
}
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT

cat > "$temp/launch.plist" <<'EOF'
<plist version="1.0"><array><dict>
<key>choiceIdentifier</key><string>launch</string>
<key>choiceAttribute</key><string>selected</string>
<key>attributeSetting</key><integer>1</integer>
</dict></array></plist>
EOF

running() {
    ps -axo comm= | awk -v exe="$exe" '$0 == exe { found=1 } END { exit !found }'
}

sudo installer -pkg "$pkg" -target / -applyChoiceChangesXML "$temp/launch.plist"
test -x "$exe"
if [[ $(stat -f %u /dev/console) == "$(id -u)" ]]; then
    for ((i=0; i<50; i++)); do
        if running; then break; fi
        sleep 0.2
    done
    running || { echo 'Selected launch option did not start the app' >&2; exit 1; }
fi

sudo installer -pkg "$pkg" -target /
if running; then
    echo 'Update without the launch option left the app running' >&2
    exit 1
fi
codesign --verify --strict --all-architectures "$app"
