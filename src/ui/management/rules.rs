use super::*;

mod matches;
use matches::Matches;

pub(super) enum RulePane {
    List,
    Editor(RuleEditor),
    Removing(usize),
}

pub(super) struct RuleEditor {
    pub input: Entity<Search>,
    pub target: Target,
    pub index: Option<usize>,
    matches: Matches,
    // 一覧の更新で行が入れ替わっても、クリックしたスキルを名前で特定する。
    toggled: BTreeSet<String>,
    _changes: Subscription,
}

impl RuleEditor {
    pub fn new(
        index: Option<usize>,
        excluded: &Exclusions,
        window: &mut Window,
        cx: &mut Context<Screen>,
    ) -> Self {
        let rule = index.map(|i| &excluded.rules()[i]);
        let input = cx.new(|cx| {
            let mut field = Search::create(window, cx);
            field.placeholder = "rules.placeholder";
            field
        });
        if let Some(rule) = rule {
            input.update(cx, |field, cx| {
                field.replace_text(&rule.keyword, window, cx)
            });
        }
        let changes = cx.subscribe(&input, |screen, field, _: &String, cx| {
            if let Ok(app) = &mut screen.0
                && let Some(manager) = &mut app.manager
                && let Some(RulePane::Editor(editor)) = &manager.rule_pane
                && editor.input == field
            {
                manager.update_rule_preview(cx);
                cx.notify();
            }
        });
        Self {
            input,
            index,
            target: rule.map_or(Target::Either, |r| r.target),
            matches: Matches::Empty,
            toggled: BTreeSet::new(),
            _changes: changes,
        }
    }

    pub(super) fn wait_for_inventory(&mut self) {
        // 行番号を含む古い結果と実行中の検索だけを破棄し、入力欄と例外の選択は保つ。
        self.matches = Matches::Inventory;
    }

    fn title(target: Target) -> SharedString {
        match target {
            Target::Either => t!("rules.either"),
            Target::Name => t!("rules.name"),
            Target::Body => t!("rules.body"),
        }
        .into()
    }

    fn rule_targets(&self, cx: &Context<Screen>) -> Div {
        let mut targets = stack().gap_2().child(bold(t!("rules.target"), 14., INK));
        for (target, hint) in [
            (Target::Either, t!("rules.either_hint")),
            (Target::Name, t!("rules.name_hint")),
            (Target::Body, t!("rules.body_hint")),
        ] {
            let active = target == self.target;
            let ink = if active { TEAL } else { INK };
            let radio = row()
                .size(px(16.))
                .rounded_full()
                .justify_center()
                .border_1()
                .border_color(rgb(if active { TEAL } else { MUTED }))
                .when(active, |d| {
                    d.child(div().size(px(8.)).rounded_full().bg(rgb(TEAL)))
                });
            let option = row()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(rgb(if active { TEAL } else { LINE }))
                .when(active, |d| d.bg(rgb(0xeaf9f4)))
                .when(!active, |d| d.hover(|s| s.bg(rgb(BG))))
                .child(radio)
                .child(bold(Self::title(target), 14., ink).w(px(185.)))
                .child(label(hint, 13., MUTED).flex_1());
            targets = targets.child(clickable(
                ("rule-target", target as usize),
                option,
                Action::Manage(Edit::RuleTarget(target)),
                cx,
            ));
        }
        targets
    }

    fn shortcut(key: &str, composing: bool) -> Option<Edit> {
        match (key, composing) {
            ("escape", false) => Some(Edit::Rules),
            ("enter", false) => Some(Edit::SaveRule),
            _ => None,
        }
    }

