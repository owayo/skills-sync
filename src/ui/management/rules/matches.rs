use super::*;
use crate::storage::{MAX_SIZE, management::Location};
use std::{
    io::{self, Read},
    sync::Weak,
    time::Duration,
};

const MATCH_HEIGHT: f32 = 38.;

pub(super) enum Matches {
    Inventory,
    Empty,
    Checking {
        _job: Task<()>,
        _token: Arc<()>,
    },
    Ready {
        result: Arc<Results>,
        list: ListState,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Field {
    Name,
    Body,
}

#[derive(Default)]
pub(super) struct Results {
    hits: Vec<(usize, Field)>,
    unreadable: usize,
}

// 編集画面を閉じたり検索条件を変えたりしたら、大きなファイルの読み込みも途中で止める。
struct PreviewReader<'a, R> {
    file: R,
    token: &'a Weak<()>,
}

impl<R: Read> Read for PreviewReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.token.strong_count() == 0 {
            return Ok(0);
        }
        self.file.read(buf)
    }
}

fn matches_file(rule: &Exclusions, location: &Location, token: &Weak<()>) -> Result<bool> {
    let file = location.open_skill_file()?;
    ensure!(file.metadata()?.len() <= MAX_SIZE, t!("error.file_limit"));
    let input = PreviewReader {
        file: file.take(MAX_SIZE + 1),
        token,
    };
    Ok(rule.body_match(input)?.is_some())
}

fn find_matches(skills: &[Skill], rule: &Exclusions, token: &Weak<()>) -> Results {
    let mut result = Results::default();
    let check_body = rule.has_body_rules();
    'skills: for (i, skill) in skills.iter().enumerate() {
        if token.strong_count() == 0 {
            break;
        }
        if rule.name_match(&skill.key).is_some() {
            result.hits.push((i, Field::Name));
        } else if check_body {
            let mut failed = false;
            for location in &skill.locations {
                if token.strong_count() == 0 {
                    break 'skills;
                }
                match matches_file(rule, location, token) {
                    Ok(true) => {
                        result.hits.push((i, Field::Body));
                        continue 'skills;
                    }
                    Ok(false) => {}
                    Err(_) => failed = true,
                }
            }
            result.unreadable += usize::from(failed);
        }
    }
    result
}

impl RuleEditor {
    pub(in crate::ui::management) fn update_matches(
        &mut self,
        skills: &Arc<Vec<Skill>>,
        cx: &mut Context<Screen>,
    ) {
        let input = self.input.read(cx);
        let mut rule = Exclusions::default();
        // 編集中のキーワードだけをプレビューする。
        rule.exclude_invisible = false;
        if input.composing() || rule.save_rule(None, self.target, input.value()).is_err() {
            self.matches = Matches::Empty;
            return;
        }

        // 編集画面だけがトークンを保持する。検索条件や一覧が変わった後に
        // 前の検索が完了しても、その結果は表示しない。
        let token = Arc::new(());
        let current = Arc::downgrade(&token);
        let worker = current.clone();
        let skills = Arc::clone(skills);
        let delay = cx.background_executor().timer(Duration::from_millis(220));
        let scan = cx.background_spawn(async move {
            delay.await;
            find_matches(&skills, &rule, &worker)
        });
        let job = cx.spawn(async move |this, cx| {
            let result = scan.await;
            let _ = this.update(cx, |view, cx| {
                if current.strong_count() != 0
                    && let Ok(app) = &mut view.0
                    && let Some(manager) = &mut app.manager
                    && let Some(RulePane::Editor(editor)) = &mut manager.rule_pane
                {
                    let list = ListState::new(result.hits.len(), ListAlignment::Top, px(80.));
                    editor.matches = Matches::Ready {
                        result: Arc::new(result),
                        list,
                    };
                    cx.notify();
                }
            });
        });
        self.matches = Matches::Checking {
            _job: job,
            _token: token,
        };
    }
}

impl Matches {
    pub(super) fn checked_results(&self, toggled: &BTreeSet<String>) -> Result<Option<&Results>> {
        if toggled.is_empty() {
            return Ok(None);
        }
        let Self::Ready { result, .. } = self else {
            anyhow::bail!(t!("rules.save_wait"));
        };
        Ok(Some(result))
    }
}

