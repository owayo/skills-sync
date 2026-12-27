use super::*;

fn batch_button(
    title: String,
    edit: Edit,
    enabled: bool,
    cx: &Context<Screen>,
) -> gpui::AnyElement {
    let (id, symbol, color) = match edit {
        Edit::ReviewDelete => ("delete-selected", "trash", RED),
        Edit::SetExcluded { excluded: true, .. } => ("exclude-selected", "filter", TEAL),
        _ => ("include-selected", "check", TEAL),
    };
    let ink = if enabled { color } else { MUTED };
    let body = row()
        .gap_2()
        .px_3()
        .h(px(40.))
        .rounded_lg()
        .border_1()
        .border_color(rgb(if enabled { color } else { LINE }))
        .bg(rgb(if enabled { WHITE } else { 0xeef2f6 }))
        .child(icon(symbol, 16., ink))
        .child(bold(title, 13., ink));
    if !enabled {
        return body.into_any_element();
    }
    let hover = if color == RED { 0xffeee9 } else { 0xe0f6ed };
    clickable(
        id,
        body.hover(move |s| s.bg(rgb(hover))),
        Action::Manage(edit),
        cx,
    )
    .into_any_element()
}

impl Manager {
    fn sort_options(&self, cx: &Context<Screen>) -> Div {
        let mut options = row()
            .h(px(44.))
            .p_1()
            .gap_1()
            .rounded_lg()
            .flex_shrink_0()
            .bg(rgb(0xe5ebf2));
        for (order, title) in [
            (Order::Name, t!("sort.name")),
            (Order::Newest, t!("sort.newest")),
            (Order::Oldest, t!("sort.oldest")),
        ] {
            let active = self.rows.order == order;
            let segment = row()
                .h_full()
                .px_3()
                .rounded_md()
                .when(active, |d| d.bg(rgb(TEAL)))
                .when(!active, |d| d.hover(|d| d.bg(rgb(WHITE))))
                .child(bold(title, 13., if active { WHITE } else { INK }));
            options = options.child(clickable(
                ("sort", order as usize),
                segment,
                Action::Manage(Edit::Sort(order)),
                cx,
            ));
        }
        options
    }

