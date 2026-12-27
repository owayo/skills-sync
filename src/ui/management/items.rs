use super::*;

impl Manager {
    fn skill(&self, i: usize, app: &Dashboard, cx: &Context<Screen>) -> gpui::AnyElement {
        let skill = &self.rows.skills()[i];
        let selected = self.rows.is_selected(i);
        let review = self.rows.review.is_some();
        let adding = self.rows.review == Some(Review::Include);
        let rules = &app.settings.excluded_skills;
        let state = self.rows.state(i);
        let excluded = !adding && state.excluded;
        let matched = state.matched;
        let exception = state.exception || (adding && matched.is_some());
        let latest = last_modified(skill);
        let title = row()
            .flex_1()
            .min_w_0()
            .gap_3()
            .py_1()
            .when(!review, |d| d.child(checkbox(selected)))
            .child(
                bold(skill.name.clone(), 15., INK)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(label(
                if skill.locations.is_empty() {
                    t!("skills.unknown").to_string()
                } else {
                    counted!("skills.locations", skill.locations.len())
                },
                12.,
                MUTED,
            ));
        let state = if excluded && matched.is_some() {
            t!("skills.by_rule")
        } else if excluded {
            t!("skills.excluded")
        } else if exception {
            t!("skills.exception")
        } else {
            t!("skills.included")
        };
        let mut header = row().gap_3();
        header = if review {
            header.child(title).child(badge(state, !excluded))
        } else {
            // 行選択と同期の切り替えを別の領域で受け付ける。
            header
                .child(clickable(
                    ("pick-skill", i),
                    title.rounded_md().hover(|d| d.bg(rgb(0xe2f2ee))),
                    Action::Manage(Edit::Toggle(i)),
                    cx,
                ))
                .when(!skill.locations.is_empty(), |d| {
                    d.child(clickable(
                        ("preview-skill", i),
                        row()
                            .gap_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .flex_shrink_0()
                            .hover(|d| d.bg(rgb(0xe2f2ee)))
                            .child(icon("search", 15., TEAL))
                            .child(bold(t!("preview.view"), 12., TEAL)),
                        Action::Manage(Edit::Preview(i)),
                        cx,
                    ))
                })
                .child(clickable(
                    ("sync-skill", i),
                    row()
                        .w(px(148.))
                        .justify_end()
                        .gap_2()
                        .py_1()
                        .flex_shrink_0()
                        .rounded_md()
                        .hover(|d| d.bg(rgb(0xe9eef5)))
                        .child(bold(state, 12., if excluded { MUTED } else { TEAL }))
                        .child(switch(!excluded)),
                    Action::Manage(Edit::SetExcluded {
                        row: Some(i),
                        excluded: !excluded,
                    }),
                    cx,
                ))
        };
        let mut item = stack()
            .w_full()
            .px_4()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .when(!review && selected, |d| d.bg(rgb(0xeaf9f4)))
            .child(header);
        if matched == Some(RuleMatch::Invisible) {
            item = item.child(
                row()
                    .ml_8()
                    .gap_2()
                    .child(icon("lock", 14., MUTED))
                    .child(label(t!("rules.invisible_match"), 12., INK).truncate()),
            );
        } else if let Some(RuleMatch::Keyword(index)) = matched {
            let rule = &rules.rules()[index];
            let reason = if rule.matches_name(&skill.key) {
                t!("rules.matched_name", keyword = &rule.keyword)
            } else {
                t!("rules.matched_body", keyword = &rule.keyword)
            };
            if review {
                item = item.child(label(reason.into_owned(), 12., MUTED).truncate());
            } else {
                item = item.child(
                    row().ml_8().child(clickable(
                        ("matched-rule", i),
                        row()
                            .gap_2()
                            .min_w_0()
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .bg(rgb(0xe9eef5))
                            .hover(|d| d.bg(rgb(0xdce6ef)))
                            .child(icon("filter", 14., MUTED).flex_shrink_0())
                            .child(bold(reason.into_owned(), 12., INK).min_w_0().truncate())
                            .child(icon("edit", 14., TEAL).flex_shrink_0()),
                        Action::Manage(Edit::OpenRule(Some(index))),
                        cx,
                    )),
                );
            }
        } else if !review && exception {
            item = item.child(
                row()
                    .ml_8()
                    .gap_2()
                    .child(label(t!("skills.no_matching_rule"), 12., MUTED))
                    .child(clickable(
                        ("remove-exception", i),
                        bold(t!("skills.remove_exception"), 12., TEAL)
                            .py_1()
                            .hover(|d| d.underline()),
                        Action::Manage(Edit::RemoveException(i)),
                        cx,
                    )),
            );
        }
        for (j, location) in skill.locations.iter().enumerate() {
            let path = folders::display(&app.layout.home, &location.display);
            let time = DateTime::<Local>::from(location.modified)
                .format(&t!("date.long"))
                .to_string();
            let line = row()
                .gap_2()
                .py_1()
                .rounded_md()
                .when(!review, |d| d.ml_8())
                .hover(|d| d.bg(rgb(0xe9eef5)))
                .child(icon("folder", 15., TEAL))
                .child(label(path, 13., TEAL).min_w_0().flex_1())
                .child(label(counted!("skills.files", location.files), 12., MUTED).flex_shrink_0())
                .child(
                    if skill.locations.len() > 1 && Some(location.modified) == latest {
                        bold(time, 12., TEAL)
                    } else {
                        label(time, 12., MUTED)
                    }
                    .flex_shrink_0(),
                );
            item = item.child(clickable(
                gpui::SharedString::from(format!("path-{i}-{j}")),
                line,
                Action::Manage(Edit::Open(i, j)),
                cx,
            ));
        }
        item.into_any_element()
    }

    pub(super) fn items(&self, settings: &Settings, cx: &Context<Screen>) -> Div {
        let rows = &self.rows;
        let mut body = stack()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded_xl()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(WHITE));
        if self.loading.is_some() || rows.visible().is_empty() {
            let msg = if self.loading.is_some() {
                t!("skills.scanning")
            } else if !rows.query.is_empty() || rows.inactive_months > 0 {
                t!("skills.no_results")
            } else {
                match rows.scope {
                    Scope::Selected => t!("skills.no_selection"),
                    Scope::Excluded => t!("skills.none_excluded"),
                    Scope::Exceptions => t!("skills.none_exceptions"),
                    Scope::All if settings.hide_excluded_skills && !rows.skills().is_empty() => {
                        t!("skills.all_excluded")
                    }
                    Scope::All => t!("skills.empty"),
                }
            };
            return body
                .items_center()
                .justify_center()
                .gap_3()
                .child(label(msg, 14., MUTED))
                .when(
                    self.loading.is_none()
                        && rows.scope == Scope::All
                        && settings.hide_excluded_skills
                        && !settings.excluded_skills.is_empty(),
                    |d| {
                        d.child(button(
                            t!("skills.show_excluded"),
                            "layers",
                            false,
                            Action::Manage(Edit::HideExcluded(false)),
                            cx,
                        ))
                    },
                );
        }
        let all = rows.selection().visible == rows.visible().len();
        let header = row()
            .h(px(40.))
            .px_4()
            .gap_3()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(bold(
                counted!("skills.count", rows.visible().len()),
                13.,
                MUTED,
            ))
            .when(rows.review.is_none(), |bar| {
                bar.child(clickable(
                    "select-all",
                    bold(
                        if all {
                            t!("skills.deselect_visible")
                        } else {
                            t!("skills.select_visible")
                        },
                        13.,
                        TEAL,
                    )
                    .py_1()
                    .hover(|d| d.underline()),
                    Action::Manage(Edit::SelectMatches(!all)),
                    cx,
                ))
            })
            .child(div().flex_1())
            .child(label(t!("skills.modified"), 12., MUTED));
        body = body.child(header);
        body.child(
            list(
                self.list.clone(),
                cx.processor(|view, index: usize, _, cx| {
                    if let Ok(app) = &view.0
                        && let Some(manager) = &app.manager
                        && let Some(&i) = manager.rows.visible().get(index)
                    {
                        return manager.skill(i, app, cx);
                    }
                    div().into_any_element()
                }),
            )
            .flex_1()
            .min_h_0()
            .w_full(),
        )
    }
}