impl Results {
    fn apply_changes(&self, skills: &[Skill], toggled: &BTreeSet<String>, next: &mut Exclusions) {
        // 検索条件を絞ったとき、最終プレビューから消えたスキルに
        // 例外を適用しない。
        for &(i, _) in &self.hits {
            let skill = &skills[i];
            if toggled.contains(&skill.key) && !next.remove_exception(&skill.key) {
                next.allow_exception(&skill.name);
            }
        }
    }
}

impl RuleEditor {
    pub(in crate::ui::management) fn toggle_exception(&mut self, skill: &Skill) {
        if !matches!(self.matches, Matches::Ready { .. }) {
            return;
        }
        if !self.toggled.remove(&skill.key) {
            self.toggled.insert(skill.key.clone());
        }
    }

    pub(in crate::ui::management) fn apply_exceptions(
        &self,
        skills: &[Skill],
        next: &mut Exclusions,
    ) -> Result<()> {
        if let Some(result) = self.matches.checked_results(&self.toggled)? {
            result.apply_changes(skills, &self.toggled, next);
        }
        Ok(())
    }

    fn exception(&self, skill: &Skill, excluded: &Exclusions) -> bool {
        excluded.is_exception(&skill.key) != self.toggled.contains(&skill.key)
    }

    pub(super) fn match_panel(
        &self,
        skills: &[Skill],
        excluded: &Exclusions,
        cx: &Context<Screen>,
    ) -> Div {
        let mut header =
            row()
                .gap_2()
                .px_4()
                .py_3()
                .child(bold(t!("rules.preview_title"), 14., INK));
        let mut body = card().p_0().gap_0().overflow_hidden();
        if let Matches::Ready { result, .. } = &self.matches {
            header = header.child(bold(counted!("skills.count", result.hits.len()), 13., TEAL));
            let count = result
                .hits
                .iter()
                .filter(|&&(i, _)| self.exception(&skills[i], excluded))
                .count();
            if count > 0 {
                header = header.child(div().flex_1()).child(bold(
                    counted!("rules.exceptions", count),
                    13.,
                    TEAL,
                ));
            }
        }
        body = body.child(header);
        let message = match &self.matches {
            Matches::Inventory => t!("skills.scanning"),
            Matches::Empty => t!("rules.preview_hint"),
            Matches::Checking { .. } => t!("rules.preview_loading"),
            Matches::Ready {
                result,
                list: state,
            } => {
                if result.unreadable != 0 {
                    body = body.child(
                        label(
                            counted!("rules.preview_unreadable", result.unreadable),
                            13.,
                            RED,
                        )
                        .px_4()
                        .pb_2(),
                    );
                }
                if !result.hits.is_empty() {
                    let result = Arc::clone(result);
                    let height = MATCH_HEIGHT * result.hits.len().min(6) as f32;
                    return body
                        .child(label(t!("rules.exception_hint"), 12., MUTED).px_4().pb_2())
                        .child(
                            list(
                                state.clone(),
                                cx.processor(move |view, index: usize, _, cx| {
                                    if let Ok(app) = &view.0
                                        && let Some(manager) = &app.manager
                                        && let Some(RulePane::Editor(editor)) = &manager.rule_pane
                                        && let Matches::Ready {
                                            result: current, ..
                                        } = &editor.matches
                                        && Arc::ptr_eq(current, &result)
                                        && let Some(&(i, field)) = result.hits.get(index)
                                        && let Some(skill) = manager.rows.skills().get(i)
                                    {
                                        let exception =
                                            editor.exception(skill, &app.settings.excluded_skills);
                                        return match_row(i, skill, field, exception, cx);
                                    }
                                    div().into_any_element()
                                }),
                            )
                            .h(px(height))
                            .w_full(),
                        );
                }
                t!("rules.preview_empty")
            }
        };
        body.child(label(message, 13., MUTED).px_4().pb_3())
    }
}

