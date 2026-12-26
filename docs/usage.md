# Sync folders and skill management

[Back to README](../README.md) · [日本語](usage.ja.md)

## Choose sync folders

Skills Sync looks for profiles each time you open Sync folders → Add or edit. On Windows, `~` refers to your user home directory.

| Source | Folders |
| --- | --- |
| Selected by default | `~/.claude/skills` for [Claude Code](https://code.claude.com/docs/en/skills). For [Codex](https://developers.openai.com/codex/skills/), each existing directory is selected (`~/.agents/skills` and `~/.codex/skills`). |
| Additional profiles | The `skills` folder in each `.claude-*`, `.codex-*`, or `.agents-*` profile under your home directory, and under existing directories named by `CLAUDE_CONFIG_DIR` or `CODEX_HOME` |
| Custom folders | Choose “Add folder” to browse, or “Paste path” to paste an absolute path or one starting with `~/`. |

Select the folder that contains the skills, then choose **Apply selection**. For example, to sync `~/Tools/skills/review/SKILL.md`, select `~/Tools/skills`.

All selected folders share the same set of skills. For example, selecting `~/.claude-work/skills` and `~/.codex-home/skills` puts each skill in both folders. If a selected profile has no `skills` directory, the app creates one when syncing starts.

Unchecking a folder stops syncing that location and leaves existing copies in place. Multiple links to the same directory count as one location. Sync folders cannot be nested.

The settings and history folder (`~/.skills-sync`), its ancestors, and its subfolders cannot be sync folders. If the app detects an overlap, it stops and keeps the previous sync records intact.

If a skill already exists in several folders, see [How same-name skills sync](conflicts.md#how-same-name-skills-sync).

## Files and limits

Each sync folder contains skills in the form `<skill-name>/SKILL.md` and their supporting files. A nested file such as `<skill-name>/examples/SKILL.md` counts toward its parent skill’s file total.

If you delete `SKILL.md`, edits and deletions to previously synced supporting files still sync from that location. New files stay local until you restore `SKILL.md`.

The following items stay local.

| Excluded items | Names or conditions |
| --- | --- |
| At any depth | Dot-prefixed names such as `.system`, `.trash`, and `.ruff_cache`, plus `node_modules`, `__pycache__`, `target`, `__MACOSX`, `$RECYCLE.BIN`, and `System Volume Information` |
| Directly under a sync folder | [Claude Code reserved names](https://code.claude.com/docs/en/skills) `synced`, `anthropic-skills`, and names starting with `anthropic-skills:`, plus unmanaged folders and links to skill folders |
| Other files | Some private keys and temporary files. The app cannot detect every sensitive file. |

The app reports errors for links inside skills, incompatible names, and name collisions. Files can be up to 512 MiB each and 8 GiB in total. Transfers use chunks of up to 60 KiB. The file list can hold 50,000 entries including deletion records, and transfer metadata is limited to 16 MiB.

For example, if you replace the folder containing `review/guide/intro.md` with a single file named `review/guide`, the change also applies to the other copies. If a destination folder contains a local file such as `.local`, Skills Sync defers the replacement. Move any local files you want to keep outside the sync folder, then scan again.

## Exclude skills

Open Manage skills from the home screen or Sync status. The switch on each row shows whether a skill is “Included” (on) or “Excluded” (off). Changes are saved immediately and the list stays open.

To change several skills at once, check the boxes on the left and choose “Exclude” or “Include”. Use “Select all visible” to check every search result, including rows below the fold. Selections persist across searches and bulk actions include hidden selections. Choose “Clear” to uncheck every row.

Turn on “Hide excluded” next to “Refresh” to hide excluded skills and clear their checkboxes. Turn it off to show them again. This computer remembers your choice across restarts.

The “Excluded” view in the sidebar always lists excluded skills, even when hidden from the main list. You can remove a manual exclusion here even if the skill no longer has a local copy.

Exclusions apply to all selected folders on this computer. Manual exclusions match the entire folder name directly under the sync folder, ignoring case. Excluding `review` also excludes `Review`, but `review-extra` still syncs.

During sync, Skills Sync skips the contents of manually excluded skills. If another app locks an excluded `SKILL.md`, other skills still sync. The skill manager reads the file to show which rules match.

For excluded skills, this computer stops sending, receiving, and copying files between folders. Files and history stay on each computer. Other computers continue syncing with one another.

## Automatic exclusion of invisible characters

**Settings → Automatically exclude skills with invisible characters** is on by default for new installations and upgrades. A locked, built-in rule appears first under **Manage skills → Exclusion rules**. You cannot edit or delete this row.

Skills Sync checks skill names, file paths, `SKILL.md`, and supporting UTF-8 text files. A match in any copy excludes the whole skill on this computer. Existing files stay in place. Incoming files are checked in temporary storage before the skill is copied to your folders.

The rule uses [Unicode 17.0 Default_Ignorable_Code_Point](https://www.unicode.org/Public/17.0.0/ucd/DerivedCoreProperties.txt). It covers zero-width characters, bidirectional controls, tags, and variation selectors. It allows ordinary spaces, tabs, line breaks, and a single UTF-8 byte order mark at the start of a file. Some emoji sequences use these characters intentionally and can trigger the rule.

After reviewing a trusted skill, turn on its switch under **Manage skills → Excluded**. This makes it an [exception to all rules](#sync-a-skill-that-matches-a-rule) on this computer. Removing the exception restores filtering.

Turning off this setting can spread hidden instructions and expose an AI assistant to [prompt injection](https://cheatsheetseries.owasp.org/cheatsheets/LLM_Prompt_Injection_Prevention_Cheat_Sheet.html). Review the warning and select “Turn off” to remove the built-in rule. “Cancel” leaves it enabled. Only use trusted skills even when the filter is on.

## Exclude skills by keyword

In the Manage skills sidebar, choose “Exclusion rules” → “Add rule”. Enter a keyword and choose where to look for it. The list below the form previews skills that match the rule you’re adding or editing. Review the matches, then select “Add”. The default, “Skill name or SKILL.md”, checks both fields. For example, `draft` excludes a skill named `Draft-review` and a skill named `review` whose `SKILL.md` contains `draft`. You can also choose “Name only” or “SKILL.md only”.

Rules also apply to new and edited skills. A partial match on any rule excludes the whole skill, regardless of case. Text rules search the entire `SKILL.md`, including its front matter. If any local copy matches, the rule covers all copies of that skill on this computer.

The matching field and keyword appear below the skill name. Select them or choose “Edit” next to a saved rule to change its search field or keyword. Select “Save changes” to apply the rule on this computer. “Back to skills” restores your previous filters. Removing a rule keeps the skill files, other rules and manual exclusions in place.

To check incoming skills against text rules, this computer temporarily receives their `SKILL.md` files. Older peers that cannot send those files first may also send other files temporarily. The app keeps excluded content out of your sync folders. Keywords stay on this computer.

## Sync a skill that matches a rule

To keep the `draft` rule but sync `draft-review`, open **Manage skills → Excluded** and turn on the switch for `draft-review`. Its status changes from “Excluded by rule” to “Exception”. The rule still applies to other skills.

- **When adding or editing a rule**, check “Exception” beside any matching skill you want to sync. “Add” or “Save changes” applies your edits only to skills still in the preview.
- **To include several skills**, select them in the skill list and choose “Include”. If any match a rule, review the list and confirm which skills will sync.
- **To undo an exception**, open “Exceptions” and turn off the switch. If a rule still matches, it excludes the skill again. If no rule matches, choose “Remove exception” to keep syncing under the normal rules.

Exceptions apply to all copies with the same folder name on this computer. Making an exception clears any manual exclusion for that name. **The skill will sync even if it matches a rule you add later.** Removing a rule or a local copy keeps the exception for that name until you remove it.

## Find copies and modification times

Open Manage skills from the sync folders panel on the initial screen or from the sidebar after setup. Skills with the same name share one row. Each location shows its file count and the most recent modification time across `SKILL.md` and the supporting files eligible for sync.

Next to the search box, choose “Name”, “Newest first”, or “Oldest first”. For skills in multiple locations, the latest timestamp appears in green and determines both the sort order and the date filter. Click a path to open that folder. Locations, file counts, and timestamps update automatically after sync applies changes. Select “Refresh” to check them manually.

To find skills that have gone unchanged for a while, choose 1, 3, 6, or 12 months under Last updated in the sidebar. Use ＋ or − to adjust by one month. The list includes skills last modified on or before the displayed date. For example, choosing three months on May 31 includes updates through the last day of February.

You can use the date filter with a name search or in the “Selected” and “Excluded” views. Select “Reset” to clear just the date filter.

## Preview SKILL.md

Choose “Preview” on a skill's row to read its `SKILL.md` in a separate window. You can keep searching and selecting skills in the list. Previewing another skill reuses the same window.

The preview starts with the location that has the most recent timestamp in the list. Choose a path at the top to read another copy or click “Open” beside it to open its folder.

Choose “Source” to read the raw Markdown. After an external edit, choose “Refresh” to reload the file. Both views show up to the first 256 KiB. Press `Esc` in the preview to close just that window.

## Delete multiple skills

In Manage skills, check the skills to remove. Choose “Delete…” to review all selected skills and their locations, including those hidden by the current filter. Deletion is disabled if the selection includes skills marked “Unknown location”.

Check the count on the confirmation button, such as “Delete 2 skills”. Selecting it moves each entire local skill folder, including files excluded from sync, to `.skills-sync-trash/<batch-id>/` under its sync folder. This holding area stays local. To undo the deletion, move the skill folder back to its original location.

Deletions of synced skills reach other computers. If syncing is paused, the changes propagate when you resume. Deleting an excluded skill keeps the local exclusion rule and leaves copies on other computers intact.
