use super::{search::Search, *};
#[cfg(test)]
use crate::storage::{BodyCache, management::inventory};
use crate::{
    model::{
        Exclusions,
        exclusions::{RuleMatch, Target},
        skill_key,
    },
    storage::discover_skills,
    storage::management::{InventoryCache, Removal, Skill},
};
use chrono::{DateTime, Local};
use gpui::{Entity, ListAlignment, ListState, Subscription, Task, list};
use std::{
    collections::BTreeSet,
    sync::{Arc, mpsc},
};

mod items;
mod panel;
mod preview;
mod rows;
mod rules;
use preview::Preview;
use rows::{Rows, include_known, last_modified};
use rules::{RuleEditor, RulePane};

const RED: u32 = 0xaf382d;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Scope {
    #[default]
    All,
    Selected,
    Excluded,
    Exceptions,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Order {
    #[default]
    Name,
    Newest,
    Oldest,
}

#[derive(Clone)]
pub(super) enum Edit {
    Scope(Scope),
    HideExcluded(bool),
    Refresh,
    Rules,
    RuleTarget(Target),
    ToggleException(usize),
    OpenRule(Option<usize>),
    ReviewRule(usize),
    SaveRule,
    RemoveRule,
    Toggle(usize),
    SelectMatches(bool),
    ClearSelection,
    SetExcluded { row: Option<usize>, excluded: bool },
    RemoveException(usize),
    Sort(Order),
    InactiveMonths(u16),
    Open(usize, usize),
    Preview(usize),
    ReviewDelete,
    Cancel,
    Confirm,
}

#[derive(Clone, Copy, PartialEq)]
enum Review {
    Delete,
    Include,
}

impl Edit {
    fn can_run(&self, loading: bool, removing: bool, review: Option<Review>) -> bool {
        if removing
            || (review.is_some() && !matches!(self, Self::Confirm | Self::Cancel | Self::Open(..)))
        {
            return false;
        }
        // 保存済みルールの番号はスキル一覧の行番号とは独立している。
        // 例外の変更だけは、保存時に最新のプレビューを確認する。
        !loading
            || matches!(
                self,
                Self::Rules
                    | Self::OpenRule(_)
                    | Self::RuleTarget(_)
                    | Self::SaveRule
                    | Self::Scope(_)
            )
    }
}

fn apply_hits(settings: &mut Settings, roots: &[std::path::PathBuf], scanned: Exclusions) -> bool {
    let current = &mut settings.excluded_skills;
    if settings.folders != roots
        || current.rules() != scanned.rules()
        || current.exclude_invisible != scanned.exclude_invisible
    {
        return false;
    }
    current.body_hits = scanned.body_hits;
    true
}

pub(super) struct Manager {
    rows: Rows,
    cache: InventoryCache,
    list: ListState,
    input: Entity<Search>,
    rule_pane: Option<RulePane>,
    _changes: Subscription,
    loading: Option<Task<()>>,
    refresh_pending: bool,
    removing: Option<mpsc::Receiver<Result<()>>>,
}

impl Manager {
    pub(super) fn start(
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Screen>,
    ) -> Self {
        let input = cx.new(|cx| Search::create(window, cx));
        let changes = cx.subscribe(&input, |view, _, text: &String, cx| {
            if let Ok(app) = &mut view.0
                && let Some(manager) = &mut app.manager
                && manager.rows.review.is_none()
            {
                manager.rows.query = skill_key(text.trim());
                manager.refilter(&app.settings);
                cx.notify();
            }
        });
        let mut manager = Self {
            input,
            _changes: changes,
            rule_pane: None,
            list: ListState::new(0, ListAlignment::Top, px(120.)),
            rows: Rows::default(),
            cache: InventoryCache::default(),
            loading: None,
            refresh_pending: false,
            removing: None,
        };
        manager.refresh(settings, cx);
        manager
    }

    pub(super) fn request_refresh(&mut self) {
        // 実行中のスキャンが同期前のコピーを読み取っている場合は再取得する。
        self.refresh_pending = true;
        if let Some(RulePane::Editor(editor)) = &mut self.rule_pane {
            editor.wait_for_inventory();
        }
    }

    fn inventory_pending(&self) -> bool {
        self.loading.is_some() || self.refresh_pending
    }

    fn update_rule_preview(&mut self, cx: &mut Context<Screen>) {
        let pending = self.inventory_pending();
        if let Some(RulePane::Editor(editor)) = &mut self.rule_pane {
            if pending {
                editor.wait_for_inventory();
            } else {
                editor.update_matches(self.rows.skills(), cx);
            }
        }
    }

    fn refilter(&mut self, settings: &Settings) {
        self.rows.today = Local::now().date_naive();
        self.rows.filter(settings.hide_excluded_skills);
        self.list.reset(self.rows.visible().len());
    }

    fn refilter_at_scroll_position(&mut self, settings: &Settings) {
        let top = self.list.logical_scroll_top();
        self.refilter(settings);
        self.list.scroll_to(top);
    }

    fn refresh(&mut self, settings: &Settings, cx: &mut Context<Screen>) {
        self.refresh_pending = false;
        let roots = settings.folders.clone();
        let mut excluded = settings.excluded_skills.clone();
        let mut cache = std::mem::take(&mut self.cache);
        let scan = cx.background_spawn(async move {
            let (skills, error) = match cache.scan(&roots, &mut excluded) {
                Ok((skills, error)) => (skills, error.map(|e| format!("{e:#}"))),
                Err(error) => {
                    // 読み取れない保存先があっても同期ルールは編集できるようにする。
                    let mut skills = Vec::new();
                    let names = roots
                        .iter()
                        .filter_map(|root| discover_skills(root).ok())
                        .flatten()
                        .collect::<Vec<_>>();
                    include_known(&mut skills, names.iter());
                    (skills, Some(format!("{error:#}")))
                }
            };
            (skills, error, roots, excluded, cache)
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let (mut skills, error, roots, excluded, cache) = scan.await;
            let _ = this.update(cx, |view, cx| {
                if let Ok(app) = &mut view.0
                    && let Some(manager) = &mut app.manager
                {
                    manager.loading = None;
                    if !apply_hits(&mut app.settings, &roots, excluded) {
                        manager.request_refresh();
                        return;
                    }
                    let rows = &mut manager.rows;
                    if error.is_some() {
                        app.failure = error;
                    } else {
                        manager.cache = cache;
                    }
                    include_known(
                        &mut skills,
                        app.settings
                            .excluded_skills
                            .names()
                            .chain(app.settings.excluded_skills.exceptions())
                            .chain(app.report.skills.iter().map(|(name, _)| name)),
                    );
                    rows.replace_skills(skills, &app.settings.excluded_skills);
                    manager.update_rule_preview(cx);
                    manager.refilter_at_scroll_position(&app.settings);
                    cx.notify();
                }
            });
        }));
        self.update_rule_preview(cx);
    }
}

