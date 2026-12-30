# Skills Sync privacy policy

[日本語](privacy.ja.md) · Updated December 30, 2026

Skills Sync is a desktop app published by owayo. It works without an account. The app does not send your skills, usage statistics or diagnostic reports to owayo. It has no ads or analytics.

## On your computer

Skills Sync looks for skill folders and reads the files in the folders you select. It uses file names, contents and version information to compare copies, apply edits and deletions, and let you review or restore earlier versions. Skills can include scripts, reference files and personal information. Review them before enabling sync.

By default, the app keeps settings, folder paths, an optional peer address and the group join key in plain text in `~/.skills-sync/settings.json`. It stores a device ID in `ledger.json` and keeps version records and copies of files under `~/.skills-sync/`. Protect that directory. Old versions can remain there after you delete a skill.

## When you connect computers

In local-only mode, Skills Sync does not look for or contact other computers. In group mode, it broadcasts a discovery token derived from the join key and device ID. Other devices on the network can see this token and the source IP address. The broadcast contains neither the key itself nor your files.

Group members exchange computer names, device IDs, file paths relative to the sync folder, version information and file contents over a direct, encrypted connection. There is no relay server. Anyone with the join key who can reach your computer can read, change or delete shared skills. Only share the key with computers you control. When you copy or paste a key or an address, the system clipboard may retain it.

## Your choices

You can exclude skills or pause syncing. Closing the window leaves the app running. Switch to local-only sync to clear the saved join key and peer address. This leaves files and history in place.

To remove local app data, turn off Start at login, quit the app from the tray or menu bar, and delete the [settings and history folder](configuration.md#settings-and-history-on-disk). This permanently removes local recovery copies. Manage the original skill folders and copies on other computers separately. Uninstalling alone may leave data on disk.

## Contact

To report a vulnerability, use the [private reporting instructions](../SECURITY.md).

For privacy questions, use [GitHub Issues](https://github.com/owayo/skills-sync/issues). Posts are public. Do not include keys, private paths, file contents or other personal information. [GitHub](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement) and the [Microsoft Store](https://privacy.microsoft.com/en-us/privacystatement) handle information about use of their services under their own privacy policies.
