use super::{Order, Review, Scope};
use crate::{
    model::{Exclusions, exclusions::RuleMatch, skill_key},
    storage::management::Skill,
};
use chrono::{DateTime, Local, Months, NaiveDate};
use std::{cmp::Reverse, collections::BTreeSet, sync::Arc, time::SystemTime};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Rows {
    skills: Arc<Vec<Skill>>,
    states: Vec<RowState>,
    visible: Vec<usize>,
    selected: BTreeSet<usize>,
    totals: Totals,
    selection: Selection,
    pub(super) query: String,
    pub(super) scope: Scope,
    pub(super) order: Order,
    pub(super) inactive_months: u16,
    pub(super) today: NaiveDate,
    pub(super) review: Option<Review>,
}

#[derive(Default)]
pub(super) struct RowState {
    pub(super) excluded: bool,
    pub(super) exception: bool,
    pub(super) matched: Option<RuleMatch>,
    visible: bool,
}

#[derive(Default)]
pub(super) struct Totals {
    pub(super) excluded: usize,
    pub(super) by_rule: usize,
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Selection {
    pub(super) total: usize,
    pub(super) visible: usize,
    pub(super) copies: usize,
    pub(super) excluded: usize,
    pub(super) by_rule: usize,
    missing: usize,
}

impl Selection {
    fn update(&mut self, state: &RowState, copies: usize, selected: bool) {
        let adjust = |value: &mut usize, n| {
            if selected {
                *value += n;
            } else {
                *value -= n;
            }
        };
        adjust(&mut self.total, 1);
        adjust(&mut self.visible, usize::from(state.visible));
        adjust(&mut self.excluded, usize::from(state.excluded));
        adjust(
            &mut self.by_rule,
            usize::from(state.excluded && state.matched.is_some()),
        );
        adjust(&mut self.copies, copies);
        adjust(&mut self.missing, usize::from(copies == 0));
    }

    pub(super) fn can_delete(&self) -> bool {
        self.total > 0 && self.missing == 0
    }
}

pub(super) fn last_modified(skill: &Skill) -> Option<SystemTime> {
    skill
        .locations
        .iter()
        .map(|location| location.modified)
        .max()
}

// ローカルのコピーが消えた後も保存済みのルールは編集できるようにする。
// 開く操作や削除処理に渡すパスは実在するコピーだけに持たせる。
pub(super) fn include_known<'a>(skills: &mut Vec<Skill>, names: impl Iterator<Item = &'a String>) {
    let local = skills.len();
    for name in names {
        let key = skill_key(name);
        if skills[..local]
            .binary_search_by(|s| s.key.cmp(&key))
            .is_err()
        {
            skills.push(Skill {
                key,
                name: name.clone(),
                locations: Vec::new(),
            });
        }
    }
    if skills.len() != local {
        skills.sort_by(|a, b| a.key.cmp(&b.key));
        skills.dedup_by(|a, b| a.key == b.key);
    }
}

impl Rows {
    pub(super) fn skills(&self) -> &Arc<Vec<Skill>> {
        &self.skills
    }

    pub(super) fn state(&self, i: usize) -> &RowState {
        &self.states[i]
    }

    pub(super) fn visible(&self) -> &[usize] {
        &self.visible
    }

    pub(super) fn totals(&self) -> &Totals {
        &self.totals
    }

    pub(super) fn selection(&self) -> &Selection {
        &self.selection
    }

    pub(super) fn selected_skills(&self) -> impl Iterator<Item = &Skill> {
        self.selected.iter().map(|&i| &self.skills[i])
    }

    pub(super) fn replace_skills(&mut self, skills: Vec<Skill>, rules: &Exclusions) {
        // すべてのコピーが変わっていない行だけ、選択状態を引き継ぐ。
        self.selected = self
            .selected_skills()
            .filter_map(|old| {
                let i = skills.binary_search_by(|s| s.key.cmp(&old.key)).ok()?;
                (skills[i] == *old).then_some(i)
            })
            .collect();
        self.skills = Arc::new(skills);
        self.visible.clear();
        self.states.clear();
        self.update_exclusions(rules);
    }