    fn inactivity_filter(&self, cx: &Context<Screen>) -> Div {
        let months = self.rows.inactive_months;
        let set = |n| Action::Manage(Edit::InactiveMonths(n));
        let heading = row()
            .justify_between()
            .child(bold(t!("filter.inactive"), 13., LIGHT))
            .when(months > 0, |d| {
                d.child(clickable(
                    "reset-months",
                    bold(t!("filter.clear"), 13., MINT).hover(|d| d.underline()),
                    set(0),
                    cx,
                ))
            });
        let mut filter = stack()
            .mt_3()
            .pt_4()
            .gap_2()
            .border_t_1()
            .border_color(rgb(0x334462))
            .child(heading);
        for pair in [[1, 3], [6, 12]] {
            let mut presets = row().gap_2();
            for n in pair {
                let on = n == months;
                let body = row()
                    .h(px(32.))
                    .flex_1()
                    .justify_center()
                    .rounded_md()
                    .bg(rgb(if on { MINT } else { 0x263b54 }))
                    .when(!on, |d| d.hover(|d| d.bg(rgb(0x334d69))))
                    .child(bold(
                        t!("filter.preset", n = n).into_owned(),
                        13.,
                        if on { NAVY } else { WHITE },
                    ));
                presets = presets.child(clickable(("months", n as usize), body, set(n), cx));
            }
            filter = filter.child(presets);
        }
        let step = |text, n| {
            let body = row()
                .size(px(32.))
                .justify_center()
                .rounded_md()
                .hover(|d| d.bg(rgb(0x334d69)))
                .child(bold(text, 18., if n == months { LIGHT } else { MINT }));
            clickable(text, body, set(n), cx)
        };
        let value = if months == 0 {
            t!("filter.any").into()
        } else {
            t!("filter.months", months = months).into_owned()
        };
        filter
            .child(
                row()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(0x405775))
                    .p_1()
                    .justify_between()
                    .child(step("−", months.saturating_sub(1)))
                    .child(bold(value, 13., WHITE))
                    .child(step("＋", months.saturating_add(1))),
            )
            .children(self.rows.cutoff().map(|date| {
                label(
                    t!("filter.before", date = date.format(&t!("date.short"))).into_owned(),
                    12.,
                    MINT,
                )
            }))
    }

    fn rail(&self, app: &Dashboard, cx: &Context<Screen>) -> Div {
        let rows = &self.rows;
        let mut rail = stack()
            .w(px(216.))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(NAVY))
            .p_6()
            .gap_1()
            .child(brand())
            .child(div().h_2());
        if rows.review == Some(Review::Include) {
            return rail
                .child(bold(t!("skills.review_heading"), 15., LIGHT))
                .child(bold(
                    counted!("skills.count", rows.visible().len()),
                    30.,
                    WHITE,
                ));
        }
        if rows.review.is_some() {
            return rail
                .child(bold(t!("deletion.heading"), 15., LIGHT))
                .child(bold(
                    counted!("skills.count", rows.selection().total),
                    30.,
                    WHITE,
                ))
                .child(label(
                    counted!("skills.local_locations", rows.selection().copies),
                    14.,
                    LIGHT,
                ));
        }
        let excluded = rows.totals().excluded;
        let (name, count) = if app.settings.hide_excluded_skills {
            (
                t!("skills.included"),
                rows.skills().len().saturating_sub(excluded),
            )
        } else {
            (t!("skills.all"), rows.skills().len())
        };
        for (i, (scope, name, symbol, count)) in [
            (Some(Scope::All), name, "layers", count),
            (
                Some(Scope::Selected),
                t!("skills.selected"),
                "check",
                rows.selection().total,
            ),
            (
                Some(Scope::Excluded),
                t!("skills.excluded"),
                "filter",
                excluded,
            ),
            (
                Some(Scope::Exceptions),
                t!("skills.exceptions"),
                "sync",
                app.settings.excluded_skills.exceptions().len(),
            ),
            (
                None,
                t!("rules.title"),
                "rules",
                app.settings.excluded_skills.rule_count(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let active = match scope {
                Some(scope) => self.rule_pane.is_none() && scope == rows.scope,
                None => self.rule_pane.is_some(),
            };
            let color = if active { MINT } else { LIGHT };
            let tab = row()
                .gap_2()
                .h(px(40.))
                .px_3()
                .rounded_lg()
                .when(active, |d| d.bg(rgb(0x263b54)))
                .hover(|d| d.bg(rgb(0x2a405c)))
                .child(icon(symbol, 17., color))
                .child(bold(name, 14., color))
                .child(div().flex_1())
                .child(bold(count.to_string(), 13., color));
            rail = rail.child(clickable(
                ("scope", i),
                tab,
                Action::Manage(scope.map_or(Edit::Rules, Edit::Scope)),
                cx,
            ));
        }
        rail.when(self.rule_pane.is_none(), |rail| {
            rail.child(self.inactivity_filter(cx))
        })
        .child(div().flex_1())
        .child(clickable(
            "back-from-management",
            row()
                .gap_2()
                .py_3()
                .px_2()
                .rounded_lg()
                .hover(|d| d.bg(rgb(0x2a405c)))
                .child(icon("back", 17., MINT))
                .child(bold(
                    if !app.settings.configured() {
                        t!("nav.back_home")
                    } else {
                        t!("nav.back_overview")
                    },
                    14.,
                    WHITE,
                )),
            Action::Page(Page::Overview),
            cx,
        ))
    }

    fn review(&self, app: &Dashboard) -> Div {
        if self.rows.review == Some(Review::Include) {
            return stack()
                .gap_2()
                .child(bold(t!("skills.review_title"), 23., INK))
                .child(label(t!("skills.review_hint"), 13., MUTED));
        }
        let excluded = self.rows.selection().excluded;
        let synced = self.rows.selection().total - excluded;
        let notice = if synced == 0 || app.settings.key.is_empty() {
            t!("deletion.local").to_string()
        } else if app.settings.enabled {
            counted!("deletion.synced", synced)
        } else {
            counted!("deletion.paused", synced)
        };
        let mut notices = vec![notice];
        if excluded > 0 {
            if !app.settings.key.is_empty() && synced > 0 {
                notices.push(counted!("deletion.excluded", excluded));
            }
            notices.push(t!("deletion.keep").into_owned());
        }
        let notice = notices.join(" ");
        stack()
            .gap_2()
            .child(bold(t!("deletion.confirm"), 23., INK))
            .child(label(t!("deletion.detail"), 13., MUTED))
            .child(bold(notice, 13., RED).p_3().rounded_lg().bg(rgb(0xffeee9)))
    }

    fn footer(&self, cx: &Context<Screen>) -> Div {
        let rows = &self.rows;
        let total = rows.selection().total;
        let footer = row().h(px(44.)).gap_2().flex_shrink_0();
        if self.removing.is_some() {
            return footer.child(label(t!("deletion.progress"), 14., MUTED));
        }
        if rows.review == Some(Review::Include) {
            // 除外解除のダブルクリックで例外の確認まで進まないようにする。
            return footer
                .child(button(
                    counted!("skills.confirm_include", rows.visible().len()),
                    "sync",
                    true,
                    Action::Manage(Edit::Confirm),
                    cx,
                ))
                .child(div().flex_1())
                .child(button(
                    t!("common.cancel"),
                    "close",
                    false,
                    Action::Manage(Edit::Cancel),
                    cx,
                ));
        }
        if rows.review.is_some() {
            // 確定ボタンは確認画面を開いた位置から離して配置する。
            return footer
                .child(div().flex_1())
                .child(clickable(
                    "confirm-delete",
                    row()
                        .gap_2()
                        .h(px(40.))
                        .px_4()
                        .rounded_lg()
                        .bg(rgb(RED))
                        .hover(|s| s.bg(rgb(0x932c24)))
                        .child(icon("trash", 16., WHITE))
                        .child(bold(counted!("deletion.submit", total), 13., WHITE)),
                    Action::Manage(Edit::Confirm),
                    cx,
                ))
                .child(button(
                    t!("common.cancel"),
                    "close",
                    false,
                    Action::Manage(Edit::Cancel),
                    cx,
                ));
        }
        let hidden = total - rows.selection().visible;
        let excluded = self.rows.selection().excluded;
        let mixed = excluded > 0 && excluded < total;
        let ready = self.loading.is_none();
        let selection = stack()
            .flex_1()
            .child(
                row()
                    .gap_2()
                    .child(bold(
                        t!("skills.selection", total = total).into_owned(),
                        14.,
                        TEAL,
                    ))
                    .when(total > 0 && ready, |d| {
                        d.child(clickable(
                            "clear-selection",
                            label(t!("skills.clear"), 12., MUTED).hover(|d| d.underline()),
                            Action::Manage(Edit::ClearSelection),
                            cx,
                        ))
                    }),
            )
            .when(total > 0, |d| {
                let copies = rows.selection().copies;
                let detail = if hidden > 0 {
                    let locations = counted!("skills.locations", copies);
                    t!("skills.hidden", locations = locations, hidden = hidden).into_owned()
                } else {
                    counted!("skills.local_locations", copies)
                };
                d.child(label(detail, 12., MUTED))
            });
        let change = |name: &str, count: usize, exclude| {
            let title = if mixed {
                format!("{name} ({count})")
            } else {
                name.to_string()
            };
            batch_button(
                title,
                Edit::SetExcluded {
                    row: None,
                    excluded: exclude,
                },
                ready && count > 0,
                cx,
            )
        };
        footer
            .child(selection)
            .child(change(&t!("skills.exclude"), total - excluded, true))
            .child(change(&t!("skills.include"), excluded, false))
            .child(div().w(px(1.)).h(px(26.)).bg(rgb(LINE)))
            .child(batch_button(
                t!("skills.delete").into(),
                Edit::ReviewDelete,
                ready && rows.selection().can_delete(),
                cx,
            ))
    }

    fn guidance(&self, app: &Dashboard) -> Div {
        if let Some(error) = app.sync_error() {
            return label(error, 13., RED).truncate();
        }
        if let Some((msg, _)) = &app.notice {
            return label(msg.clone(), 13., TEAL).truncate();
        }
        let rows = &self.rows;
        let rules = &app.settings.excluded_skills;
        let exceptions = rows.selection().by_rule;
        let text = if exceptions > 0 {
            return label(counted!("skills.bulk_exceptions", exceptions), 13., TEAL);
        } else if rows.selection().total > 0 && !rows.selection().can_delete() {
            t!("skills.unknown_hint")
        } else if rows.scope == Scope::Exceptions {
            t!("skills.exceptions_hint")
        } else if rules.rule_count() > 0 && rows.scope != Scope::Selected {
            t!("skills.rule_hint")
        } else if rows.order != Order::Name || rows.inactive_months > 0 {
            t!("skills.latest_hint")
        } else {
            t!("skills.hint")
        };
        label(text, 13., MUTED)
    }

    pub(in crate::ui) fn panel(&self, app: &Dashboard, cx: &Context<Screen>) -> Div {
        let rows = &self.rows;
        let frame = row().size_full().bg(rgb(BG)).child(self.rail(app, cx));
        let mut content = stack().h_full().flex_1().min_w_0().p_6().gap_3();
        if let Some(pane) = &self.rule_pane {
            return frame.child(pane.panel(self, app, cx));
        }
        if rows.review.is_some() {
            content = content.child(self.review(app));
            if app.failure.is_some() || app.report.error.is_some() {
                content = content.child(self.guidance(app));
            }
        } else {
            content = content
                .child(
                    row()
                        .gap_2()
                        .child(bold(t!("nav.skills"), 24., INK).flex_1())
                        .when(matches!(rows.scope, Scope::All | Scope::Selected), |d| {
                            let hide = app.settings.hide_excluded_skills;
                            d.child(clickable(
                                "hide-excluded",
                                row()
                                    .gap_2()
                                    .px_3()
                                    .h(px(40.))
                                    .rounded_lg()
                                    .hover(|d| d.bg(rgb(0xe5ebf2)))
                                    .child(bold(t!("skills.hide_excluded"), 13., INK))
                                    .child(switch(hide)),
                                Action::Manage(Edit::HideExcluded(!hide)),
                                cx,
                            ))
                        })
                        .child(button(
                            t!("common.refresh"),
                            "sync",
                            false,
                            Action::Manage(Edit::Refresh),
                            cx,
                        )),
                )
                .child(self.guidance(app))
                .child(
                    row()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(search::search_field(&self.input, !rows.query.is_empty())),
                        )
                        .child(self.sort_options(cx)),
                );
        }
        frame.child(
            content
                .child(self.items(&app.settings, cx))
                .child(self.footer(cx)),
        )
    }
}
