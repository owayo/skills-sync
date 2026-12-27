use super::*;
use crate::model::{
    Blob, Catalog, ReviewReason, SkillConflict, Source, Tree, skill_files, skill_range, text,
};
use gpui::{ListAlignment, ListState, Task, list};
use std::{
    cell::RefCell,
    path::Path,
    rc::Rc,
    sync::{Arc, Weak},
};

#[derive(Default)]
pub(super) struct History {
    conflicts_only: bool,
    comparison: Option<Comparison>,
    review: Option<SkillReview>,
}

#[derive(Clone)]
pub(super) enum Choice {
    Open(Arc<SkillConflict>),
    Preview(usize),
    Offset(usize),
    Close,
}

struct SkillReview {
    event: Arc<SkillConflict>,
    current: Arc<Tree>,
    summaries: Vec<CopySummary>,
    preview: Option<SkillPreview>,
    offset: usize,
    check: RefCell<ReviewCheck>,
}

struct CopySummary {
    modified: Option<u64>,
    current: bool,
}

#[derive(Default)]
struct ReviewCheck {
    catalog: Weak<Catalog>,
    history: Weak<Vec<Backup>>,
    same_files: bool,
    available: bool,
}

struct SkillPreview {
    index: usize,
    paths: Vec<String>,
    added: usize,
    removed: usize,
}

impl SkillPreview {
    fn new(index: usize, current: &Tree, target: &Tree) -> Self {
        // 両方のマップはパス順。削除を挟みながら、差分のある行だけを残す。
        let mut before = current.iter().peekable();
        let mut paths = Vec::new();
        let (mut added, mut removed) = (0, 0);
        for (path, after) in target {
            while let Some((deleted, _)) = before.next_if(|(p, _)| *p < path) {
                paths.push(deleted.clone());
                removed += 1;
            }
            match before.next_if(|(p, _)| *p == path) {
                Some((_, old)) if old == after => continue,
                None => added += 1,
                _ => {}
            }
            paths.push(path.clone());
        }
        removed += before.len();
        paths.extend(before.map(|(path, _)| path.clone()));
        Self {
            index,
            paths,
            added,
            removed,
        }
    }
}

impl SkillReview {
    fn new(event: Arc<SkillConflict>, report: &Report) -> Self {
        let current = skill_files(&report.catalog, &event.name);
        let summaries = event
            .copies
            .iter()
            .map(|copy| CopySummary {
                modified: copy.modified.values().copied().max(),
                current: event.pending.is_none() && copy.files == current,
            })
            .collect();
        Self {
            event,
            current: Arc::new(current),
            summaries,
            preview: None,
            offset: 0,
            check: RefCell::new(ReviewCheck {
                catalog: Arc::downgrade(&report.catalog),
                same_files: true,
                ..Default::default()
            }),
        }
    }

    // 報告が保持する版が変わったときだけ、比較元と保留状態を再確認する。
    // 古いカタログや履歴全体はプレビューのために保持しない。
    fn is_current(&self, report: &Report) -> bool {
        let mut check = self.check.borrow_mut();
        let catalog = Arc::downgrade(&report.catalog);
        if !check.catalog.ptr_eq(&catalog) {
            check.same_files = report
                .catalog
                .range(skill_range(&self.event.name))
                .filter_map(|(path, v)| Some((path, v.value.as_ref()?)))
                .eq(self.current.iter());
            check.catalog = catalog;
        }
        let history = Arc::downgrade(&report.history);
        if !check.history.ptr_eq(&history) {
            let mut events = report
                .history
                .iter()
                .filter_map(|entry| entry.skill.as_ref());
            check.available = events.clone().any(|event| Arc::ptr_eq(event, &self.event))
                && !events.any(|event| {
                    event.pending.is_some()
                        && event.name == self.event.name
                        && event.id != self.event.id
                });
            check.history = history;
        }
        check.same_files && check.available
    }

    // 初回スキャンでは、比較できる同期済みの版がないことがある。
    fn baseline(&self) -> &Tree {
        if self.event.pending.is_some()
            && self.current.is_empty()
            && let Some(copy) = self.event.copies.first()
        {
            return &copy.files;
        }
        &self.current
    }
}

fn history_hash(hash: &str) -> &str {
    if crate::model::valid_hash(hash) {
        &hash[..8]
    } else {
        "—"
    }
}

