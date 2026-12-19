<p align="center">
  <img src="docs/images/app.png" width="128" alt="Skills Sync">
</p>

<h1 align="center">Skills Sync</h1>

<p align="center">
  A desktop app that syncs Claude Code and Codex skills between macOS and Windows whenever you save a file
</p>

<!-- standard:badges:start -->
<h3 align="center">Supported Platforms</h3>

<p align="center">
  <img src="https://img.shields.io/badge/macOS-000000?logo=apple&amp;logoColor=white" alt="macOS">
  <img src="https://img.shields.io/badge/Windows-0078D6" alt="Windows">
</p>

<p align="center">
  <a href="README.md">English</a> |
  <a href="README.ja.md">日本語</a>
</p>
<!-- standard:badges:end -->

---

Edit `~/.claude/skills/review/SKILL.md` in Claude Code on your Mac, and the change reaches `~/.agents/skills/review/SKILL.md` on your Windows PC for Codex to use. Edits on Windows travel back to the Mac, too.

Skills Sync is built with Rust and GPUI. Connect your computers with a shared key. The app handles subsequent changes without a dedicated server, commits, or pushes.

## Features

| Task | How it works |
| --- | --- |
| Share skills across profiles | Choose from detected folders or add your own. |
| Stop syncing a skill on one computer | Turn off its switch in Manage skills or select several skills to exclude together. |
| Find a copy of a skill | See every location and its last modification time, then open the folder from the list. |
| Delete several skills together | Select skills and review every affected location before confirming. |
| Recover an earlier edit | Pick the version to restore from the change history. |

## Requirements

Skills Sync runs on macOS (Apple Silicon and Intel) and Windows x64. Computers need a direct network path to one another. Ethernet and VPN connections work when they allow this traffic. The computers can be on different Wi-Fi networks.

