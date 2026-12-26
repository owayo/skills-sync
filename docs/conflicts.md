# Sync conflicts and version history

[Back to README](../README.md) · [日本語](conflicts.ja.md)

## Restore an earlier file

Open History and find the version of the file you want to restore. If the current file still exists, select Compare to review the changes. Resume sync if paused, then select Restore. For an excluded skill, [include it in sync](usage.md#exclude-skills) first.

You can also use Restore when History lists individual files from a conflict.

If sync stops before an edit reaches another folder and you edit the older copy there, Skills Sync treats the edits as independent when it resumes. If Safe mode asks you to choose a version, review both copies first.

## Choose a complete skill after a conflict

History groups all files that conflicted in the same skill during one sync. **Skills Sync waits for your choice before writing or transferring that skill.** Other skills keep syncing, and non-overlapping changes can still merge automatically.

1. Select Show conflicts only in Sync status or History, then select Choose version for the skill.
2. Check the folder or computer name and file count. Select Review changes to see additions, changes, and removals.
3. With sync enabled, select Use this version to apply the entire skill across all destinations. **Synced files absent from that version will be removed.** You can choose the previous state again in History.

### Read the changes

Compare shows removed (−) and added (+) lines when both files are UTF-8 text and each fits within 256 KiB and 4,096 lines.

You can compare modification times for the whole skill and individual files. A warning appears if you select an older file. Clock differences and file copies can affect the times recorded on the source computers, so those times never decide which version wins.

## How same-name skills sync

If computers A and B both have a skill named `review`, Skills Sync reconciles changes by relative file path. The same rules apply to multiple sync folders on one computer.

| Situation | What both computers get |
| --- | --- |
| Both start with identical contents in `review/SKILL.md` | One copy of the same file in each location. |
| On first sync, only A has `review/guide.md` and only B has `review/checklist.md` | Both files. Each computer receives the file it was missing. |
| The two copies of `review/SKILL.md` differ on first sync | By default, choose between the two complete skills in History. |
| A edits the introduction of a synced `review/SKILL.md` and B edits an example at the end | Both edits are merged automatically if they share a verified base and the changes do not overlap. |
| A and B rewrite the same line differently | By default, choose either complete skill in History. Skills Sync never inserts conflict markers. |
| Only A edits a synced file, or B edits it after receiving A’s change | A’s version in the first case, B’s subsequent version in the second. |
| A edits `review/SKILL.md` and B edits `review/guide.md` | Both edits, since the paths differ. |
| A deletes a previously synced file | If B left it untouched, the deletion propagates. If B independently edited that file before receiving the deletion, both computers keep the edited version. |

Line endings stay local. If UTF-8 text differs only in its use of LF and CRLF, each folder keeps its own copy without a history entry or conflict. Text edits, blank lines, adding or removing a final newline, binary changes, and executable bit changes still sync.

When you add a sync folder later, Skills Sync treats a different copy of an existing file as an initial import. Finding the same content in multiple folders still counts as an import.

### Automatic merge requirements

Automatic merging applies to non-executable UTF-8 `.md`, `.markdown`, and `.txt` files. Each input and the result must fit within 256 KiB and 4,096 lines.

Skills Sync compares line changes against a shared base when both versions identify it and a verified copy is available in local History. It treats the front matter of `SKILL.md` as a single unit. History labels replaced inputs “Before auto-merge”.

## Review changes before overwriting a skill

Choose **Settings → Conflicts and overwrites**. If “Ask before resolving conflicts” was on, the app keeps “Always ask”. Otherwise it starts in Safe mode.

| Mode | Behavior |
| --- | --- |
| Automatic | Edits take priority over initial imports. For equally ranked conflicts, the greater hexadecimal BLAKE3 content hash wins. |
| **Safe (default)** | Review conflicting imports, edits whose order is unclear, and possible rollbacks listed below. An independent edit survives a concurrent deletion. |
| Always ask | Review everything covered by Safe mode and all remaining conflicts, including edits that overlap with deletions. |

Safe mode also pauses an otherwise ordered edit when any of these conditions apply.

- The file matches an earlier version of the same path in History, ignoring LF and CRLF differences.
- The source modification time is at least 24 hours earlier than the current version’s.
- A `SKILL.md` of at least 256 bytes shrinks to half its size or less.
- A skill loses at least two files and half or more of its file count.

Choosing or restoring a version in History counts as a new edit. Every mode pauses overwrites of uncertain origin from older sync records and conflicts where a shared revision has different contents.

If the computers use different settings, the stricter setting applies. Pending choices and the reasons for review remain in History across restarts and settings changes.

## Deletion approval

Whole-skill deletions follow a separate rule. Deleting at least 10 files and more than 20% of all files in one batch requires approval. Syncing stops if a previously configured folder disappears.