fn match_row(
    i: usize,
    skill: &Skill,
    field: Field,
    exception: bool,
    cx: &Context<Screen>,
) -> gpui::AnyElement {
    let source = match field {
        Field::Name => t!("rules.preview_name"),
        Field::Body => "SKILL.md".into(),
    };
    let content = row()
        .w_full()
        .h(px(MATCH_HEIGHT))
        .px_4()
        .gap_2()
        .border_t_1()
        .border_color(rgb(LINE))
        .child(icon("layers", 16., MUTED))
        .child(
            label(skill.name.clone(), 14., INK)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(
            bold(source, 12., MUTED)
                .rounded_md()
                .px_2()
                .py_1()
                .bg(rgb(0xe9eef5)),
        )
        .child(checkbox(exception).ml_2())
        .child(bold(
            t!("skills.exception"),
            12.,
            if exception { TEAL } else { MUTED },
        ))
        .when(exception, |d| d.bg(rgb(0xeaf9f4)))
        .hover(|d| d.bg(rgb(0xe2f2ee)));
    clickable(
        ("rule-exception", i),
        content,
        Action::Manage(Edit::ToggleException(i)),
        cx,
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_apply_exception_changes_for_skills_in_the_final_preview() {
        let names = ["draft", "draft-extra", "other"].map(str::to_string);
        let mut skills = Vec::new();
        include_known(&mut skills, names.iter());
        let mut saved = Exclusions::from(vec!["Draft".into()]);
        saved.allow_exception("draft-extra");
        let mut next = saved.clone();
        next.save_rule(None, Target::Name, "draft").unwrap();
        let token = Arc::new(());
        let preview = find_matches(&skills, &next, &Arc::downgrade(&token));
        preview.apply_changes(&skills, &names.into(), &mut next);
        assert!(saved.matches("draft"));
        assert!(saved.is_exception("draft-extra"));
        assert_eq!(next.names().len(), 0);
        assert_eq!(next.exceptions().len(), 1);
        assert!(next.is_exception("draft"));
        assert!(!next.matches("draft") && next.matches("draft-extra"));
        assert!(!next.is_exception("other"));
        next.remove_rule(0);
        assert!(next.remove_exception("draft"));
        assert!(!next.matches("draft"));
    }

    #[test]
    fn draft_matches_sync_across_targets_and_copies() {
        let temp = tempfile::tempdir().unwrap();
        let roots = [temp.path().join("work"), temp.path().join("home")];
        let long = format!("{}DRAFT", "x".repeat(Location::PREVIEW_LIMIT + 1));
        for (root, name, text) in [
            (0, "Draft-notes", "draft"),
            (0, "my-draft", "public"),
            (0, "review", "public"),
            (1, "review", long.as_str()),
            (1, "shared", "public"),
        ] {
            let dir = roots[root].join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("SKILL.md"), text).unwrap();
            fs::write(dir.join("draft.txt"), "draft").unwrap();
        }
        let skills = inventory(&roots, None).unwrap();
        let token = Arc::new(());
        let check = |target| {
            let mut draft = Exclusions::default();
            draft.save_rule(None, target, " dRaFt ").unwrap();
            let result = find_matches(&skills, &draft, &Arc::downgrade(&token));
            assert_eq!(result.unreadable, 0);
            BodyCache::default()
                .resolve_rules(&roots, &mut draft, None)
                .unwrap();
            for (i, skill) in skills.iter().enumerate() {
                assert_eq!(
                    draft.contains_key(&skill.key),
                    result.hits.iter().any(|(hit, _)| *hit == i)
                );
            }
            result.hits
        };
        assert_eq!(check(Target::Name), [(0, Field::Name), (1, Field::Name)]);
        assert_eq!(check(Target::Body), [(0, Field::Body), (2, Field::Body)]);
        assert_eq!(
            check(Target::Either),
            [(0, Field::Name), (1, Field::Name), (2, Field::Body)]
        );
    }

    #[test]
    fn draft_skips_unneeded_files_and_stops_cancelled_reads() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for name in ["draft", "gone", "review"] {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("SKILL.md"), "draft").unwrap();
        }
        let skills = inventory(std::slice::from_ref(&root), None).unwrap();
        for name in ["draft", "gone"] {
            fs::remove_file(root.join(name).join("SKILL.md")).unwrap();
        }
        let token = Arc::new(());
        let current = Arc::downgrade(&token);
        let mut draft = Exclusions::default();
        draft.save_rule(None, Target::Either, "draft").unwrap();
        let result = find_matches(&skills, &draft, &current);
        assert_eq!(result.unreadable, 1);
        assert_eq!(result.hits, [(0, Field::Name), (2, Field::Body)]);
        let mut reader = PreviewReader {
            file: b"draft".as_slice(),
            token: &current,
        };
        assert_eq!(reader.read(&mut [0; 1]).unwrap(), 1);
        drop(token);
        assert_eq!(reader.read(&mut [0; 1]).unwrap(), 0);
        assert!(find_matches(&skills, &draft, &current).hits.is_empty());
    }
}