fn source_time(seconds: Option<u64>) -> String {
    use chrono::{DateTime, Local};
    use std::time::{Duration, UNIX_EPOCH};
    let Some(seconds) = seconds.filter(|s| *s <= 253_402_300_799) else {
        return t!("conflict.unknown").into_owned();
    };
    DateTime::<Local>::from(UNIX_EPOCH + Duration::from_secs(seconds))
        .format(&t!("date.long"))
        .to_string()
}

struct Comparison {
    backup: Backup,
    current: Blob,
    content: Content,
}

enum Content {
    Loading { _task: Task<()> },
    Unavailable,
    Ready(ListState, Rc<Vec<String>>),
}

fn changes(objects: &Path, current: &Blob, saved: &Blob) -> Option<Vec<String>> {
    let before = text::read(objects, current)?;
    let after = text::read(objects, saved)?;
    let patch = diffy::create_patch(&before, &after).to_string();
    // 凡例には選択中の言語で比較する二つの版を表示する。
    Some(patch.lines().skip(2).map(str::to_owned).collect())
}

impl History {
    pub(super) fn new(conflicts_only: bool) -> Self {
        Self {
            conflicts_only,
            ..Default::default()
        }
    }

    pub(super) fn choose(&mut self, choice: Choice, report: &Report) {
        self.comparison = None;
        match choice {
            Choice::Open(event) => {
                self.review = Some(SkillReview::new(event, report));
            }
            Choice::Preview(index) => {
                if let Some(review) = &mut self.review
                    && let Some(copy) = review.event.copies.get(index)
                {
                    if review.preview.as_ref().is_none_or(|p| p.index != index) {
                        review.preview =
                            Some(SkillPreview::new(index, review.baseline(), &copy.files));
                    }
                    review.offset = 0;
                }
            }
            Choice::Offset(offset) => {
                if let Some(review) = &mut self.review {
                    review.offset = offset;
                }
            }
            Choice::Close => self.review = None,
        }
    }

    pub(super) fn compare(
        &mut self,
        backup: Backup,
        report: &Report,
        layout: &Layout,
        cx: &mut Context<Screen>,
    ) {
        let Some(current) = self
            .review
            .as_ref()
            .filter(|review| backup.skill.as_ref() == Some(&review.event))
            .and_then(|review| review.baseline().get(&backup.path).cloned())
            .or_else(|| {
                report
                    .catalog
                    .get(&backup.path)
                    .and_then(|v| v.value.clone())
            })
        else {
            return;
        };
        if self
            .comparison
            .take()
            .is_some_and(|c| c.backup == backup && c.current == current)
        {
            return;
        }
        let objects = layout.data.join("objects");
        let before = current.clone();
        let saved = backup.blob.clone();
        let read = cx.background_spawn(async move { changes(&objects, &before, &saved) });
        let task = cx.spawn(async move |this, cx| {
            let lines = read.await;
            let _ = this.update(cx, |screen, cx| {
                if let Ok(app) = &mut screen.0
                    && let Some(c) = &mut app.history.comparison
                {
                    c.content = match lines {
                        Some(lines) => Content::Ready(
                            ListState::new(lines.len(), ListAlignment::Top, px(80.)),
                            Rc::new(lines),
                        ),
                        None => Content::Unavailable,
                    };
                    cx.notify();
                }
            });
        });
        self.comparison = Some(Comparison {
            backup,
            current,
            content: Content::Loading { _task: task },
        });
    }
}

impl Content {
    fn panel(&self) -> Div {
        match self {
            Self::Loading { .. } => label(t!("preview.loading"), 13., MUTED),
            Self::Unavailable => label(t!("history.unavailable"), 13., MUTED),
            Self::Ready(_, lines) if lines.is_empty() => label(t!("history.same"), 13., MUTED),
            Self::Ready(state, lines) => {
                let lines = lines.clone();
                let height = (lines.len() as f32 * 22.).clamp(92., 300.);
                stack()
                    .gap_2()
                    .child(label(t!("history.legend"), 13., MUTED))
                    .child(
                        list(state.clone(), move |i, _, _| {
                            let line = &lines[i];
                            let (bg, fg) = match line.as_bytes().first() {
                                Some(b'+') => (0xdff6ee, 0x065348),
                                Some(b'-') => (0xffeee9, 0x91301d),
                                Some(b'@') => (0xe5ebf2, MUTED),
                                _ => (BG, INK),
                            };
                            label(line.clone(), 13., fg)
                                .font_family(if cfg!(windows) { "Consolas" } else { "Menlo" })
                                .bg(rgb(bg))
                                .px_3()
                                .min_h(px(21.))
                                .w_full()
                                .into_any_element()
                        })
                        .h(px(height))
                        .w_full(),
                    )
            }
        }
    }
}

