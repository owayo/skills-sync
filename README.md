<p align="center">
  <img src="docs/images/app.png" width="128" alt="Skills Sync">
</p>

<h1 align="center">Skills Sync</h1>

<p align="center">
  A desktop app that syncs Claude Code and Codex skills across folders on one computer or between macOS and Windows
</p>

<!-- standard:badges:start -->
<h3 align="center">Supported Platforms</h3>

<p align="center">
  <img src="https://img.shields.io/badge/macOS-000000?logo=apple&amp;logoColor=white" alt="macOS">
  <img src="https://img.shields.io/badge/Windows-0078D6" alt="Windows">
</p>

<p align="center">
  <a href="https://github.com/owayo/skills-sync/actions/workflows/ci.yml"><img src="https://github.com/owayo/skills-sync/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/owayo/skills-sync/releases/latest"><img src="https://img.shields.io/github/v/release/owayo/skills-sync" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License"></a>
</p>

<p align="center">
  <a href="https://apps.microsoft.com/detail/9PGDCPHHJK89"><img src="https://get.microsoft.com/images/en-us%20dark.svg" alt="Download from the Microsoft Store"></a>
</p>

<p align="center">
  <a href="README.md">English</a> |
  <a href="README.ja.md">日本語</a>
</p>
<!-- standard:badges:end -->

---

Edit `~/.claude/skills/review/SKILL.md` in Claude Code on your Mac and the change reaches `~/.agents/skills/review/SKILL.md` on your Windows PC for Codex to use. Skills Sync works without a dedicated server or Git commands.

## Features

| Task | How it works |
| --- | --- |
| Share skills across profiles | Choose from detected [sync folders](docs/usage.md#choose-sync-folders) or add your own. |
| Choose what to share | Exclude individual skills on each computer or [filter by keyword](docs/usage.md#exclude-skills-by-keyword) in the name or contents. |
| Review invisible characters | [Automatic exclusion](docs/usage.md#automatic-exclusion-of-invisible-characters) is on by default. You can allow individual trusted skills. |
| Clean up old skills | Filter by date, check locations and contents, then [delete several skills together](docs/usage.md#delete-multiple-skills). |
| Undo an edit | Pick a version to restore from [History](docs/conflicts.md). |

## Requirements

Skills Sync runs on macOS (Apple Silicon) and Windows x64. To sync across computers, run the app on both computers and make sure they can reach each other directly.

## Installation

The Windows x64 edition will be available from the [Microsoft Store](https://apps.microsoft.com/detail/9PGDCPHHJK89) after certification.

On Apple silicon Macs, you can install Skills Sync with [Homebrew](https://github.com/owayo/homebrew-skills-sync).

```sh
brew install --cask owayo/skills-sync/skills-sync
```

Apple has not notarized the Mac app. If macOS blocks it on first launch, see [Apple’s guidance](https://support.apple.com/en-us/102445).

### Download from GitHub Releases

<!-- standard:install:start -->
Download the file for your system from **Assets** on the [latest GitHub release](https://github.com/owayo/skills-sync/releases/latest). Open the installer or extract the archive, then launch the app. Each release also includes `SHA256SUMS-<version>.txt` for checking the downloads.

| Platform | Download |
|---|---|
| macOS (Apple Silicon) | `skills-sync-<version>-aarch64-apple-darwin.tar.gz` |
| macOS (Apple Silicon) | `skills-sync-<version>-macos-arm64.pkg` |
| Windows (x86_64) | `skills-sync-<version>-x86_64-pc-windows-msvc.zip` |
| Windows (x86_64) | `skills-sync-<version>-windows-x64-setup.exe` |
<!-- standard:install:end -->

After installation, open Skills Sync from Applications on macOS or the Start menu on Windows. If you downloaded an archive, see [how to launch the extracted app](docs/configuration.md#installer-options).

Both installers are unsigned. Apple has not notarized the macOS package.

## Quickstart

The first sync merges the skills in the selected folders. **After that, edits and deletions travel in both directions.**

If you replace a folder inside a skill with a file of the same name, Skills Sync defers the replacement wherever the folder still contains [files that stay local](docs/usage.md#files-and-limits).

1. Open **Sync folders → Add or edit** on each computer. Skills Sync selects `~/.claude/skills` by default. It also selects `~/.agents/skills` and `~/.codex/skills` when they exist.
2. Choose the folders to sync and select **Apply selection**. For example, to share `~/Tools/skills/review/SKILL.md`, choose `~/Tools/skills`.
3. Before starting, open **Manage skills** and [turn off the switch](docs/usage.md#exclude-skills) for any skill you want to keep local.

### Sync on one computer

With at least two folders selected, choose **Sync on this computer only → Start syncing**. You don’t need a join key. To sync with other computers later, open **Connections** and [join a group](docs/configuration.md#switch-sync-modes-or-groups).

### Sync across computers

**Anyone with the join key can read, modify, or delete skills, including scripts.** Only add computers you control.

1. On the first computer, select **Create a new group**. Note the group number and select **Start syncing**.
2. Select **Sync status → Copy join key**. Transfer the key to the second computer through a trusted channel.
3. On the second computer, copy the key to the clipboard and select **Paste join key and join**. If the group numbers match, select **Start syncing**.
4. Under **Sync status → Devices in this group**, look for the other computer marked **Connected**. If it’s missing, check the [connection settings](docs/configuration.md#connection-settings).

## Usage

Open **Manage skills** to check [locations and modification times](docs/usage.md#find-copies-and-modification-times). Select **Preview** to read the copy of `SKILL.md` at each location.

Skills Sync compares [skills with the same name](docs/conflicts.md#how-same-name-skills-sync) file by file. By default, if two copies of a file conflict on the first sync, that skill waits for review. Open **History** to [choose a version of the entire skill](docs/conflicts.md#choose-a-complete-skill-after-a-conflict).

**Syncing continues when you close the window.** Use the [menu bar or tray icon](docs/configuration.md#use-the-tray-icon) to pause syncing or quit. You can also [run without the tray](docs/headless.md).

## Configuration

Skills Sync starts at login by default. Open **Settings** to change [Start at login](docs/configuration.md#start-at-login) or [Language](docs/configuration.md#language).

**Skills Sync stores settings and the join key in plain text in `~/.skills-sync/settings.json`.** Do not copy the [settings and history folder](docs/configuration.md#settings-and-history-on-disk) to another computer.

Read the [privacy policy](docs/privacy.md) for details about data storage and sharing.

See the [development guide](docs/development.md) to build from source or run the tests.

## License

<!-- standard:license:start -->
[MIT](LICENSE)
<!-- standard:license:end -->