    // 検索や選択ではルールは変わらない。一覧か除外設定が変わったときにだけ判定する。
    pub(super) fn update_exclusions(&mut self, rules: &Exclusions) {
        self.totals = Totals::default();
        self.states
            .resize_with(self.skills.len(), RowState::default);
        for (skill, state) in self.skills.iter().zip(&mut self.states) {
            state.exception = rules.is_exception(&skill.key);
            state.matched = rules.rule_for(&skill.key);
            let by_rule = !state.exception && state.matched.is_some();
            state.excluded = rules.manually_excludes(&skill.key) || by_rule;
            self.totals.excluded += usize::from(state.excluded);
            self.totals.by_rule += usize::from(by_rule);
        }
        self.recount_selection();
    }

    pub(super) fn cutoff(&self) -> Option<NaiveDate> {
        if self.inactive_months == 0 {
            return None;
        }
        self.today
            .checked_sub_months(Months::new(self.inactive_months.into()))
    }

    pub(super) fn filter(&mut self, hide_excluded: bool) {
        let cutoff = self.cutoff();
        let hide_excluded = hide_excluded && self.scope != Scope::Excluded;
        self.visible.clear();
        for (i, (skill, state)) in self.skills.iter().zip(&mut self.states).enumerate() {
            state.visible = if let Some(review) = self.review {
                self.selected.contains(&i) && (review == Review::Delete || state.excluded)
            } else if hide_excluded && state.excluded {
                // 非表示になった除外項目を後の一括操作に含めない。
                self.selected.remove(&i);
                false
            } else {
                skill.key.contains(&self.query)
                    && match self.scope {
                        Scope::All => true,
                        Scope::Selected => self.selected.contains(&i),
                        Scope::Excluded => state.excluded,
                        Scope::Exceptions => state.exception,
                    }
                    && cutoff.is_none_or(|date| {
                        last_modified(skill)
                            .is_some_and(|time| DateTime::<Local>::from(time).date_naive() <= date)
                    })
            };
            if state.visible {
                self.visible.push(i);
            }
        }
        self.recount_selection();
        // 行番号だけを並べ替える。同順位なら元の一覧の名前順を保つ。
        match self.order {
            Order::Name => {}
            Order::Newest => self
                .visible
                .sort_by_cached_key(|&i| Reverse(last_modified(&self.skills[i]))),
            Order::Oldest => self.visible.sort_by_cached_key(|&i| {
                let time = last_modified(&self.skills[i]);
                (time.is_none(), time)
            }),
        }
    }

    pub(super) fn is_selected(&self, i: usize) -> bool {
        self.selected.contains(&i)
    }

    pub(super) fn toggle(&mut self, i: usize) {
        let selected = !self.selected.remove(&i);
        if selected {
            self.selected.insert(i);
        }
        self.selection
            .update(&self.states[i], self.skills[i].locations.len(), selected);
    }

    pub(super) fn deselect(&mut self, row: Option<usize>) {
        if let Some(i) = row {
            if self.selected.contains(&i) {
                self.toggle(i);
            }
        } else {
            self.selected.clear();
            self.selection = Selection::default();
        }
    }

    pub(super) fn select_matches(&mut self, selected: bool) {
        for index in 0..self.visible.len() {
            let i = self.visible[index];
            if self.selected.contains(&i) != selected {
                self.toggle(i);
            }
        }
    }

    fn recount_selection(&mut self) {
        let mut counts = Selection::default();
        for &i in &self.selected {
            counts.update(&self.states[i], self.skills[i].locations.len(), true);
        }
        self.selection = counts;
    }

    pub(super) fn exclusions_after(
        &self,
        current: &Exclusions,
        row: Option<usize>,
        excluded: bool,
    ) -> (Exclusions, usize) {
        let mut next = current.clone();
        let mut update = |i: usize| next.set(&self.skills[i].name, excluded);
        let changed = match row {
            Some(i) => usize::from(update(i)),
            // 確認画面に表示した行だけを例外にする。
            None if self.review == Some(Review::Include) => {
                self.visible.iter().filter(|&&i| update(i)).count()
            }
            None => self.selected.iter().filter(|&&i| update(i)).count(),
        };
        (next, changed)
    }
}