impl Dashboard {
    fn skill_conflict(
        &self,
        i: usize,
        backup: &Backup,
        event: &Arc<SkillConflict>,
        cx: &Context<Screen>,
    ) -> Div {
        let review = self
            .history
            .review
            .as_ref()
            .filter(|r| Arc::ptr_eq(&r.event, event));
        let status = if event.pending.is_some() {
            t!("conflict.pending")
        } else if event.selected.is_some() {
            t!("history.resolved")
        } else {
            t!("history.skill")
        };
        let mut header = row().gap_3().child(
            stack()
                .flex_1()
                .min_w_0()
                .child(bold(event.name.clone(), 15., INK).truncate())
                .child(label(
                    format!("{status}    ·    {}", elapsed(backup.when)),
                    13.,
                    if event.selected.is_some() {
                        TEAL
                    } else {
                        0x993b26
                    },
                )),
        );
        let panel = stack().gap_3().border_t_1().border_color(rgb(LINE)).pt_3();
        if self.settings.excluded_skills.matches(&backup.path) {
            return panel.child(header.child(label(t!("history.excluded"), 13., MUTED)));
        }
        let (title, choice) = if review.is_some() {
            (t!("common.cancel"), Choice::Close)
        } else if !self.settings.enabled {
            (t!("history.preview"), Choice::Open(event.clone()))
        } else {
            (t!("history.choose"), Choice::Open(event.clone()))
        };
        header = header.child(clickable(
            ("choose", i),
            button_body(title, "history", false),
            Action::Choose(choice),
            cx,
        ));
        let mut panel = panel.child(header);
        if event.pending.is_some()
            && let Some(reason) = backup.reason
        {
            let detail = match reason {
                ReviewReason::Concurrent => t!("conflict.reason_concurrent"),
                ReviewReason::DeleteEdit => t!("conflict.reason_delete_edit"),
                ReviewReason::Import => t!("conflict.reason_import"),
                ReviewReason::Older => t!("conflict.reason_older"),
                ReviewReason::Shorter => t!("conflict.reason_shorter"),
                ReviewReason::FewerFiles => t!("conflict.reason_fewer"),
                ReviewReason::Previous => t!("conflict.reason_previous"),
                ReviewReason::UnknownOrigin => t!("conflict.reason_unknown"),
                ReviewReason::Divergent => t!("conflict.reason_divergent"),
            };
            panel = panel.child(label(detail, 13., MUTED));
        }
        let Some(review) = review else { return panel };
        if !review.is_current(&self.report) {
            return panel.child(label(t!("error.skill_changed"), 13., 0x993b26));
        }
        if event.pending.is_some() && review.current.is_empty() {
            panel = panel.child(label(t!("conflict.baseline"), 13., MUTED));
        }
        for (index, copy) in event.copies.iter().enumerate() {
            let (symbol, source) = match &copy.source {
                Source::Folder(root) => (
                    "folder",
                    folders::display(&self.layout.home, &root.join(&event.name)),
                ),
                Source::Computer(name) => {
                    ("desktop", t!("history.computer", name = name).into_owned())
                }
                Source::Synced => ("history", t!("history.synced").into_owned()),
                Source::BeforeChoice => ("history", t!("history.before").into_owned()),
            };
            let selected = review.preview.as_ref().is_some_and(|p| p.index == index);
            let files = if copy.files.is_empty() {
                t!("history.deleted").into_owned()
            } else {
                counted!("skills.files", copy.files.len())
            };
            let mut line = row()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(rgb(if selected { TEAL } else { LINE }))
                .bg(rgb(if selected { 0xeaf9f5 } else { WHITE }))
                .child(icon(symbol, 17., TEAL))
                .child(
                    stack()
                        .flex_1()
                        .min_w_0()
                        .child(bold(source, 13., INK))
                        .child(label(files, 12., MUTED))
                        .child(label(
                            t!(
                                "conflict.skill_time",
                                time = source_time(review.summaries[index].modified)
                            ),
                            12.,
                            MUTED,
                        )),
                );
            if event.selected == Some(index) {
                line = line.child(badge(t!("history.chosen"), true));
            }
            if review.summaries[index].current {
                line = line.child(label(t!("history.current"), 12., MUTED));
            }
            panel = panel.child(clickable(
                ("variant", index),
                line.child(bold(
                    if selected {
                        t!("history.selected")
                    } else {
                        t!("history.preview")
                    },
                    13.,
                    TEAL,
                )),
                Action::Choose(Choice::Preview(index)),
                cx,
            ));
        }
        if let Some(preview) = &review.preview {
            panel = panel.child(self.skill_preview(backup, review, preview, cx));
        }
        panel
    }

