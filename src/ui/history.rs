use super::*;
use crate::model::{Blob, SkillConflict, Source, Tree, skill_files, text};
use gpui::{ListAlignment, ListState, Task, list};
use std::{collections::BTreeSet, path::Path, rc::Rc, sync::Arc};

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
    index: Option<usize>,
    offset: usize,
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
    // The legend names the two versions in the selected language.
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
                self.review = Some(SkillReview {
                    current: Arc::new(skill_files(&report.catalog, &event.name)),
                    event,
                    index: None,
                    offset: 0,
                });
            }
            Choice::Preview(index) => {
                if let Some(review) = &mut self.review {
                    review.index = Some(index);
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
        let Some(current) = report
            .catalog
            .get(&backup.path)
            .and_then(|v| v.value.clone())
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
        let review = self.history.review.as_ref().filter(|r| r.event == *event);
        let status = if event.selected.is_some() {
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
        let Some(review) = review else { return panel };
        if *review.current != skill_files(&self.report.catalog, &event.name) {
            return panel.child(label(t!("error.skill_changed"), 13., 0x993b26));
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
            let selected = review.index == Some(index);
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
                        .child(label(files, 12., MUTED)),
                );
            if event.selected == Some(index) {
                line = line.child(badge(t!("history.chosen"), true));
            }
            if copy.files == *review.current {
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
        if let Some(index) = review.index {
            panel = panel.child(self.skill_preview(backup, review, index, cx));
        }
        panel
    }

    fn skill_preview(
        &self,
        backup: &Backup,
        review: &SkillReview,
        index: usize,
        cx: &Context<Screen>,
    ) -> Div {
        const PAGE: usize = 8;
        let current = &review.current;
        let target = &review.event.copies[index].files;
        let paths: BTreeSet<_> = current
            .keys()
            .chain(target.keys())
            .filter(|p| current.get(*p) != target.get(*p))
            .collect();
        let added = paths.iter().filter(|p| !current.contains_key(**p)).count();
        let removed = paths.iter().filter(|p| !target.contains_key(**p)).count();
        let modified = paths.len() - added - removed;
        let mut panel = stack().gap_2().p_3().bg(rgb(BG)).rounded_lg().child(bold(
            t!(
                "history.summary",
                added = added,
                modified = modified,
                removed = removed
            ),
            14.,
            INK,
        ));
        for (i, path) in paths
            .iter()
            .copied()
            .enumerate()
            .skip(review.offset)
            .take(PAGE)
        {
            let (kind, color) = match (current.get(path), target.get(path)) {
                (None, _) => (t!("history.add"), TEAL),
                (_, None) => (t!("history.remove"), 0x993b26),
                _ => (t!("history.modify"), INK),
            };
            let mut line = row()
                .gap_3()
                .child(bold(kind, 12., color))
                .child(label(path.clone(), 13., INK).flex_1().min_w_0());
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
        panel
            .child(label(t!("history.apply_hint"), 13., MUTED))
            .child(row().justify_end().child(button(
                t!("history.apply"),
                "check",
                true,
                Action::Restore(Restore::Skill {
                    event: review.event.clone(),
                    index,
                    expected: current.clone(),
                }),
                cx,
            )))
    }

    pub(super) fn history_panel(&self, cx: &Context<Screen>) -> Div {
        let only = self.history.conflicts_only;
        let entries = self
            .report
            .history
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, b)| !only || b.conflict);
        let total = entries.clone().count();
        let mut list = card().child(label(t!("history.hint"), 14., MUTED));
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
        if total == 0 {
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
                &backup.blob.hash[..8]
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
            list = list.child(
                line.child(clickable(
                    ("restore", i),
                    row()
                        .gap_2()
                        .p_2()
                        .child(icon("history", 16., TEAL))
                        .child(bold(t!("history.restore"), 13., TEAL)),
                    Action::Restore(Restore::File(backup.clone())),
                    cx,
                )),
            );
            if let Some(compared) = expanded {
                list = list.child(compared.content.panel());
            }
        }
        list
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