The shared key authenticates the group. Skills Sync has no relay server or NAT traversal. If a computer does not appear, check the [connection settings](#connection-settings).

## Installation

Choose the installer for your system from [GitHub Releases](https://github.com/owayo/skills-sync/releases). During an update, the installer closes the copy of Skills Sync at the installation path before replacing it. It force-quits the app if it stops responding.

| Platform | Installer | Destination |
| --- | --- | --- |
| macOS (Apple Silicon and Intel) | `skills-sync-macos-universal.pkg` | `/Applications/Skills Sync.app` |
| Windows x64 | `skills-sync-windows-x64-setup.exe` | `%LOCALAPPDATA%\Programs\Skills Sync` |

To open the app after installation, select “Open Skills Sync after installation” on the Installation Type screen on macOS, or leave the launch checkbox selected on the Windows finish screen. The window title bar shows the running version.

Both installers are unsigned. You can compare the file's SHA-256 digest with `SHA256SUMS` in the same release. Apple has not notarized the macOS package. If macOS blocks it, see [Apple's guidance](https://support.apple.com/en-us/102445).

On Windows, launch Skills Sync from the Start menu. Uninstalling it through Installed apps leaves your skill folders, settings, and history in place.

For a portable copy, extract the macOS `.tar.gz` or Windows `.zip` archive. If no release is available yet, you can [build from source](#build-from-source).

## Quickstart

In Settings, set Language to Auto, 日本語, or English. Auto uses the first supported language in your system preferences and falls back to English. The choice takes effect immediately and stays on this computer. It does not translate the contents of your skills.

The first sync merges the selected folders. **After that, edits and deletions travel in both directions.** [Exclude any skills you want to keep local](#exclude-skills) on each computer before starting.

If several computers already have a skill with the same name, see [How same-name skills sync](#how-same-name-skills-sync).

1. On the first computer, select Sync folders → Add or edit to choose your folders. To share `~/Tools/skills/review/SKILL.md`, select `~/Tools/skills`.
2. Select “Create a new group”. Note the group number and select “Start syncing”.
3. Under Sync status, select “Copy join key”. Transfer it to the second computer through a trusted channel.
4. Check the folders and exclusions on the second computer, copy the key to its clipboard, and select “Paste join key and join”. If the group numbers match, select “Start syncing”.
5. Check Sync status → Devices in this group. The other computer should appear as “Connected”. Skills Sync remembers your settings the next time it starts.

**Anyone with the key can read, modify, or delete skills, including scripts.** Only add computers you control. If the key leaks, create a new group in Connections and use the new key to rejoin from trusted computers. Switching groups preserves local skills and change history.

## Usage

### Choose sync folders

Skills Sync looks for profiles each time you open Sync folders → Add or edit. On Windows, `~` refers to your user home directory.

| Source | Folders |
| --- | --- |
| Selected by default | `~/.claude/skills` for [Claude Code](https://code.claude.com/docs/en/skills). For [Codex](https://developers.openai.com/codex/skills/), each existing directory is selected (`~/.agents/skills` and `~/.codex/skills`). |
| Additional profiles | The `skills` folder in each `.claude-*`, `.codex-*`, or `.agents-*` profile under your home directory, and under existing directories named by `CLAUDE_CONFIG_DIR` or `CODEX_HOME` |
| Custom folders | Choose “Add folder” to browse, or “Paste path” to paste an absolute path or one starting with `~/`. |

All selected folders share the same set of skills. For example, selecting `~/.claude-work/skills` and `~/.codex-home/skills` puts each skill in both folders. If a selected profile has no `skills` directory, the app creates one when syncing starts.

Unchecking a folder stops syncing that location and leaves existing copies in place. Multiple links to the same directory count as one location. Sync folders cannot be nested.

### Exclude skills

Open Manage skills from the home screen or Sync status. The switch on each row shows whether a skill is “Included” (on) or “Excluded” (off). Changes are saved immediately and the list stays open.

To change several skills at once, check the boxes on the left and choose “Exclude” or “Include”. Use “Select all visible” to check every search result, including rows below the fold. Selections persist across searches and bulk actions include hidden selections. Choose “Clear” to uncheck every row.

Turn on “Hide excluded” next to “Refresh” to hide excluded skills and clear their checkboxes. Turn it off to show them again. This computer remembers your choice across restarts.

The “Excluded” view in the sidebar always lists excluded skills, even when hidden from the main list. You can remove a manual exclusion here even if the skill no longer has a local copy.

Exclusions apply to all selected folders on this computer. Manual exclusions match the entire folder name directly under the sync folder, ignoring case. Excluding `review` also excludes `Review`, but `review-extra` still syncs.

For excluded skills, this computer stops sending, receiving, and copying files between folders. Files and history stay on each computer. Other computers continue syncing with one another.

### Exclude skills by keyword

In the Manage skills sidebar, choose “Exclusion rules” → “Add rule”. Enter a keyword and choose where to look for it. The list below the form previews skills that match the rule you’re adding or editing. Review the matches, then select “Add”. The default, “Skill name or SKILL.md”, checks both fields. For example, `draft` excludes a skill named `Draft-review` and a skill named `review` whose `SKILL.md` contains `draft`. You can also choose “Name only” or “SKILL.md only”.

Rules also apply to new and edited skills. A partial match on any rule excludes the whole skill, regardless of case. Text rules search the entire `SKILL.md`, including its front matter. If any local copy matches, the rule covers all copies of that skill on this computer.

The matching field and keyword appear in place of the sync switch. Select them or choose “Edit” next to a saved rule to change its search field or keyword. Select “Save changes” to apply the rule on this computer. “Back to skills” restores your previous filters. Removing a rule keeps the skill files, other rules and manual exclusions in place.

To check incoming skills against text rules, this computer temporarily receives their `SKILL.md` files. Older peers that cannot send those files first may also send other files temporarily. The app keeps excluded content out of your sync folders. Keywords stay on this computer.

### Find copies and modification times

Open Manage skills from the sync folders panel on the initial screen or from the sidebar after setup. Skills with the same name share one row. Each location shows its file count and the most recent modification time across `SKILL.md` and the supporting files eligible for sync.

Next to the search box, choose “Name”, “Newest first”, or “Oldest first”. For skills in multiple locations, the latest timestamp appears in green and determines both the sort order and the date filter. Click a path to open that folder. After editing files outside the app, select “Refresh” to update the list.

To find skills that have gone unchanged for a while, choose 1, 3, 6, or 12 months under Last updated in the sidebar. Use ＋ or − to adjust by one month. The list includes skills last modified on or before the displayed date. For example, choosing three months on May 31 includes updates through the last day of February.

You can use the date filter with a name search or in the “Selected” and “Excluded” views. Select “Reset” to clear just the date filter.

### Preview SKILL.md

Choose “Preview” on a skill's row to read its `SKILL.md` in a separate window. You can keep searching and selecting skills in the list. Previewing another skill reuses the same window.

The preview starts with the location that has the most recent timestamp in the list. Choose a path at the top to read another copy or click “Open” beside it to open its folder.

Choose “Source” to read the raw Markdown. After an external edit, choose “Refresh” to reload the file. Both views show up to the first 256 KiB. Press Esc in the preview to close just that window.

### Delete multiple skills

In Manage skills, check the skills to remove. Choose “Delete…” to review all selected skills and their locations, including those hidden by the current filter. Deletion is disabled if the selection includes skills marked “Unknown location”.

Check the count on the confirmation button, such as “Delete 2 skills”. Selecting it moves each entire local skill folder, including files excluded from sync, to `.skills-sync-trash/<batch-id>/` under its sync folder. This holding area stays local. To undo the deletion, move the skill folder back to its original location.

Deletions of synced skills reach other computers. If syncing is paused, the changes propagate when you resume. Deleting an excluded skill keeps the local exclusion rule and leaves copies on other computers intact.

### How same-name skills sync

If computers A and B both have a skill named `review`, Skills Sync picks a version **for each relative file path**. The resulting skill can contain files edited on both computers.

| Situation | What both computers get |
| --- | --- |
| Both start with identical contents in `review/SKILL.md` | One copy of the same file in each location. |
| On first sync, only A has `review/guide.md` and only B has `review/checklist.md` | Both files. Each computer receives the file it was missing. |
| The two copies of `review/SKILL.md` differ on first sync, or both computers independently edit it after syncing | The version chosen by the conflict rule below. Even edits on different lines compete as whole-file versions. |
| Only A edits a synced file, or B edits it after receiving A’s change | A’s version in the first case, B’s subsequent version in the second. |
| A edits `review/SKILL.md` and B edits `review/guide.md` | Both edits, since the paths differ. |
| A deletes a previously synced file | If B left it untouched, the deletion propagates. If B independently edited that file before receiving the deletion, both computers keep the edited version. |

**Conflict rule.** When two independent versions have different contents, Skills Sync compares their hexadecimal BLAKE3 content hashes and picks the lexicographically greater one. The group creator, connection order, and file modification times have no priority. The other version is available in History.

### Restore a conflicting edit

To use a different version, choose the file version in History and select **Restore** while syncing is enabled. That version propagates across the group as a new change. Syncing stops if a previously configured folder disappears. Deleting at least 10 files and more than 20% of all files in one batch requires approval.

### Use the tray icon

Syncing continues when you close the window. Use the three-layer icon in the macOS menu bar or Windows notification area to check status, pause or resume syncing, or rescan folders.

| Icon | Meaning |
| --- | --- |
| Layers light up from top to bottom | The app is applying changes or exchanging updates. Even a short transfer shows one full cycle. Routine checks with no changes leave the icon still. |
| Pause symbol | Syncing is paused. |
| Exclamation mark | An error occurred or a deletion needs approval. |

Choose “Open Skills Sync” to reopen the window. Once you’ve set up a sync group, choose “Open sync history” to go directly to History, even while syncing is paused. Choose “Quit Skills Sync” to exit. On macOS, you can also press ⌘Q while the window is open.

### Run without the tray

Start syncing once in the GUI and quit without pausing. Run the executable with `--headless` to sync with saved settings and no window or tray icon.

To stop it, run the same executable with `--stop` from another terminal. This command also quits the app when it is running in the tray.

These examples use the default installer paths. For a local build, substitute the executable under `target/release`.

```bash
# macOS
"/Applications/Skills Sync.app/Contents/MacOS/skills-sync" --headless
"/Applications/Skills Sync.app/Contents/MacOS/skills-sync" --stop
```

```powershell
# Windows
& "$env:LOCALAPPDATA\Programs\Skills Sync\skills-sync.exe" --headless
& "$env:LOCALAPPDATA\Programs\Skills Sync\skills-sync.exe" --stop
```

Headless mode exits if a folder needs review or a deletion needs approval. Reopen the GUI to review the request.

## Configuration

### Connection settings

Automatic discovery uses IPv4 broadcasts on UDP 43761. Transfers use TCP 43761 with [Noise NNpsk0](https://noiseprotocol.org/noise.html) encryption. If discovery fails, copy the other computer's IPv4 address and select Connections → Paste IP and connect. You can specify one address in a private, link-local, or shared address range.

Both computers must be running Skills Sync at the same time to exchange changes. Offline edits sync when they reconnect. The app batches file notifications and periodically scans for missed changes.

### Start at login

The “Start at login” switch is on by default. You can find it on the initial screen and in Settings. Starting sync for the first time registers the app to run in the background when the current user signs in. It uses a [LaunchAgent](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html) on macOS and the [per-user Run key](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys) on Windows.

Turn the switch off to stop launching at login. If you move the app, start it from the new location, then switch the setting off and back on to update the path. To stop syncing now, choose “Pause”. The pause persists across logins.

### Files and limits

Each sync folder contains skills in the form `<skill-name>/SKILL.md` and their supporting files. A nested file such as `<skill-name>/examples/SKILL.md` counts toward its parent skill’s file total. The following items stay local.

| Excluded items | Names or conditions |
| --- | --- |
| At any depth | Dot-prefixed names such as `.system`, `.trash`, and `.ruff_cache`, plus `node_modules`, `__pycache__`, `target`, `__MACOSX`, `$RECYCLE.BIN`, and `System Volume Information` |
| Directly under a sync folder | [Claude Code reserved names](https://code.claude.com/docs/en/skills) `synced`, `anthropic-skills`, and names starting with `anthropic-skills:`, plus unmanaged folders and links to skill folders |
| Other files | Some private keys and temporary files. The app cannot detect every sensitive file. |

The app reports errors for links inside skills, incompatible names, and name collisions. Files can be up to 512 MiB each and 8 GiB in total. Transfers use chunks of up to 60 KiB. The file list can hold 50,000 entries including deletion records, and transfer metadata is limited to 16 MiB.

### Settings and history on disk

Skills Sync stores settings and the group key in plain text in `~/.skills-sync/settings.json`. In that directory, `ledger.json` holds version information and `objects/` stores copies by content. Do not copy this directory to another computer.

When the history exceeds 2,048 entries, the app retains the newest 1,024 in the active index and moves older index entries to `archive/`. Stored data is not deleted automatically. Monitor available disk space.

## Development

Run `make` to list tasks. Start with `make setup` to install the [mise](https://mise.jdx.dev/) toolchain and fetch Cargo dependencies. On Windows, use Git Bash and GNU Make. To use Rust from your PATH, run a task with `SYSTEM_TOOLS=1`, for example `make SYSTEM_TOOLS=1 build`.

| Command | Action |
| --- | --- |
| `make build` / `make release` | Build the debug or release executable |
| `make bundle` | Create the release app on macOS or print the executable path on Windows |
| `make install` / `make run` | Stop the running app, install the release build and launch it |
| `make dev` | Install the debug build in the same location and open it |
| `make ci` / `make test-install` | Run formatting checks, Clippy and tests, or test installation, update and removal in a temporary folder |
| `make uninstall` | Remove the local app and keep sync folders, settings and history |

`make install`, `make run` and `make dev` prepare the new build before asking the app at the selected destination to quit. They wait for it to exit before replacing it and launch the new build automatically, including on first install.

On macOS, Make installs in `/Applications` unless you already have a copy in `~/Applications`. Make reuses the existing local signing certificate when available. Set `CODESIGN_IDENTITY` to choose a certificate and run `make verify-sign` to verify the installed app.

On Windows, the default location is `%LOCALAPPDATA%\Programs\Skills Sync`. Choose a separate folder if you already use the Windows installer. On either platform you can set a custom destination, for example `make install INSTALL_DIR="$HOME/Applications"`. Use the same `INSTALL_DIR` when uninstalling.

### Build from source

Use the Rust version in [mise.toml](mise.toml). On macOS, install Xcode Command Line Tools. On Windows, install Visual Studio Build Tools with the C++ desktop workload. Run these commands from the repository root to build into `target`.

```bash
cargo build --release --locked --target-dir target
```

On Windows, run `target\release\skills-sync.exe`. On macOS, create `Skills Sync.app` next to the executable with the command below. If you changed the Cargo output directory, pass the actual executable path.

```bash
sh packaging/bundle-macos.sh target/release/skills-sync
```

You can also run the Desktop builds workflow in GitHub Actions to get the apps and installers for both platforms without publishing a release. See the [packaging and verification guide](packaging/README.md) (Japanese).

### Tests

Set `SKILLS_SYNC_HOME` to the absolute path of a test home directory to isolate sync folders and settings. This also prevents changes to the operating system's login settings. Tests use temporary folders and loopback connections.

```bash
cargo fmt --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --locked
cargo test --release --locked stream_large_file -- --ignored
cargo test --release --locked benchmark_body_search -- --ignored --nocapture
```

## License

This repository does not currently specify a license.
