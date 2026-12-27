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
use chrono::{DateTime, Local, Months, NaiveDate};
use gpui::{Entity, ListAlignment, ListState, Subscription, Task, list};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    sync::{Arc, mpsc},
    time::SystemTime,
};

mod preview;
mod rules;
use preview::Preview;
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

struct RowStatus {
    matched: Option<RuleMatch>,
    exception: bool,
    excluded: bool,
    visible: bool,
}

#[derive(Default)]
struct SelectionCounts {
    visible: usize,
    excluded: usize,
    by_rule: usize,
    copies: usize,
    missing: usize,
}

impl SelectionCounts {
    fn update(&mut self, row: &RowStatus, copies: usize, selected: bool) {
        let adjust = |value: &mut usize, n| {
            if selected {
                *value += n;
            } else {
                *value -= n;
            }
        };
        adjust(&mut self.visible, usize::from(row.visible));
        adjust(&mut self.excluded, usize::from(row.excluded));
        adjust(
            &mut self.by_rule,
            usize::from(row.excluded && row.matched.is_some()),
        );
        adjust(&mut self.copies, copies);
        adjust(&mut self.missing, usize::from(copies == 0));
    }
}

#[derive(Default)]
struct Rows {
    classified: Option<(Arc<Vec<Skill>>, Exclusions)>,
    status: Vec<RowStatus>,
    excluded_count: usize,
    rule_count: usize,
    counts: SelectionCounts,
    skills: Arc<Vec<Skill>>,
    visible: Vec<usize>,
    selected: BTreeSet<usize>,
    query: String,
    scope: Scope,
    order: Order,
    inactive_months: u16,
    today: NaiveDate,
    review: Option<Review>,
}

fn last_modified(skill: &Skill) -> Option<SystemTime> {
    skill
        .locations
        .iter()
        .map(|location| location.modified)
        .max()
}

// ローカルのコピーが消えた後も保存済みのルールは編集できるようにする。
// 開く操作や削除処理に渡すパスは実在するコピーだけに持たせる。
fn include_known<'a>(skills: &mut Vec<Skill>, names: impl Iterator<Item = &'a String>) {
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
    fn cutoff(&self) -> Option<NaiveDate> {
        if self.inactive_months == 0 {
            return None;
        }
        self.today
            .checked_sub_months(Months::new(self.inactive_months.into()))
    }

    fn classify(&mut self, rules: &Exclusions) {
        if self
            .classified
            .as_ref()
            .is_some_and(|(skills, last)| Arc::ptr_eq(skills, &self.skills) && last == rules)
        {
            return;
        }
        self.status.clear();
        self.excluded_count = 0;
        self.rule_count = 0;
        for skill in self.skills.iter() {
            let matched = rules.rule_for(&skill.key);
            let exception = rules.is_exception(&skill.key);
            let by_rule = !exception && matched.is_some();
            let excluded = rules.manually_excludes(&skill.key) || by_rule;
            self.excluded_count += usize::from(excluded);
            self.rule_count += usize::from(by_rule);
            self.status.push(RowStatus {
                matched,
                exception,
                excluded,
                visible: false,
            });
        }
        self.classified = Some((self.skills.clone(), rules.clone()));
    }

    fn filter(&mut self, settings: &Settings) {
        self.classify(&settings.excluded_skills);
        self.counts = SelectionCounts::default();
        let cutoff = self.cutoff();
        let hide_excluded = settings.hide_excluded_skills && self.scope != Scope::Excluded;
        self.visible.clear();
        for (i, skill) in self.skills.iter().enumerate() {
            let row = &mut self.status[i];
            let show = if self.review.is_some() {
                self.selected.contains(&i) && (self.review == Some(Review::Delete) || row.excluded)
            } else if hide_excluded && row.excluded {
                // 非表示になった除外項目を後の一括操作に含めない。
                self.selected.remove(&i);
                false
            } else {
                skill.key.contains(&self.query)
                    && match self.scope {
                        Scope::All => true,
                        Scope::Selected => self.selected.contains(&i),
                        Scope::Excluded => row.excluded,
                        Scope::Exceptions => row.exception,
                    }
                    && cutoff.is_none_or(|date| {
                        last_modified(skill)
                            .is_some_and(|time| DateTime::<Local>::from(time).date_naive() <= date)
                    })
            };
            row.visible = show;
            if self.selected.contains(&i) {
                self.counts.update(row, skill.locations.len(), true);
            }
            if show {
                self.visible.push(i);
            }
        }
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

    fn toggle(&mut self, i: usize) {
        let selected = !self.selected.remove(&i);
        if selected {
            self.selected.insert(i);
        }
        self.counts
            .update(&self.status[i], self.skills[i].locations.len(), selected);
    }

    fn select_matches(&mut self, selected: bool) {
        for index in 0..self.visible.len() {
            let i = self.visible[index];
            if self.selected.contains(&i) != selected {
                self.toggle(i);
            }
        }
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.counts = SelectionCounts::default();
    }

    fn can_delete(&self) -> bool {
        !self.selected.is_empty() && self.counts.missing == 0
    }

    fn exclusions_after(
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
                editor.update_matches(&self.rows.skills, cx);
            }
        }
    }

    fn refilter(&mut self, settings: &Settings) {
        self.rows.today = Local::now().date_naive();
        self.rows.filter(settings);
        self.list.reset(self.rows.visible.len());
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
                    // すべてのコピーが変わっていない行だけ、選択状態を引き継ぐ。
                    let mut selected = BTreeSet::new();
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
                    for &index in &rows.selected {
                        let old = &rows.skills[index];
                        if let Ok(i) = skills.binary_search_by(|s| s.key.cmp(&old.key))
                            && skills[i] == *old
                        {
                            selected.insert(i);
                        }
                    }
                    rows.selected = selected;
                    let top = manager.list.logical_scroll_top();
                    rows.skills = Arc::new(skills);
                    manager.update_rule_preview(cx);
                    manager.refilter(&app.settings);
                    manager.list.scroll_to(top);
                    cx.notify();
                }
            });
        }));
        self.update_rule_preview(cx);
    }
}