impl Dashboard {
    fn update_exclusion_counts(&mut self) {
        if let Some(manager) = &mut self.manager {
            manager
                .rows
                .update_exclusions(&self.settings.excluded_skills);
        }
    }

    pub(super) fn save_exclusions(&mut self, excluded_skills: Exclusions) -> Result<()> {
        let next = Settings {
            excluded_skills,
            ..self.settings.clone()
        };
        if !next.configured() {
            self.layout.save(&next)?;
            self.worker.send(Command::Configure(next.clone()))?;
            self.settings = next;
        } else {
            self.configure(next)?;
            if !self.settings.enabled {
                let excluded = &self.settings.excluded_skills;
                std::sync::Arc::make_mut(&mut self.report.skills)
                    .retain(|(name, _)| !excluded.matches(name));
            }
        }
        self.update_exclusion_counts();
        Ok(())
    }

    pub(super) fn manage(
        &mut self,
        edit: Edit,
        window: &mut Window,
        cx: &mut Context<Screen>,
    ) -> Result<()> {
        let manager = self.manager.as_mut().context(t!("error.open_manager"))?;
        // 確認画面を閉じるまで保留した再走査で、確認操作自体を止めない。
        let loading =
            manager.loading.is_some() || (manager.refresh_pending && manager.rows.review.is_none());
        if !edit.can_run(loading, manager.removing.is_some(), manager.rows.review) {
            if loading && matches!(edit, Edit::ReviewRule(_) | Edit::RemoveRule) {
                anyhow::bail!(t!("skills.scanning"));
            }
            return Ok(());
        }
        let rows = &mut manager.rows;
        let edit = match edit {
            Edit::Confirm if rows.review == Some(Review::Include) => Edit::SetExcluded {
                row: None,
                excluded: false,
            },
            other => other,
        };
        match edit {
            Edit::Preview(i) => {
                return Preview::open(&rows.skills()[i], &self.layout.home, window, cx);
            }
            Edit::Open(i, j) => {
                cx.open_with_system(&rows.skills()[i].locations[j].display);
                return Ok(());
            }
            Edit::Scope(scope) => {
                if manager.rule_pane.take().is_some() {
                    manager
                        .input
                        .update(cx, |input, cx| input.focus(window, cx));
                    if scope == rows.scope {
                        return Ok(());
                    }
                }
                rows.scope = scope;
            }
            Edit::HideExcluded(hide) => {
                // 一覧だけに関わる設定なので、同期処理は止めない。
                let next = Settings {
                    hide_excluded_skills: hide,
                    ..self.settings.clone()
                };
                self.layout.save(&next)?;
                self.settings = next;
            }
            Edit::Sort(order) => rows.order = order,
            Edit::InactiveMonths(months) => rows.inactive_months = months,
            Edit::Toggle(i) => {
                rows.toggle(i);
                if rows.scope != Scope::Selected {
                    return Ok(());
                }
            }
            Edit::SelectMatches(selected) => {
                rows.select_matches(selected);
                if rows.scope != Scope::Selected {
                    return Ok(());
                }
            }
            Edit::ClearSelection => {
                rows.deselect(None);
                if rows.scope != Scope::Selected {
                    return Ok(());
                }
            }
            Edit::RemoveException(i) => {
                let mut next = self.settings.excluded_skills.clone();
                if next.remove_exception(&rows.skills()[i].key) {
                    self.save_exclusions(next)?;
                    if let Some(manager) = &mut self.manager {
                        manager.rows.deselect(Some(i));
                        manager.refilter_at_scroll_position(&self.settings);
                    }
                    self.notice = Some((t!("skills.exception_removed").into_owned(), now() + 4));
                }
                return Ok(());
            }
            Edit::SetExcluded { row, excluded } => {
                let current = &self.settings.excluded_skills;
                let (next, changed) = rows.exclusions_after(current, row, excluded);
                if changed == 0 {
                    if rows.review.take().is_some() {
                        manager.refilter(&self.settings);
                    }
                    return Ok(());
                }
                let exceptions = next
                    .exceptions()
                    .len()
                    .saturating_sub(current.exceptions().len());
                if row.is_none() && exceptions > 0 && rows.review.is_none() {
                    rows.review = Some(Review::Include);
                    manager.refilter(&self.settings);
                    return Ok(());
                }
                let leaves_scope = matches!(rows.scope, Scope::Excluded | Scope::Exceptions);
                self.save_exclusions(next)?;
                // 除外件数と選択件数も更新し、スクロール位置を保つ。
                if let Some(manager) = &mut self.manager {
                    manager.rows.review = None;
                    if leaves_scope {
                        manager.rows.deselect(row);
                    }
                    manager.refilter_at_scroll_position(&self.settings);
                }
                let message = if excluded {
                    counted!("skills.excluded_notice", changed)
                } else if exceptions > 0 {
                    t!(
                        "skills.exception_notice",
                        total = changed,
                        exceptions = exceptions
                    )
                    .into_owned()
                } else {
                    counted!("skills.included_notice", changed)
                };
                self.notice = Some((message, now() + 4));
                return Ok(());
            }
            Edit::Rules => {
                manager.rule_pane = Some(RulePane::List);
                return Ok(());
            }
            Edit::OpenRule(index) => {
                let editor = RuleEditor::new(index, &self.settings.excluded_skills, window, cx);
                manager.rule_pane = Some(RulePane::Editor(editor));
                manager.update_rule_preview(cx);
                return Ok(());
            }
            Edit::ReviewRule(index) => {
                manager.rule_pane = Some(RulePane::Removing(index));
                return Ok(());
            }
            Edit::RuleTarget(target) => {
                if let Some(RulePane::Editor(editor)) = &mut manager.rule_pane {
                    editor.input.update(cx, |input, cx| input.focus(window, cx));
                    if editor.target != target {
                        editor.target = target;
                        manager.update_rule_preview(cx);
                    }
                }
                return Ok(());
            }
            Edit::ToggleException(i) => {
                if let Some(RulePane::Editor(editor)) = &mut manager.rule_pane
                    && let Some(skill) = rows.skills().get(i)
                {
                    editor.toggle_exception(skill);
                }
                return Ok(());
            }
            Edit::SaveRule | Edit::RemoveRule => {
                let mut next = self.settings.excluded_skills.clone();
                match (&manager.rule_pane, edit) {
                    (Some(RulePane::Removing(index)), Edit::RemoveRule) => next.remove_rule(*index),
                    (Some(RulePane::Editor(editor)), Edit::SaveRule) => {
                        editor.input.update(cx, |input, cx| input.focus(window, cx));
                        next.save_rule(editor.index, editor.target, editor.input.read(cx).value())?;
                        editor.apply_exceptions(rows.skills(), &mut next)?;
                    }
                    _ => return Ok(()),
                }
                self.save_exclusions(next)?;
                if let Some(manager) = &mut self.manager {
                    manager.rule_pane = Some(RulePane::List);
                    if manager.loading.is_some() {
                        manager.request_refresh();
                    } else {
                        manager.refresh(&self.settings, cx);
                    }
                }
                return Ok(());
            }
            Edit::Refresh => {
                manager.cache = InventoryCache::default();
                manager.refresh(&self.settings, cx);
                return Ok(());
            }
            Edit::ReviewDelete => {
                ensure!(rows.selection().can_delete(), t!("error.known_only"));
                rows.review = Some(Review::Delete);
            }
            Edit::Cancel => rows.review = None,
            Edit::Confirm => {
                ensure!(
                    rows.review == Some(Review::Delete) && rows.selection().can_delete(),
                    t!("error.review_delete")
                );
                let request = Removal::new(
                    self.settings.folders.clone(),
                    rows.selected_skills().cloned().collect(),
                    &self.settings.excluded_skills,
                );
                let (reply, result) = mpsc::channel();
                self.worker.send(Command::Remove(request, reply))?;
                manager.removing = Some(result);
                return Ok(());
            }
        }
        let selected = rows.selection().total;
        manager.refilter(&self.settings);
        let cleared = selected - manager.rows.selection().total;
        if cleared > 0 {
            self.notice = Some((counted!("skills.deselected_notice", cleared), now() + 4));
        }
        Ok(())
    }