    fn form(&self, cx: &Context<Screen>) -> Div {
        let field = div()
            .min_w_0()
            .child(search::search_field(&self.input, false))
            // 検索欄が Esc をクリア操作として消費する前にフォームで受け取る。
            .capture_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                if let Ok(app) = &mut view.0
                    && let Some(RulePane::Editor(editor)) =
                        app.manager.as_ref().and_then(|m| m.rule_pane.as_ref())
                    && let Some(edit) =
                        Self::shortcut(&event.keystroke.key, editor.input.read(cx).composing())
                {
                    app.failure = app.manage(edit, window, cx).err().map(|e| format!("{e:#}"));
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        let editing = self.index.is_some();
        card()
            .p_4()
            .gap_3()
            .child(
                stack()
                    .gap_2()
                    .child(bold(t!("rules.keyword"), 14., INK))
                    .child(field)
                    .child(label(t!("rules.hint"), 13., MUTED)),
            )
            .child(self.rule_targets(cx))
            .child(row().justify_end().gap_2().child(cancel(cx)).child(button(
                if editing {
                    t!("rules.save")
                } else {
                    t!("rules.add")
                },
                if editing { "check" } else { "plus" },
                true,
                Action::Manage(Edit::SaveRule),
                cx,
            )))
    }
}

fn cancel(cx: &Context<Screen>) -> impl IntoElement {
    button(
        t!("common.cancel"),
        "close",
        false,
        Action::Manage(Edit::Rules),
        cx,
    )
}

impl RulePane {
    pub fn panel(
        &self,
        manager: &Manager,
        app: &Dashboard,
        cx: &Context<Screen>,
    ) -> impl IntoElement {
        let excluded = &app.settings.excluded_skills;
        let title = match self {
            Self::List => t!("rules.title"),
            Self::Editor(editor) if editor.index.is_some() => t!("rules.editing"),
            Self::Editor(_) => t!("rules.new"),
            Self::Removing(_) => t!("rules.confirm"),
        };
        let header = row()
            .gap_3()
            .child(bold(title, 24., INK))
            .child(div().flex_1())
            .when(matches!(self, Self::List), |d| {
                d.child(button(
                    t!("rules.back"),
                    "back",
                    false,
                    Action::Manage(Edit::Scope(manager.rows.scope)),
                    cx,
                ))
                .child(button(
                    t!("rules.new"),
                    "plus",
                    true,
                    Action::Manage(Edit::OpenRule(None)),
                    cx,
                ))
            });
        let panel = stack()
            .p_6()
            .gap_4()
            .child(header)
            .when_some(app.sync_error(), |d, error| d.child(label(error, 13., RED)));
        let panel = match self {
            Self::Editor(editor) => panel.child(editor.form(cx)).child(editor.match_panel(
                manager.rows.skills(),
                excluded,
                cx,
            )),
            Self::Removing(i) => {
                let rule = &excluded.rules()[*i];
                panel.child(
                    card()
                        .child(bold(rule.keyword.clone(), 17., INK).truncate())
                        .child(label(RuleEditor::title(rule.target), 14., MUTED))
                        .child(label(t!("rules.remove_hint"), 14., INK))
                        .child(
                            row()
                                .gap_2()
                                .justify_end()
                                .child(cancel(cx))
                                .child(clickable(
                                    "confirm-remove-rule",
                                    warning_button(t!("rules.remove"), "trash"),
                                    Action::Manage(Edit::RemoveRule),
                                    cx,
                                )),
                        ),
                )
            }
            Self::List => {
                let panel = panel.child(label(t!("rules.intro"), 14., MUTED));
                if excluded.rule_count() == 0 {
                    panel.child(
                        card()
                            .gap_2()
                            .child(bold(t!("rules.empty"), 16., INK))
                            .child(label(t!("rules.example"), 14., MUTED)),
                    )
                } else {
                    let summary = if manager.inventory_pending() {
                        t!("skills.scanning").into_owned()
                    } else {
                        let count = manager.rows.totals().by_rule;
                        counted!("rules.matches", count)
                    };
                    panel
                        .child(Self::saved_rules(excluded, cx))
                        .child(bold(summary, 13., TEAL))
                }
            }
        };
        div()
            .id(if matches!(self, Self::List) {
                "saved-rules"
            } else {
                "rule-form"
            })
            .h_full()
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .child(panel)
    }