    fn skill_preview(
        &self,
        backup: &Backup,
        review: &SkillReview,
        preview: &SkillPreview,
        cx: &Context<Screen>,
    ) -> Div {
        const PAGE: usize = 8;
        let index = preview.index;
        let current = review.baseline();
        let copy = &review.event.copies[index];
        let target = &copy.files;
        let paths = &preview.paths;
        let mut panel = stack().gap_2().p_3().bg(rgb(BG)).rounded_lg().child(bold(
            t!(
                "history.summary",
                added = preview.added,
                modified = paths.len() - preview.added - preview.removed,
                removed = preview.removed
            ),
            14.,
            INK,
        ));
        for (i, path) in paths.iter().enumerate().skip(review.offset).take(PAGE) {
            let (kind, color) = match (current.get(path), target.get(path)) {
                (None, _) => (t!("history.add"), TEAL),
                (_, None) => (t!("history.remove"), 0x993b26),
                _ => (t!("history.modify"), INK),
            };
            let from = if review.current.is_empty() && review.event.pending.is_some() {
                review.event.copies[0].modified.get(path).copied()
            } else {
                self.report.catalog.get(path).and_then(|v| v.modified)
            };
            let to = copy.modified.get(path).copied();
            let mut detail = stack()
                .flex_1()
                .min_w_0()
                .child(label(path.clone(), 13., INK))
                .child(label(
                    t!(
                        "conflict.file_time",
                        before = source_time(from),
                        after = source_time(to)
                    ),
                    12.,
                    MUTED,
                ));
            if from.zip(to).is_some_and(|(before, after)| after < before) {
                detail = detail.child(bold(t!("conflict.older"), 12., 0x993b26));
            }
            let mut line = row().gap_3().child(bold(kind, 12., color)).child(detail);
            if let (Some(before), Some(after)) = (current.get(path), target.get(path)) {
                let comparison = Backup {
                    path: path.clone(),
                    blob: after.clone(),
                    ..backup.clone()
                };
                let expanded = self
                    .history
                    .comparison
                    .as_ref()
                    .filter(|c| c.backup == comparison && c.current == *before);
                let title = if expanded.is_some() {
                    t!("history.collapse")
                } else {
                    t!("history.compare")
                };
                line = line.child(clickable(
                    ("skill-diff", i),
                    bold(title, 13., TEAL),
                    Action::Compare(comparison),
                    cx,
                ));
                panel = panel.child(line);
                if let Some(c) = expanded {
                    panel = panel.child(c.content.panel());
                }
            } else {
                panel = panel.child(line);
            }
        }
        if paths.len() > PAGE {
            let mut pager = row().gap_3();
            if review.offset > 0 {
                pager = pager.child(clickable(
                    "changes-back",
                    bold(t!("history.prev"), 13., TEAL),
                    Action::Choose(Choice::Offset(review.offset.saturating_sub(PAGE))),
                    cx,
                ));
            }
            if review.offset + PAGE < paths.len() {
                pager = pager.child(clickable(
                    "changes-next",
                    bold(t!("history.next"), 13., TEAL),
                    Action::Choose(Choice::Offset(review.offset + PAGE)),
                    cx,
                ));
            }
            panel = panel.child(pager);
        }
        if !self.settings.enabled {
            return panel;
        }
        panel
            .child(label(t!("history.apply_hint"), 13., MUTED))
            .child(row().justify_end().child(button(
                t!("history.apply"),
                "check",
                true,
                Action::Restore(Restore::Skill {
                    event: review.event.clone(),
                    index,
                    expected: review.current.clone(),
                }),
                cx,
            )))
    }

