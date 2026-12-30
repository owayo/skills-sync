# Connections and app settings

[Back to README](../README.md) · [日本語](configuration.ja.md)

## Connection settings

The join key authenticates the group. Both computers need a direct network connection. Ethernet and VPN connections work if they allow the traffic. The computers can be on different Wi-Fi networks. Skills Sync has no relay server or NAT traversal.

Automatic discovery uses IPv4 broadcasts on UDP 43761. Transfers use TCP 43761 with [Noise NNpsk0](https://noiseprotocol.org/noise.html) encryption. If discovery fails, copy the other computer's IPv4 address and select Connections → Paste IP and connect. You can specify one address in a private, link-local, or shared address range.

Both computers must be running Skills Sync at the same time to exchange changes. Offline edits sync when they reconnect. The app batches file notifications and periodically scans for missed changes.

If you see **Update required**, make sure both computers run compatible builds. Skills Sync stops before exchanging file lists with a computer that handles conflicts differently, even if both apps show the same version number. Other computers continue syncing.

## Switch sync modes or groups

If you already sync locally, open **Connections** to create a group or paste a join key. Follow the [steps for syncing across computers](../README.md#sync-across-computers).

**Anyone with the key can read, modify, or delete skills, including scripts.** Only add computers you control. If the key leaks, create a new group in Connections and use the new key to rejoin from trusted computers. Switching groups preserves local skills and change history.

**If you already use a group, your local folders also sync automatically**, even when the other computers are offline. To stop syncing with other computers, select “Sync on this computer only” in Connections and confirm. This removes the saved join key and manual IP address. Copy the key first if you plan to rejoin. Your files and history stay on this computer.

Local sync skips device discovery and network connections. Exclusions, exceptions, history, and deletion approval work the same way as in a group.

## Start at login

The “Start at login” switch is on by default. You can find it on the initial screen and in Settings. Starting sync for the first time registers the app to run in the background when the current user signs in. It uses a [LaunchAgent](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html) on macOS and the [per-user Run key](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys) for the Windows installer and portable builds.

The Microsoft Store edition uses a [Windows startup task](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptask). If you disabled it in Windows, re-enable Skills Sync under **Settings → Apps → Startup**. When switching editions, first turn off automatic startup in the old copy.

After reinstalling or moving Skills Sync, open the copy you want to use and go to Settings. If “Start at login” says “Not registered”, turn the switch on to register this copy. If a copy in another location is registered, the switch appears off. Skills Sync replaces that registration only when you turn the switch on for this copy.

Turn the switch off to stop launching at login. To stop syncing now, choose “Pause”. The pause persists across logins.

## Use the tray icon

Syncing continues when you close the window. Use the three-layer icon in the macOS menu bar or Windows notification area to check status, pause or resume syncing, or rescan folders.

| Icon | Meaning |
| --- | --- |
| Layers light up from top to bottom | The app is applying changes or exchanging updates. Even a short transfer shows one full cycle. Routine checks with no changes leave the icon still. |
| Pause symbol | Syncing is paused. |
| Exclamation mark | An error occurred, a conflict needs review, or a deletion needs approval. |

Choose “Open Skills Sync” to reopen the window. Once you’ve set up sync, choose “Open sync history” to go directly to History, even while syncing is paused. Choose “Quit Skills Sync” to exit. On macOS, you can also press `⌘` + `Q` while the window is open.

To sync without a window or tray icon, see [Run without the tray](headless.md).

## Language

In Settings, set Language to Auto, 日本語, or English. Auto uses the first supported language in your system preferences and falls back to English. The choice takes effect immediately and stays on this computer. It does not translate the contents of your skills.

## Settings and history on disk

**Skills Sync stores settings and the join key in plain text in `~/.skills-sync/settings.json`.** It loads those settings at the next launch. In that directory, `ledger.json` holds version information and `objects/` stores copies by content. Do not copy this directory to another computer.

When history exceeds 2,048 entries or 100,000 file references, the app keeps up to 1,024 recent entries in the active index and moves older index entries to `archive/`. Stored data is not deleted automatically. Monitor available disk space.

## Homebrew

On an Apple Silicon Mac, use the [Skills Sync cask](https://github.com/owayo/homebrew-skills-sync) to install the app in Applications.

```bash
brew install --cask owayo/skills-sync/skills-sync
```

## Installer options

During an update, the installer closes the copy of Skills Sync at the installation path before replacing it. It force-quits the app if it stops responding.

The macOS package installs to `/Applications/Skills Sync.app`. The Windows installer uses `%LOCALAPPDATA%\Programs\Skills Sync`.

To open the app after installation, select “Open Skills Sync after installation” on the Installation Type screen on macOS, or leave the launch checkbox selected on the Windows finish screen. The window title bar shows the running version.

Both installers are unsigned. You can compare the file's SHA-256 digest with `SHA256SUMS-<version>.txt` in the same release. Apple has not notarized the macOS package. If macOS blocks it, see [Apple's guidance](https://support.apple.com/en-us/102445).

On Windows, launch Skills Sync from the Start menu. Uninstalling it through Installed apps leaves your skill folders, settings, and history in place.

For a portable copy, extract the `.tar.gz` and open `Skills Sync.app` on macOS, or extract the `.zip` and run `skills-sync.exe` on Windows.