    fn saved_rules(excluded: &Exclusions, cx: &Context<Screen>) -> Div {
        let mut saved = card().p_0().gap_0().overflow_hidden().child(
            row()
                .gap_3()
                .px_4()
                .py_3()
                .bg(rgb(0xedf2f8))
                .child(bold(t!("rules.keyword"), 13., MUTED).flex_1())
                .child(bold(t!("rules.target"), 13., MUTED).w(px(186.)))
                .child(div().w(px(154.))),
        );
        if excluded.exclude_invisible {
            saved = saved.child(
                row()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(bold(t!("rules.invisible"), 15., INK).flex_1())
                    .child(label(t!("rules.all_files"), 13., INK).w(px(186.)))
                    .child(
                        row()
                            .w(px(154.))
                            .justify_end()
                            .gap_2()
                            .child(icon("lock", 15., MUTED))
                            .child(bold(t!("rules.built_in"), 13., MUTED)),
                    ),
            );
        }
        for (index, rule) in excluded.rules().iter().enumerate().rev() {
            let edit = clickable(
                ("edit-rule", index),
                row()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .hover(|s| s.bg(rgb(0xe0f6ed)))
                    .child(icon("edit", 15., TEAL))
                    .child(bold(t!("rules.edit"), 13., TEAL)),
                Action::Manage(Edit::OpenRule(Some(index))),
                cx,
            );
            let remove = clickable(
                ("remove-rule", index),
                row()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .hover(|s| s.bg(rgb(0xffeee9)))
                    .child(icon("trash", 15., RED))
                    .child(bold(t!("rules.remove"), 13., RED)),
                Action::Manage(Edit::ReviewRule(index)),
                cx,
            );
            saved = saved.child(
                row()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(
                        bold(rule.keyword.clone(), 15., INK)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(label(RuleEditor::title(rule.target), 13., INK).w(px(186.)))
                    .child(
                        row()
                            .justify_end()
                            .w(px(154.))
                            .gap_1()
                            .child(edit)
                            .child(remove),
                    ),
            );
        }
        saved
    }
}

#[test]
fn editor_shortcuts_cancel_or_save_only_outside_ime_composition() {
    assert!(matches!(
        RuleEditor::shortcut("escape", false),
        Some(Edit::Rules)
    ));
    assert!(matches!(
        RuleEditor::shortcut("enter", false),
        Some(Edit::SaveRule)
    ));
    for key in ["escape", "enter"] {
        assert!(RuleEditor::shortcut(key, true).is_none());
    }
    assert!(RuleEditor::shortcut("backspace", false).is_none());
}

#[test]
fn rule_navigation_does_not_require_inventory() {
    let enter = RuleEditor::shortcut("enter", false).unwrap();
    let escape = RuleEditor::shortcut("escape", false).unwrap();
    // 初回・再走査のどちらも、一覧の行数や以前の同期報告に依存しない。
    for action in [
        Edit::Rules,
        Edit::OpenRule(Some(0)),
        Edit::RuleTarget(Target::Name),
        enter,
        escape,
        Edit::OpenRule(None),
        Edit::SaveRule,
        Edit::Scope(Scope::All),
    ] {
        assert!(action.can_run(true, false, None));
        assert!(action.can_run(false, false, None));
        assert!(!action.can_run(true, true, None));
        assert!(!action.can_run(false, false, Some(Review::Delete)));
    }
    for action in [
        Edit::ToggleException(0),
        Edit::Toggle(0),
        Edit::SetExcluded {
            row: Some(0),
            excluded: true,
        },
        Edit::Open(0, 0),
        Edit::Preview(0),
        Edit::ReviewDelete,
        Edit::Confirm,
        Edit::RemoveRule,
    ] {
        assert!(!action.can_run(true, false, None));
    }
    assert!(Edit::Cancel.can_run(false, false, Some(Review::Delete)));
    assert!(!Edit::Confirm.can_run(true, false, Some(Review::Delete)));
}

#[test]
fn saving_exceptions_waits_for_a_fresh_preview_but_plain_rules_can_be_saved() {
    let mut toggled = BTreeSet::new();
    assert!(
        Matches::Inventory
            .checked_results(&toggled)
            .unwrap()
            .is_none()
    );
    toggled.insert("review".into());
    for pending in [Matches::Inventory, Matches::Empty] {
        let Err(error) = pending.checked_results(&toggled) else {
            panic!("expected a preview wait message");
        };
        assert_eq!(error.to_string(), t!("rules.save_wait"));
        assert!(toggled.contains("review"));
    }
}