    pub(super) fn history_panel(&self, cx: &Context<Screen>) -> Div {
        if self.settings.configured() && !self.settings.enabled && !self.report.paused {
            return card().child(label(t!("preview.loading"), 14., MUTED));
        }
        let only = self.history.conflicts_only;
        let entries = self
            .report
            .history
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, b)| !only || b.conflict);
        let waiting = |b: &Backup| b.skill.as_ref().is_some_and(|s| s.pending.is_some());
        let entries = entries
            .clone()
            .filter(|(_, b)| waiting(b))
            .chain(entries.filter(|(_, b)| !waiting(b)));
        let total = entries.clone().count();
        let hint = if self.settings.enabled {
            t!("history.hint")
        } else {
            t!("history.paused")
        };
        let mut list = card().child(label(hint, 14., MUTED));
        if only || self.report.history.iter().any(|b| b.conflict) {
            list =
                list.child(row().child(clickable(
                    "conflicts-only",
                    row().gap_2().child(checkbox(only)).child(bold(
                        t!("history.conflicts"),
                        13.,
                        INK,
                    )),
                    Action::Conflicts(!only),
                    cx,
                )));
        }
        if total == 0 && self.report.error.is_none() {
            list = list.child(bold(t!("history.empty"), 14., INK));
        }
        if total > ROWS {
            list = list.child(self.pager(total, cx));
        }
        for (i, backup) in entries.skip(self.offset).take(ROWS) {
            if let Some(event) = &backup.skill {
                list = list.child(self.skill_conflict(i, backup, event, cx));
                continue;
            }
            let kind = if backup.conflict {
                t!("history.conflict")
            } else if backup.merged {
                t!("history.merged")
            } else {
                t!("history.previous")
            };
            let detail = format!(
                "{kind}    {}    ·    {} B    ·    {}",
                elapsed(backup.when),
                backup.blob.size,
                history_hash(&backup.blob.hash)
            );
            let mut line = row()
                .gap_3()
                .border_t_1()
                .border_color(rgb(LINE))
                .pt_3()
                .child(
                    stack()
                        .flex_1()
                        .min_w_0()
                        .child(bold(backup.path.clone(), 14., INK).truncate())
                        .child(label(
                            detail,
                            12.,
                            if backup.conflict { 0x993b26 } else { MUTED },
                        )),
                );
            if self.settings.excluded_skills.matches(&backup.path) {
                list = list.child(line.child(label(t!("history.excluded"), 13., MUTED)));
                continue;
            }
            let current = self
                .report
                .catalog
                .get(&backup.path)
                .and_then(|v| v.value.as_ref());
            let expanded = self
                .history
                .comparison
                .as_ref()
                .filter(|c| c.backup == *backup && Some(&c.current) == current);
            if current.is_some() {
                let title = if expanded.is_some() {
                    t!("history.collapse")
                } else {
                    t!("history.compare")
                };
                line = line.child(clickable(
                    ("compare", i),
                    row()
                        .gap_2()
                        .p_2()
                        .child(icon("document", 16., TEAL))
                        .child(bold(title, 13., TEAL)),
                    Action::Compare(backup.clone()),
                    cx,
                ));
            }
            if self.settings.enabled {
                line = line.child(clickable(
                    ("restore", i),
                    row()
                        .gap_2()
                        .p_2()
                        .child(icon("history", 16., TEAL))
                        .child(bold(t!("history.restore"), 13., TEAL)),
                    Action::Restore(Restore::File(backup.clone())),
                    cx,
                ));
            }
            list = list.child(line);
            if let Some(compared) = expanded {
                list = list.child(compared.content.panel());
            }
        }
        list
    }
}

#[test]
fn history_hash_handles_damaged_entries() {
    assert_eq!(history_hash(&"0123456789abcdef".repeat(4)), "01234567");
    for hash in ["", "abc", "0123456あ", &"z".repeat(64)] {
        assert_eq!(history_hash(hash), "—");
    }
}