    pub(super) fn poll_management(&mut self, cx: &mut Context<Screen>) {
        let Some(manager) = &mut self.manager else {
            return;
        };
        if manager.refresh_pending
            && manager.rows.review.is_none()
            && manager.removing.is_none()
            && manager.loading.is_none()
        {
            manager.refresh(&self.settings, cx);
        }
        if manager.rows.inactive_months > 0
            && manager.rows.review.is_none()
            && manager.rows.today != Local::now().date_naive()
        {
            manager.refilter(&self.settings);
            cx.notify();
        }
        let Some(result) = &manager.removing else {
            return;
        };
        let result = match result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!(t!("error.delete_result")))
            }
            Ok(result) => result,
        };
        manager.removing = None;
        let rows = &mut manager.rows;
        rows.review = None;
        if let Err(error) = result {
            self.failure = Some(format!("{error:#}"));
        } else {
            let n = rows.selection().total;
            self.notice = Some((counted!("skills.deleted", n), now() + 8));
            let keys: BTreeSet<_> = rows.selected_skills().map(|s| &s.key).collect();
            std::sync::Arc::make_mut(&mut self.report.skills)
                .retain(|(n, _)| !keys.contains(&skill_key(n)));
            rows.deselect(None);
            rows.scope = Scope::All;
        }
        manager.refresh(&self.settings, cx);
        cx.notify();
    }
}

#[test]
fn management_ignores_results_for_old_folders_or_rules() {
    let mut settings = Settings::default();
    let roots = vec!["skills".into()];
    let mut scanned = settings.excluded_skills.clone();
    scanned.body_hits = Arc::new([("review".into(), RuleMatch::Invisible)].into());

    assert!(!apply_hits(&mut settings, &roots, scanned.clone()));
    settings.folders = roots.clone();
    settings.excluded_skills.exclude_invisible = false;
    assert!(!apply_hits(&mut settings, &roots, scanned.clone()));
    settings.excluded_skills.exclude_invisible = true;
    settings
        .excluded_skills
        .save_rule(None, Target::Body, "keyword")
        .unwrap();
    assert!(!apply_hits(&mut settings, &roots, scanned.clone()));
    assert!(settings.excluded_skills.body_hits.is_empty());
    settings.excluded_skills.remove_rule(0);
    assert!(apply_hits(&mut settings, &roots, scanned));
    assert!(settings.excluded_skills.matches("review"));
}