impl Dashboard {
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
                return Preview::open(&rows.skills[i], &self.layout.home, window, cx);
            }
            Edit::Open(i, j) => {
                cx.open_with_system(&rows.skills[i].locations[j].display);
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
                rows.clear_selection();
                if rows.scope != Scope::Selected {
                    return Ok(());
                }
            }
            Edit::RemoveException(i) => {
                let mut next = self.settings.excluded_skills.clone();
                if next.remove_exception(&rows.skills[i].key) {
                    self.save_exclusions(next)?;
                    if let Some(manager) = &mut self.manager {
                        manager.rows.selected.remove(&i);
                        let top = manager.list.logical_scroll_top();
                        manager.refilter(&self.settings);
                        manager.list.scroll_to(top);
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
                        if let Some(i) = row {
                            manager.rows.selected.remove(&i);
                        } else {
                            manager.rows.clear_selection();
                        }
                    }
                    let top = manager.list.logical_scroll_top();
                    manager.refilter(&self.settings);
                    manager.list.scroll_to(top);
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
                    && let Some(skill) = rows.skills.get(i)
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
                        editor.apply_exceptions(&rows.skills, &mut next)?;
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
                ensure!(rows.can_delete(), t!("error.known_only"));
                rows.review = Some(Review::Delete);
            }
            Edit::Cancel => rows.review = None,
            Edit::Confirm => {
                ensure!(
                    rows.review == Some(Review::Delete) && rows.can_delete(),
                    t!("error.review_delete")
                );
                let request = Removal::new(
                    self.settings.folders.clone(),
                    rows.selected
                        .iter()
                        .map(|&i| rows.skills[i].clone())
                        .collect(),
                    &self.settings.excluded_skills,
                );
                let (reply, result) = mpsc::channel();
                self.worker.send(Command::Remove(request, reply))?;
                manager.removing = Some(result);
                return Ok(());
            }
        }
        let selected = rows.selected.len();
        manager.refilter(&self.settings);
        let cleared = selected - manager.rows.selected.len();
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
            let n = rows.selected.len();
            self.notice = Some((counted!("skills.deleted", n), now() + 8));
            let keys: BTreeSet<_> = rows.selected.iter().map(|&i| &rows.skills[i].key).collect();
            std::sync::Arc::make_mut(&mut self.report.skills)
                .retain(|(n, _)| !keys.contains(&skill_key(n)));
            rows.clear_selection();
            rows.scope = Scope::All;
        }
        manager.refresh(&self.settings, cx);
        cx.notify();
    }
}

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
    fn skill(&self, i: usize, app: &Dashboard, cx: &Context<Screen>) -> gpui::AnyElement {
        let skill = &self.rows.skills[i];
        let selected = self.rows.selected.contains(&i);
        let review = self.rows.review.is_some();
        let adding = self.rows.review == Some(Review::Include);
        let rules = &app.settings.excluded_skills;
        let status = &self.rows.status[i];
        let excluded = !adding && status.excluded;
        let matched = status.matched;
        let exception = status.exception || (adding && matched.is_some());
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

    fn items(&self, settings: &Settings, cx: &Context<Screen>) -> Div {
        let rows = &self.rows;
        let mut body = stack()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded_xl()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(WHITE));
        if self.loading.is_some() || rows.visible.is_empty() {
            let msg = if self.loading.is_some() {
                t!("skills.scanning")
            } else if !rows.query.is_empty() || rows.inactive_months > 0 {
                t!("skills.no_results")
            } else {
                match rows.scope {
                    Scope::Selected => t!("skills.no_selection"),
                    Scope::Excluded => t!("skills.none_excluded"),
                    Scope::Exceptions => t!("skills.none_exceptions"),
                    Scope::All if settings.hide_excluded_skills && !rows.skills.is_empty() => {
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
        let all = rows.counts.visible == rows.visible.len();
        let header = row()
            .h(px(40.))
            .px_4()
            .gap_3()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(bold(
                counted!("skills.count", rows.visible.len()),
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
                        && let Some(&i) = manager.rows.visible.get(index)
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
                    counted!("skills.count", rows.visible.len()),
                    30.,
                    WHITE,
                ));
        }
        if rows.review.is_some() {
            return rail
                .child(bold(t!("deletion.heading"), 15., LIGHT))
                .child(bold(
                    counted!("skills.count", rows.selected.len()),
                    30.,
                    WHITE,
                ))
                .child(label(
                    counted!("skills.local_locations", rows.counts.copies),
                    14.,
                    LIGHT,
                ));
        }
        let excluded = rows.excluded_count;
        let (name, count) = if app.settings.hide_excluded_skills {
            (
                t!("skills.included"),
                rows.skills.len().saturating_sub(excluded),
            )
        } else {
            (t!("skills.all"), rows.skills.len())
        };
        for (i, (scope, name, symbol, count)) in [
            (Some(Scope::All), name, "layers", count),
            (
                Some(Scope::Selected),
                t!("skills.selected"),
                "check",
                rows.selected.len(),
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
        let excluded = self.rows.counts.excluded;
        let synced = self.rows.selected.len() - excluded;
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
        let total = rows.selected.len();
        let footer = row().h(px(44.)).gap_2().flex_shrink_0();
        if self.removing.is_some() {
            return footer.child(label(t!("deletion.progress"), 14., MUTED));
        }
        if rows.review == Some(Review::Include) {
            // 除外解除のダブルクリックで例外の確認まで進まないようにする。
            return footer
                .child(button(
                    counted!("skills.confirm_include", rows.visible.len()),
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
        let hidden = total - rows.counts.visible;
        let excluded = self.rows.counts.excluded;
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
                let copies = rows.counts.copies;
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
                ready && rows.can_delete(),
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
        let exceptions = rows.counts.by_rule;
        let text = if exceptions > 0 {
            return label(counted!("skills.bulk_exceptions", exceptions), 13., TEAL);
        } else if !rows.selected.is_empty() && !rows.can_delete() {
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

    pub(super) fn panel(&self, app: &Dashboard, cx: &Context<Screen>) -> Div {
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

#[test]
fn sort_and_filter_use_the_latest_copy_and_keep_selections() {
    use chrono::TimeZone;
    use std::fs;

    let home = tempfile::tempdir().unwrap();
    let roots = [home.path().join("work"), home.path().join("home")];
    for (i, name, month, day, hour) in [
        (0, "alpha", 1, 1, 9),
        (1, "alpha", 3, 1, 9),
        (0, "beta", 2, 29, 23),
        (0, "gamma", 2, 29, 23),
        (0, "omega", 2, 29, 9),
    ] {
        let dir = roots[i].join(name);
        fs::create_dir_all(&dir).unwrap();
        let time = Local
            .with_ymd_and_hms(2024, month, day, hour, 0, 0)
            .unwrap();
        fs::File::create(dir.join("SKILL.md"))
            .unwrap()
            .set_modified(time.into())
            .unwrap();
    }
    let settings = Settings {
        excluded_skills: crate::model::Exclusions::from(vec!["beta".into()]),
        ..Settings::default()
    };
    let mut rows = Rows {
        skills: inventory(&roots, None).unwrap().into(),
        today: NaiveDate::from_ymd_opt(2024, 5, 31).unwrap(),
        order: Order::Oldest,
        ..Rows::default()
    };
    rows.filter(&settings);
    assert_eq!(rows.visible, [3, 1, 2, 0]);
    rows.order = Order::Newest;
    rows.filter(&settings);
    assert_eq!(rows.visible, [0, 1, 2, 3]);
    rows.inactive_months = 3;
    rows.filter(&settings);
    assert_eq!(rows.cutoff(), NaiveDate::from_ymd_opt(2024, 2, 29));
    assert_eq!(rows.visible, [1, 2, 3]);
    rows.select_matches(true);
    rows.scope = Scope::Excluded;
    rows.query = "be".into();
    rows.filter(&settings);
    assert_eq!(rows.visible, [1]);
    rows.inactive_months = 4;
    rows.filter(&settings);
    assert!(rows.visible.is_empty());
    rows.review = Some(Review::Delete);
    rows.filter(&settings);
    assert_eq!(rows.visible, [1, 2, 3]);
    rows.review = None;
    rows.scope = Scope::All;
    rows.query.clear();
    rows.today = NaiveDate::from_ymd_opt(2024, 6, 1).unwrap();
    rows.inactive_months = 3;
    rows.order = Order::Name;
    rows.filter(&settings);
    assert_eq!(rows.visible, [0, 1, 2, 3]);
    rows.inactive_months = 0;
    rows.filter(&settings);
    assert_eq!(rows.cutoff(), None);
    assert_eq!(rows.selected, BTreeSet::from([1, 2, 3]));
}

#[test]
fn hiding_exclusions_removes_only_excluded_selections_and_keeps_the_excluded_view() {
    let mut settings = Settings {
        excluded_skills: Exclusions::from(vec!["Build".into()]),
        ..Settings::default()
    };
    let mut rows = Rows::default();
    let names = ["build", "build-log", "review"].map(str::to_string);
    include_known(Arc::make_mut(&mut rows.skills), names.iter());
    rows.filter(&settings);
    rows.select_matches(true);
    assert_eq!(rows.visible, [0, 1, 2]);

    rows.query = "build".into();
    settings.hide_excluded_skills = true;
    rows.filter(&settings);
    assert_eq!(rows.visible, [1]);
    assert_eq!(rows.selected, BTreeSet::from([1, 2]));
    rows.scope = Scope::Selected;
    rows.filter(&settings);
    assert_eq!(rows.visible, [1]);
    rows.review = Some(Review::Delete);
    rows.filter(&settings);
    assert_eq!(rows.visible, [1, 2]);

    rows.review = None;
    rows.scope = Scope::Excluded;
    rows.filter(&settings);
    assert_eq!(rows.visible, [0]);
    rows.select_matches(true);
    rows.scope = Scope::All;
    rows.filter(&settings);
    assert_eq!(rows.visible, [1]);
    settings.hide_excluded_skills = false;
    rows.filter(&settings);
    assert_eq!(rows.visible, [0, 1]);
    assert_eq!(rows.selected, BTreeSet::from([1, 2]));
    assert!(settings.excluded_skills.matches("build"));
}

#[test]
fn newly_excluded_rows_leave_the_filtered_list_until_included_again() {
    let mut settings = Settings {
        hide_excluded_skills: true,
        ..Settings::default()
    };
    let mut rows = Rows::default();
    include_known(
        Arc::make_mut(&mut rows.skills),
        ["docs".to_owned(), "review".to_owned()].iter(),
    );
    rows.filter(&settings);
    rows.select_matches(true);
    settings.excluded_skills = rows
        .exclusions_after(&settings.excluded_skills, Some(0), true)
        .0;
    rows.filter(&settings);
    assert_eq!(rows.visible, [1]);
    assert_eq!(rows.selected, BTreeSet::from([1]));
    settings.excluded_skills = rows
        .exclusions_after(&settings.excluded_skills, None, true)
        .0;
    rows.filter(&settings);
    assert!(rows.visible.is_empty());
    assert!(rows.selected.is_empty());
    settings.excluded_skills.set("docs", false);
    rows.filter(&settings);
    assert_eq!(rows.visible, [0]);
}

#[test]
fn inactivity_uses_calendar_months_across_years() {
    let rows = Rows {
        today: NaiveDate::from_ymd_opt(2024, 2, 29).unwrap(),
        inactive_months: 12,
        ..Rows::default()
    };
    assert_eq!(rows.cutoff(), NaiveDate::from_ymd_opt(2023, 2, 28));
}

#[test]
fn exclusion_actions_preserve_unrelated_rules_and_checked_rows_across_searches() {
    let mut settings = Settings {
        excluded_skills: Exclusions::from(vec!["missing".into(), "BUILD".into()]),
        ..Settings::default()
    };
    let mut rows = Rows::default();
    let names = ["Build", "build-log", "設計", "build"].map(str::to_string);
    include_known(
        Arc::make_mut(&mut rows.skills),
        names.iter().chain(settings.excluded_skills.names()),
    );
    assert_eq!(rows.skills.len(), 4);
    rows.query = skill_key("BUILD");
    rows.filter(&settings);
    rows.select_matches(true);
    assert_eq!(rows.selected, BTreeSet::from([0, 1]));

    rows.query = "設".into();
    rows.filter(&settings);
    assert_eq!(rows.visible, [3]);
    let (next, changed) = rows.exclusions_after(&settings.excluded_skills, Some(3), true);
    assert_eq!(changed, 1);
    assert!(next.matches("設計"));
    assert!(!next.matches("build-log"));
    assert!(!settings.excluded_skills.matches("設計"));
    assert_eq!(rows.selected, BTreeSet::from([0, 1]));
    let (next, changed) = rows.exclusions_after(&next, None, true);
    assert_eq!(changed, 1);
    assert_eq!(next.names().len(), 4);
    assert_eq!(rows.exclusions_after(&next, None, true).1, 0);
    let (next, changed) = rows.exclusions_after(&next, None, false);
    assert_eq!(changed, 2);
    settings.excluded_skills = next;
    rows.query.clear();
    rows.scope = Scope::Excluded;
    rows.filter(&settings);
    assert_eq!(rows.visible, [2, 3]);
}

#[test]
fn missing_exclusions_can_be_cleared_but_never_sent_for_deletion() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("skills");
    std::fs::create_dir_all(root.join("Review")).unwrap();
    std::fs::write(root.join("Review/SKILL.md"), "test").unwrap();
    let settings = Settings {
        excluded_skills: Exclusions::from(vec!["Missing".into(), "review".into()]),
        ..Settings::default()
    };
    let mut rows = Rows {
        skills: inventory(&[root], None).unwrap().into(),
        scope: Scope::Excluded,
        ..Rows::default()
    };
    let active = ["REVIEW".to_string(), "missing".to_string()];
    include_known(
        Arc::make_mut(&mut rows.skills),
        settings.excluded_skills.names().chain(active.iter()),
    );
    assert_eq!(rows.skills.len(), 2);
    assert_eq!(rows.skills[1].name, "Review");
    assert_eq!(rows.skills[1].locations.len(), 1);
    for order in [Order::Newest, Order::Oldest] {
        rows.order = order;
        rows.filter(&settings);
        assert_eq!(rows.visible, [1, 0]);
    }
    rows.select_matches(true);
    assert!(!rows.can_delete());
    rows.toggle(1);
    assert!(!rows.can_delete());
    let (next, changed) = rows.exclusions_after(&settings.excluded_skills, None, false);
    assert_eq!(changed, 1);
    assert!(next.matches("Review"));
    assert!(!next.matches("missing"));
    rows.clear_selection();
    rows.toggle(1);
    assert!(rows.can_delete());
}

#[test]
fn review_includes_selections_hidden_by_the_current_filter() {
    let home = tempfile::tempdir().unwrap();
    for name in ["alpha", "beta", "gamma"] {
        let dir = home.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), name).unwrap();
    }
    let settings = Settings {
        excluded_skills: Exclusions::from(vec!["Beta".into()]),
        ..Settings::default()
    };
    let mut rows = Rows {
        skills: inventory(&[home.path().to_owned()], None).unwrap().into(),
        query: "al".into(),
        ..Rows::default()
    };
    rows.filter(&settings);
    rows.select_matches(true);
    rows.query.clear();
    rows.scope = Scope::Excluded;
    rows.filter(&settings);
    assert_eq!(rows.visible, [1]);
    rows.select_matches(true);
    rows.query = "nothing".into();
    rows.filter(&settings);
    assert!(rows.visible.is_empty());
    assert!(rows.can_delete());
    assert_eq!(rows.counts.copies, 2);
    assert_eq!(rows.counts.visible, 0);
    rows.review = Some(Review::Delete);
    rows.filter(&settings);
    assert_eq!(rows.visible, [0, 1]);
    rows.review = None;
    rows.query.clear();
    rows.scope = Scope::Selected;
    rows.filter(&settings);
    rows.select_matches(false);
    assert!(rows.selected.is_empty());
}

#[test]
fn selection_counts_follow_visible_and_hidden_rule_matches() {
    let mut settings = Settings::default();
    settings
        .excluded_skills
        .save_rule(None, Target::Name, "draft")
        .unwrap();
    let mut rows = Rows::default();
    let names = ["alpha", "draft", "other"].map(str::to_string);
    include_known(Arc::make_mut(&mut rows.skills), names.iter());
    rows.filter(&settings);
    assert_eq!((rows.excluded_count, rows.rule_count), (1, 1));
    rows.toggle(1);
    assert_eq!(rows.counts.excluded, 1);
    assert_eq!(rows.counts.by_rule, 1);
    rows.query = "alpha".into();
    rows.filter(&settings);
    assert_eq!(rows.counts.visible, 0);
    rows.select_matches(true);
    assert_eq!(rows.counts.visible, 1);
    assert_eq!(rows.counts.missing, 2);
    rows.toggle(0);
    assert_eq!(rows.counts.visible, 0);
    assert_eq!(rows.counts.missing, 1);
    settings.excluded_skills.set("draft", false);
    rows.filter(&settings);
    assert_eq!((rows.excluded_count, rows.rule_count), (0, 0));
    assert_eq!(rows.counts.excluded, 0);
    assert_eq!(rows.counts.by_rule, 0);
    rows.clear_selection();
    assert_eq!(rows.counts.missing, 0);
}

#[test]
fn keyword_rules_filter_selections() {
    let mut settings = Settings {
        excluded_skills: Exclusions::from(vec!["home".into()]),
        ..Default::default()
    };
    let rules = &mut settings.excluded_skills;
    rules.save_rule(None, Target::Name, "draft").unwrap();
    rules.save_rule(None, Target::Body, "private").unwrap();
    rules.body_hits = std::sync::Arc::new([("review".to_owned(), RuleMatch::Keyword(1))].into());
    let mut rows = Rows::default();
    let names = ["build", "home", "my-draft", "review"].map(str::to_string);
    include_known(Arc::make_mut(&mut rows.skills), names.iter());
    rows.filter(&settings);
    rows.select_matches(true);
    rows.query = "home".into();
    rows.review = Some(Review::Include);
    rows.filter(&settings);
    assert_eq!(rows.visible, [1, 2, 3]);
    let (included, changed) = rows.exclusions_after(&settings.excluded_skills, None, false);
    rows.review = None;
    rows.query.clear();
    assert_eq!(changed, 3);
    assert!(!included.matches("my-draft") && !included.matches("review"));
    assert!(!included.matches("home"));
    assert_eq!(included.exceptions().len(), 2);
    assert_eq!(rows.exclusions_after(&included, None, false).1, 0);
    settings.hide_excluded_skills = true;
    rows.filter(&settings);
    assert_eq!(rows.visible, [0]);
    assert_eq!(rows.selected, BTreeSet::from([0]));
    rows.scope = Scope::Excluded;
    rows.filter(&settings);
    assert_eq!(rows.visible, [1, 2, 3]);
    settings.excluded_skills = included;
    rows.filter(&settings);
    assert!(rows.visible.is_empty());
    rows.scope = Scope::All;
    rows.filter(&settings);
    assert_eq!(rows.visible, [0, 1, 2, 3]);
    rows.scope = Scope::Exceptions;
    rows.filter(&settings);
    assert_eq!(rows.visible, [2, 3]);
    rows.query = "review".into();
    rows.filter(&settings);
    assert_eq!(rows.visible, [3]);
    let (restored, changed) = rows.exclusions_after(&settings.excluded_skills, Some(3), true);
    assert_eq!(changed, 1);
    assert!(restored.matches("review"));
    assert!(!restored.matches("my-draft"));
    assert_eq!(restored.names().len(), 0);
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