#[test]
fn comparison_shows_what_restore_would_remove_and_add() {
    let dir = tempfile::tempdir().unwrap();
    let save = |text: &str| {
        let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
        std::fs::write(dir.path().join(&hash), text).unwrap();
        Blob {
            hash,
            size: text.len() as u64,
            executable: false,
        }
    };
    let current = save("title\ncurrent\n");
    let saved = save("title\nsaved\n");
    let lines = changes(dir.path(), &current, &saved).unwrap();
    assert!(lines.iter().any(|line| line == "-current"));
    assert!(lines.iter().any(|line| line == "+saved"));
    assert!(changes(dir.path(), &current, &current).unwrap().is_empty());
    assert!(changes(dir.path(), &current, &save("binary\0")).is_none());
    assert!(changes(dir.path(), &current, &save(&"x\n".repeat(4097))).is_none());
    assert!(changes(dir.path(), &current, &save(&"x".repeat(256 * 1024 + 1))).is_none());
    std::fs::write(dir.path().join(&saved.hash), "title\nother\n").unwrap();
    assert!(changes(dir.path(), &current, &saved).is_none());
}

#[test]
fn review_reuses_ordered_changes_and_rechecks_catalog_and_conflicts() {
    use crate::model::{SkillCopy, Version};

    let blob = |hash: &str| Blob {
        hash: hash.into(),
        size: 1,
        executable: false,
    };
    let mut files = Tree::from([
        ("demo/a".into(), blob("old")),
        ("demo/b".into(), blob("same")),
        ("demo/d".into(), blob("old")),
    ]);
    let first = SkillCopy {
        source: Source::Synced,
        files: files.clone(),
        modified: Default::default(),
    };
    files.remove("demo/a");
    files.insert("demo/d".into(), blob("new"));
    for i in 0..9 {
        files.insert(format!("demo/c{i}"), blob("added"));
    }
    let second = SkillCopy {
        source: Source::Computer("Home".into()),
        files,
        modified: [("demo/c0".into(), 9), ("demo/d".into(), 3)].into(),
    };
    let event = Arc::new(SkillConflict {
        id: "one".into(),
        name: "demo".into(),
        copies: vec![first, second],
        selected: None,
        pending: Some(Catalog::new()),
    });
    let backup = Backup {
        path: "demo/d".into(),
        blob: blob("old"),
        when: 1,
        conflict: true,
        reason: None,
        merged: false,
        skill: Some(event.clone()),
    };
    let mut report = Report {
        history: Arc::new(vec![backup]),
        ..Default::default()
    };
    let mut history = History::default();
    history.choose(Choice::Open(event), &report);
    history.choose(Choice::Preview(1), &report);
    let review = history.review.as_ref().unwrap();
    assert!(review.current.is_empty());
    assert!(review.is_current(&report));
    assert_eq!(review.summaries[1].modified, Some(9));
    let preview = review.preview.as_ref().unwrap();
    assert_eq!(
        (preview.added, preview.removed, preview.paths.len()),
        (9, 1, 11)
    );
    assert_eq!(preview.paths[0], "demo/a");
    assert_eq!(&preview.paths[8..], ["demo/c7", "demo/c8", "demo/d"]);
    let paths = preview.paths.as_ptr();
    history.choose(Choice::Offset(8), &report);
    let review = history.review.as_ref().unwrap();
    assert_eq!(review.offset, 8);
    assert_eq!(review.preview.as_ref().unwrap().paths.as_ptr(), paths);
    assert!(review.is_current(&report));

    history.choose(Choice::Preview(0), &report);
    let review = history.review.as_ref().unwrap();
    assert!(review.preview.as_ref().unwrap().paths.is_empty());
    assert_eq!(review.offset, 0);
    let edit = Version::edit(None, "home", Some(blob("edit")), None).unwrap();
    Arc::make_mut(&mut report.catalog).insert("other/a".into(), edit.clone());
    assert!(review.is_current(&report));
    let mut changed = report.clone();
    Arc::make_mut(&mut changed.catalog).insert("demo/a".into(), edit);
    assert!(!review.is_current(&changed));
    assert!(review.is_current(&report));
    let entry = &mut Arc::make_mut(&mut report.history)[0];
    Arc::make_mut(entry.skill.as_mut().unwrap()).pending = None;
    assert!(!review.is_current(&report));
}
