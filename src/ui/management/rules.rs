use super::*;

impl Manager {
    pub(super) fn rule_panel(
        &self,
        input: &Entity<Search>,
        excluded: &Exclusions,
        cx: &Context<Screen>,
    ) -> Div {
        let title = |target| match target {
            Target::Name => t!("rules.name"),
            Target::Body => t!("rules.body"),
        };
        let mut targets = row()
            .h(px(44.))
            .p_1()
            .gap_1()
            .rounded_lg()
            .flex_shrink_0()
            .bg(rgb(0xe5ebf2));
        for target in [Target::Name, Target::Body] {
            let active = target == self.rule_target;
            targets = targets.child(clickable(
                ("rule-target", target as usize),
                row()
                    .h_full()
                    .px_3()
                    .rounded_md()
                    .when(active, |d| d.bg(rgb(TEAL)))
                    .when(!active, |d| d.hover(|s| s.bg(rgb(WHITE))))
                    .child(bold(title(target), 13., if active { WHITE } else { INK })),
                Action::Manage(Edit::RuleTarget(target)),
                cx,
            ));
        }
        let field = div()
            .flex_1()
            .min_w_0()
            .child(search::search_field(input, false))
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter"
                    && let Ok(app) = &mut view.0
                    && let Some(field) = app.manager.as_ref().and_then(|m| m.rule_input.as_ref())
                    && !field.read(cx).composing()
                {
                    app.failure = app
                        .manage(Edit::AddRule, window, cx)
                        .err()
                        .map(|e| format!("{e:#}"));
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        let mut panel = stack()
            .flex_shrink_0()
            .gap_2()
            .p_3()
            .rounded_xl()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(WHITE))
            .child(label(t!("rules.hint"), 13., MUTED))
            .child(row().gap_2().child(targets).child(field).child(button(
                t!("rules.add"),
                "plus",
                true,
                Action::Manage(Edit::AddRule),
                cx,
            )));
        if !excluded.rules().is_empty() {
            let mut saved = stack()
                .id("saved-rules")
                .max_h(px(108.))
                .overflow_y_scroll();
            for (index, rule) in excluded.rules().iter().enumerate().rev() {
                let remove = clickable(
                    ("remove-rule", index),
                    row()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .hover(|s| s.bg(rgb(0xffeee9)))
                        .child(icon("close", 14., RED))
                        .child(bold(t!("rules.remove"), 12., RED)),
                    Action::Manage(Edit::RemoveRule(index)),
                    cx,
                );
                saved = saved.child(
                    row()
                        .gap_2()
                        .h(px(36.))
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(rgb(LINE))
                        .child(bold(title(rule.target), 12., TEAL).w(px(108.)))
                        .child(
                            label(rule.keyword.clone(), 14., INK)
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                        .child(remove),
                );
            }
            panel = panel.child(saved);
        }
        panel
    }
}
