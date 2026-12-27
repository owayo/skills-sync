use crate::i18n::{Language, counted};
use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, ClipboardItem, Context, Div, FontWeight, SharedString, Window, div, img, prelude::*, px,
    rgb,
};
use rust_i18n::t;
use std::{fs::File, net::Ipv4Addr, path::PathBuf, rc::Rc};

use crate::{
    folders::{self, Folders},
    icons::icon,
    model::{Backup, ConflictMode, Restore, now, random_key},
    runtime::{Command, Layout, Report, Settings, Worker},
    startup::LoginIssue,
    tray::Status,
};

mod desktop;
mod history;
mod management;
mod search;
pub use desktop::launch;

const APP_TITLE: &str = concat!("Skills Sync v", env!("CARGO_PKG_VERSION"));
const ROWS: usize = 40;
const NAVY: u32 = 0x162440;
const INK: u32 = 0x192b47;
const MUTED: u32 = 0x60718a;
const LIGHT: u32 = 0xabbdd7;
const TEAL: u32 = 0x08796a;
const MINT: u32 = 0x68ebc2;
const LINE: u32 = 0xdfe6ed;
const WHITE: u32 = 0xffffff;
const BG: u32 = 0xf4f7fa;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Skills,
    History,
    Connection,
    Preferences,
    ConfirmExclusionOff,
}

impl Page {
    // 一覧に戻る、別の画面を開くなど、確認以外の操作では設定を保存しない。
    fn invisible_action(self, enabled: bool, confirm: bool) -> (Self, Option<bool>) {
        match (self, enabled, confirm) {
            (Self::Preferences, true, false) => (Self::ConfirmExclusionOff, None),
            (Self::ConfirmExclusionOff, true, true) => (Self::Preferences, Some(false)),
            (Self::Preferences, false, false) => (Self::Preferences, Some(true)),
            _ => (Self::Preferences, None),
        }
    }
}

const PAGES: [(Page, &str, &str); 5] = [
    (Page::Overview, "home", "nav.overview"),
    (Page::Skills, "layers", "nav.skills"),
    (Page::History, "history", "nav.history"),
    (Page::Connection, "key", "nav.connection"),
    (Page::Preferences, "settings", "nav.settings"),
];

#[derive(Clone)]
enum Action {
    Manage(management::Edit),
    Language(Language),
    AutoStart,
    ToggleInvisible,
    ConfirmExclusionOff,
    ConflictMode(ConflictMode),
    EditFolders,
    Pick,
    Paste,
    Select(usize),
    ApplyFolders,
    CloseFolders,
    Page(Page),
    Offset(usize),
    Local,
    Create,
    Join,
    Accept,
    Cancel,
    Copy,
    Toggle,
    Scan,
    Direct,
    Clear,
    Compare(Backup),
    Conflicts(bool),
    Choose(history::Choice),
    Restore(Restore),
    CancelRestore,
    Approve(String),
    Open(usize),
}

#[derive(Default)]
struct FolderEditor {
    choices: Option<Folders>,
    pending: Option<Rc<()>>,
    task: Option<gpui::Task<()>>,
}

enum FolderUpdate {
    Choices(Folders),
    Apply(Vec<PathBuf>),
}

impl FolderEditor {
    fn editable(&mut self) -> Option<&mut Folders> {
        self.choices.as_mut().filter(|_| self.pending.is_none())
    }

    fn begin(&mut self) -> Option<Rc<()>> {
        if self.pending.is_some() {
            return None;
        }
        Some(self.pending.insert(Rc::new(())).clone())
    }

    // 同じ選択で開き直しても、閉じた画面の結果は採用しない。
    fn finish(&mut self, request: &Rc<()>) -> bool {
        if self
            .pending
            .take_if(|active| Rc::ptr_eq(active, request))
            .is_none()
        {
            return false;
        }
        self.task = None;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoginOp {
    Check,
    Repair(LoginIssue),
    Toggle(bool),
    Setup,
}

impl LoginOp {
    // OS の応答待ちに言語や同期先が変わっても、以前の設定で上書きしない。
    fn settings(self, current: &Settings, proposed: Option<&Settings>) -> Option<Settings> {
        match self {
            Self::Toggle(auto_start) => Some(Settings {
                auto_start,
                ..current.clone()
            }),
            Self::Setup if !current.configured() && current.auto_start => {
                let proposal = proposed?;
                Some(Settings {
                    key: proposal.key.clone(),
                    local_only: proposal.local_only,
                    enabled: proposal.enabled,
                    manual: proposal.manual,
                    ..current.clone()
                })
            }
            _ => None,
        }
    }
}

#[derive(Default)]
struct Login {
    issue: Option<LoginIssue>,
    pending: Option<LoginOp>,
}

impl Login {
    fn begin(&mut self, op: LoginOp) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.pending = Some(op);
        true
    }

    fn finish(&mut self, op: LoginOp, result: Result<Option<LoginIssue>>) -> Result<()> {
        if self.pending == Some(op) {
            self.pending = None;
            self.issue = result?;
        }
        Ok(())
    }
}

struct Dashboard {
    _lock: File,
    layout: Layout,
    settings: Settings,
    login: Login,
    proposed: Option<Settings>,
    draft: Option<FolderEditor>,
    manager: Option<Box<management::Manager>>,
    worker: Worker,
    report: Report,
    history: history::History,
    busy: bool,
    page: Page,
    offset: usize,
    notice: Option<(String, u64)>,
    failure: Option<String>,
}

struct Screen(Result<Dashboard>);

fn row() -> Div {
    div().flex().items_center()
}
fn stack() -> Div {
    div().flex().flex_col()
}
fn card() -> Div {
    stack()
        .bg(rgb(WHITE))
        .rounded_xl()
        .border_1()
        .border_color(rgb(LINE))
        .p_5()
        .gap_4()
}
fn label(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px(size * 1.55))
        .text_color(rgb(color))
        .child(text.into())
}
fn bold(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    label(text, size, color).font_weight(FontWeight::SEMIBOLD)
}
fn badge(text: impl Into<SharedString>, active: bool) -> Div {
    let color = if active { TEAL } else { MUTED };
    row()
        .gap_2()
        .rounded_full()
        .px_3()
        .py_1()
        .bg(rgb(if active { 0xe0f6ed } else { 0xeef2f6 }))
        .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
        .child(bold(text, 12., color))
}
fn checkbox(selected: bool) -> Div {
    row()
        .flex_shrink_0()
        .justify_center()
        .size(px(20.))
        .rounded_md()
        .border_1()
        .border_color(rgb(if selected { TEAL } else { MUTED }))
        .bg(rgb(if selected { TEAL } else { WHITE }))
        .when(selected, |d| d.child(icon("check", 15., WHITE)))
}
fn switch(on: bool) -> Div {
    row()
        .w(px(42.))
        .h(px(24.))
        .px(px(3.))
        .rounded_full()
        .bg(rgb(if on { TEAL } else { MUTED }))
        .when(on, |d| d.justify_end())
        .child(div().size(px(18.)).rounded_full().bg(rgb(WHITE)))
}
fn brand() -> Div {
    row()
        .gap_3()
        .child(img("app-icon.png").size(px(36.)).flex_shrink_0())
        .child(bold("Skills Sync", 21., WHITE))
}
fn elapsed(timestamp: u64) -> String {
    match now().saturating_sub(timestamp) {
        0..=2 => t!("time.now").into(),
        s @ 3..=59 => t!("time.seconds", count = s).into_owned(),
        s @ 60..=3599 => t!("time.minutes", count = s / 60).into_owned(),
        s @ 3600..=86399 => t!("time.hours", count = s / 3600).into_owned(),
        s => counted!("time.days", s / 86400),
    }
}

fn clickable(
    id: impl Into<gpui::ElementId>,
    body: Div,
    action: Action,
    cx: &Context<Screen>,
) -> impl IntoElement {
    body.id(id)
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, window, cx| {
            if let Ok(app) = &mut view.0 {
                app.notice = None;
                app.failure = app
                    .handle(action.clone(), Some(window), cx)
                    .err()
                    .map(|e| format!("{e:#}"));
                cx.notify();
            }
        }))
}

fn button(
    text: impl Into<SharedString>,
    symbol: &'static str,
    primary: bool,
    action: Action,
    cx: &Context<Screen>,
) -> impl IntoElement {
    let text = text.into();
    clickable(text.clone(), button_body(text, symbol, primary), action, cx)
}

fn button_body(text: impl Into<SharedString>, symbol: &'static str, primary: bool) -> Div {
    let colors = if primary {
        (TEAL, WHITE, TEAL, 0x066759)
    } else {
        (WHITE, INK, LINE, 0xeff4f8)
    };
    styled_button(text, symbol, colors)
}

fn warning_button(text: impl Into<SharedString>, symbol: &'static str) -> Div {
    styled_button(text, symbol, (0xaf382d, WHITE, 0xaf382d, 0x912b21))
}

fn styled_button(
    text: impl Into<SharedString>,
    symbol: &'static str,
    (base, ink, edge, hover): (u32, u32, u32, u32),
) -> Div {
    row()
        .h(px(40.))
        .px_4()
        .gap_2()
        .justify_center()
        .rounded_lg()
        .bg(rgb(base))
        .border_1()
        .border_color(rgb(edge))
        .hover(move |s| s.bg(rgb(hover)))
        .child(icon(symbol, 16., ink))
        .child(bold(text, 13., ink))
}

impl Dashboard {
    fn start_login(&mut self, op: LoginOp, cx: &mut Context<Screen>) {
        let check = if op == LoginOp::Check {
            let Some(check) = crate::startup::login_issue(&self.layout, &self.settings) else {
                return;
            };
            #[cfg(target_os = "macos")]
            let check = cx.background_spawn(check);
            Some(check)
        } else {
            None
        };
        if !self.login.begin(op) {
            return;
        }
        let layout = self.layout.clone();
        // Windows の有効化要求は UI スレッドから出し、完了までイベント処理を続ける。
        cx.spawn(async move |this, cx| {
            let result = if let Some(check) = check {
                Ok(check.await)
            } else if let LoginOp::Repair(issue) = op {
                crate::startup::repair_login(&layout, issue).await
            } else {
                let enable = op != LoginOp::Toggle(false);
                crate::startup::save(&layout, enable, || {
                    this.update(cx, |screen, _| match &mut screen.0 {
                        Ok(app) if app.login.pending == Some(op) => app.save_login(op),
                        _ => Ok(false),
                    })
                    .unwrap_or(Ok(false))
                })
                .await
                .map(|()| None)
            };
            let _ = this.update(cx, |screen, cx| {
                if let Ok(app) = &mut screen.0 {
                    if let Err(error) = app.login.finish(op, result) {
                        app.failure = Some(format!("{error:#}"));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_login(&mut self, op: LoginOp) -> Result<bool> {
        let Some(next) = op.settings(&self.settings, self.proposed.as_ref()) else {
            return Ok(false);
        };
        self.layout.save(&next)?;
        if op == LoginOp::Setup {
            // 保存後のワーカーエラーでは、保存済み設定と一致する登録を維持する。
            if let Err(error) = self.apply_configuration(next) {
                self.failure = Some(format!("{error:#}"));
            }
        } else {
            if let Some(proposal) = self.proposed.as_mut() {
                proposal.auto_start = next.auto_start;
            }
            self.settings = next;
        }
        Ok(true)
    }

    fn configure(&mut self, settings: Settings) -> Result<()> {
        self.layout.save(&settings)?;
        self.apply_configuration(settings)
    }

    fn apply_configuration(&mut self, settings: Settings) -> Result<()> {
        self.worker
            .send(Command::Configure(settings.clone()))
            .context(t!("error.resume"))?;
        self.settings = settings;
        self.proposed = None;
        self.offset = 0;
        if self.settings.enabled {
            self.report = Report::default();
        } else {
            self.report.peers.clear();
        }
        if self.manager.is_none() {
            self.page = Page::Overview;
        }
        Ok(())
    }

    fn check_folders(
        &mut self,
        cx: &mut Context<Screen>,
        work: impl Future<Output = Result<FolderUpdate>> + Send + 'static,
    ) {
        let Some(editor) = &mut self.draft else {
            return;
        };
        let Some(request) = editor.begin() else {
            return;
        };
        let check = cx.background_spawn(work);
        editor.task = Some(cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |screen, cx| {
                if let Ok(app) = &mut screen.0
                    && let Some(editor) = &mut app.draft
                    && editor.finish(&request)
                {
                    match result {
                        Ok(FolderUpdate::Choices(choices)) => editor.choices = Some(choices),
                        Ok(FolderUpdate::Apply(folders)) => {
                            // 検証中にトレイから変更された設定も引き継ぐ。
                            if !app.settings.configured() {
                                app.settings.folders = folders;
                                app.draft = None;
                            } else if let Err(error) = app.configure(Settings {
                                folders,
                                ..app.settings.clone()
                            }) {
                                app.failure = Some(format!("{error:#}"));
                            } else {
                                app.draft = None;
                            }
                        }
                        Err(error) => {
                            if editor.choices.is_none() {
                                app.draft = None;
                            }
                            app.failure = Some(format!("{error:#}"));
                        }
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn handle(
        &mut self,
        action: Action,
        window: Option<&mut Window>,
        cx: &mut Context<Screen>,
    ) -> Result<()> {
        let clipboard = |cx: &App| {
            cx.read_from_clipboard()
                .and_then(|v| v.text())
                .unwrap_or_default()
        };
        match action {
            Action::Manage(edit) => {
                self.manage(edit, window.context(t!("error.no_window"))?, cx)?
            }
            Action::Language(language) => {
                if self.settings.language != language {
                    // 表示言語はこの端末だけに適用し、同期処理は再起動しない。
                    let next = Settings {
                        language,
                        ..self.settings.clone()
                    };
                    self.layout.save(&next)?;
                    self.settings = next;
                    if let Some(proposal) = &mut self.proposed {
                        proposal.language = language;
                    }
                    language.apply();
                    cx.refresh_windows();
                }
            }
            Action::ConflictMode(conflict_mode) => {
                if self.settings.conflict_mode == conflict_mode {
                    return Ok(());
                }
                let next = Settings {
                    conflict_mode,
                    ..self.settings.clone()
                };
                self.layout.save(&next)?;
                self.worker.send(Command::Configure(next.clone()))?;
                if let Some(proposal) = &mut self.proposed {
                    proposal.conflict_mode = conflict_mode;
                }
                self.settings = next;
            }
            Action::ToggleInvisible | Action::ConfirmExclusionOff => {
                let (page, change) = self.page.invisible_action(
                    self.settings.excluded_skills.exclude_invisible,
                    matches!(action, Action::ConfirmExclusionOff),
                );
                if let Some(enabled) = change {
                    let mut rules = self.settings.excluded_skills.clone();
                    rules.exclude_invisible = enabled;
                    rules.body_hits = Default::default();
                    self.save_exclusions(rules)?;
                }
                self.page = page;
            }
            Action::AutoStart => {
                if self.login.pending.is_some() {
                    return Ok(());
                }
                let op = LoginOp::Toggle(!self.settings.auto_start);
                if let Some(issue) = self.login.issue {
                    self.start_login(LoginOp::Repair(issue), cx);
                } else if self.settings.configured() {
                    self.start_login(op, cx);
                } else {
                    self.save_login(op)?;
                }
            }
            Action::EditFolders => {
                if self.draft.is_none() {
                    self.proposed = None;
                    self.draft = Some(FolderEditor::default());
                    let layout = self.layout.clone();
                    let selected = self.settings.folders.clone();
                    self.check_folders(cx, async move {
                        Folders::new(&layout, &selected).map(FolderUpdate::Choices)
                    });
                }
            }
            Action::CloseFolders => self.draft = None,
            Action::Select(i) => {
                if let Some(draft) = self.draft.as_mut().and_then(FolderEditor::editable) {
                    draft.toggle(i);
                }
            }
            Action::ApplyFolders => {
                if let Some(draft) = self.draft.as_mut().and_then(FolderEditor::editable) {
                    let draft = draft.clone();
                    let data = self.layout.data.clone();
                    self.check_folders(
                        cx,
                        async move { draft.checked(&data).map(FolderUpdate::Apply) },
                    );
                }
            }
            Action::Paste => {
                if let Some(draft) = self.draft.as_mut().and_then(FolderEditor::editable) {
                    let mut draft = draft.clone();
                    let text = clipboard(cx);
                    let path = std::path::Path::new(text.trim().trim_matches('"'));
                    let absolute = match path.strip_prefix("~") {
                        Ok(relative) => self.layout.home.join(relative),
                        Err(_) => path.to_owned(),
                    };
                    self.check_folders(cx, async move {
                        draft.add(absolute)?;
                        Ok(FolderUpdate::Choices(draft))
                    });
                }
            }
            Action::Pick => {
                if let Some(draft) = self.draft.as_mut().and_then(FolderEditor::editable) {
                    let mut draft = draft.clone();
                    let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: true,
                        prompt: Some(t!("folders.picker").into()),
                    });
                    self.check_folders(cx, async move {
                        let Ok(Ok(paths)) = prompt.await else {
                            anyhow::bail!(t!("error.picker"));
                        };
                        for path in paths.unwrap_or_default() {
                            draft.add(path)?;
                        }
                        Ok(FolderUpdate::Choices(draft))
                    });
                }
            }
            Action::Offset(offset) => self.offset = offset,
            Action::Compare(backup) => self.history.compare(backup, &self.report, &self.layout, cx),
            Action::Choose(choice) => self.history.choose(choice, &self.report),
            Action::Conflicts(only) => {
                self.history = history::History::new(only);
                self.page = Page::History;
                self.offset = 0;
            }
            Action::Page(page) => {
                self.history = history::History::default();
                self.manager = if page == Page::Skills {
                    Some(Box::new(management::Manager::start(
                        &self.settings,
                        window.context(t!("error.no_window"))?,
                        cx,
                    )))
                } else {
                    None
                };
                self.page = page;
                self.offset = 0;
                self.draft = None;
                self.proposed = None;
            }
            Action::Local | Action::Create | Action::Join => {
                if self.login.pending == Some(LoginOp::Setup) {
                    return Ok(());
                }
                let key = match action {
                    Action::Local => String::new(),
                    Action::Create => random_key()?,
                    _ => Settings::parse(&clipboard(cx))?,
                };
                self.proposed = Some(Settings {
                    key,
                    local_only: matches!(action, Action::Local),
                    enabled: true,
                    manual: None,
                    ..self.settings.clone()
                });
            }
            Action::Cancel => self.proposed = None,
            Action::Accept => {
                let next = self.proposed.clone().context(t!("error.no_group"))?;
                if !self.settings.configured() && next.auto_start {
                    self.start_login(LoginOp::Setup, cx);
                } else {
                    self.configure(next)?;
                }
            }
            Action::Toggle => self.configure(Settings {
                enabled: !self.settings.enabled,
                ..self.settings.clone()
            })?,
            Action::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.settings.invite()));
                self.notice = Some((t!("group.copied").into(), now() + 5));
            }
            Action::Scan => {
                self.worker.send(Command::Scan)?;
                self.notice = Some((t!("overview.scan_requested").into(), now() + 3));
            }
            Action::Direct | Action::Clear => {
                let manual = if matches!(action, Action::Direct) {
                    let ip: Ipv4Addr = clipboard(cx).trim().parse().context(t!("error.copy_ip"))?;
                    ensure!(
                        ip.is_private()
                            || ip.is_link_local()
                            || matches!(ip.octets(), [100, 64..=127, _, _]),
                        t!("error.ip")
                    );
                    Some(ip)
                } else {
                    None
                };
                self.configure(Settings {
                    manual,
                    ..self.settings.clone()
                })?;
            }
            Action::Restore(request) => {
                ensure!(self.settings.enabled, t!("error.resume_first"));
                self.worker.send(Command::Restore(request))?;
                self.history.choose(history::Choice::Close, &self.report);
                self.notice = Some((t!("history.requested").into(), now() + 3));
            }
            Action::CancelRestore => self.worker.send(Command::CancelRestore)?,
            Action::Approve(token) => self.worker.send(Command::Approve(token))?,
            Action::Open(index) => cx.open_with_system(&self.settings.folders[index]),
        }
        Ok(())
    }

    fn picker<T: Copy + PartialEq>(
        id: &'static str,
        current: T,
        options: [(T, SharedString); 3],
        action: fn(T) -> Action,
        cx: &Context<Screen>,
    ) -> Div {
        let mut choices = row()
            .h(px(44.))
            .rounded_lg()
            .bg(rgb(0xe5ebf2))
            .p_1()
            .gap_1();
        for (index, (choice, name)) in options.into_iter().enumerate() {
            let selected = choice == current;
            let tab = row()
                .h_full()
                .flex_1()
                .justify_center()
                .rounded_md()
                .when(selected, |d| d.bg(rgb(TEAL)))
                .when(!selected, |d| d.hover(|s| s.bg(rgb(WHITE))))
                .child(bold(name, 14., if selected { WHITE } else { INK }));
            choices = choices.child(clickable((id, index), tab, action(choice), cx));
        }
        choices
    }

    fn language_picker(&self, cx: &Context<Screen>) -> Div {
        card()
            .child(
                stack()
                    .gap_1()
                    .child(bold(t!("language.label"), 15., INK))
                    .child(label(t!("language.hint"), 13., MUTED)),
            )
            .child(Self::picker(
                "language",
                self.settings.language,
                [
                    (Language::System, t!("language.auto").into()),
                    (Language::Ja, "日本語".into()),
                    (Language::En, "English".into()),
                ],
                Action::Language,
                cx,
            ))
    }

    fn sync_error(&self) -> Option<String> {
        self.failure
            .clone()
            .or_else(|| self.report.error.as_ref().map(|e| format!("{e:#}")))
    }

    fn sidebar(&self, cx: &Context<Screen>) -> Div {
        let first = !self.settings.configured();
        let mut rail = stack()
            .h_full()
            .flex_shrink_0()
            .bg(rgb(NAVY))
            .p_6()
            .gap_2()
            .w(px(if first { 310. } else { 216. }))
            .child(brand());
        if first {
            rail = rail.child(
                stack()
                    .flex_1()
                    .justify_center()
                    .gap_4()
                    .child(
                        row()
                            .justify_center()
                            .child(img("skill-sync.svg").w(px(240.)).h(px(72.))),
                    )
                    .child(
                        stack()
                            .mt_3()
                            .child(bold(t!("home.headline"), 26., WHITE))
                            .child(bold(t!("home.subhead"), 26., WHITE)),
                    )
                    .child(label(t!("home.description"), 14., LIGHT)),
            );
        } else {
            rail = rail.child(div().h_8());
        }
        for (page, symbol, title) in PAGES {
            if first && page != Page::Preferences {
                continue;
            }
            let selected = self.page == page
                || (self.page == Page::ConfirmExclusionOff && page == Page::Preferences);
            let ink = if selected { MINT } else { 0xc3cfe3 };
            let tab = row()
                .gap_3()
                .h(px(44.))
                .px_3()
                .rounded_lg()
                .when(selected, |d| d.bg(rgb(0x263b54)))
                .hover(|d| d.bg(rgb(0x2a405c)))
                .child(icon(symbol, 18., ink))
                .child(bold(t!(title), 14., ink));
            rail = rail.child(clickable(title, tab, Action::Page(page), cx));
        }
        if !first {
            rail = rail.child(div().flex_1());
        }
        rail.child(
            stack()
                .mt_2()
                .border_t_1()
                .border_color(rgb(0x334462))
                .pt_4()
                .gap_1()
                .child(label(t!("home.computer"), 12., LIGHT))
                .child(
                    row()
                        .gap_2()
                        .child(icon("desktop", 16., LIGHT))
                        .child(bold(self.layout.name.clone(), 14., WHITE).truncate()),
                ),
        )
    }

    fn edit_folders(&self, editor: &FolderEditor, cx: &Context<Screen>) -> Div {
        let cancel = button(
            t!("common.cancel"),
            "history",
            false,
            Action::CloseFolders,
            cx,
        );
        let mut list = card().child(bold(t!("folders.title"), 19., INK));
        let Some(draft) = editor.choices.as_ref().filter(|_| editor.pending.is_none()) else {
            return list
                .child(label(t!("folders.checking"), 14., MUTED))
                .child(row().child(cancel));
        };
        list = list.child(label(t!("folders.description"), 13., MUTED));
        for (i, path) in draft.candidates.iter().enumerate() {
            let selected = draft.selected.contains(path);
            let entry = row()
                .gap_3()
                .py_1()
                .rounded_md()
                .hover(|d| d.bg(rgb(BG)))
                .child(checkbox(selected))
                .child(label(folders::display(&self.layout.home, path), 14., INK).flex_1());
            list = list.child(clickable(("choice", i), entry, Action::Select(i), cx));
        }
        list.child(label(t!("folders.hint"), 13., MUTED))
            .child(
                row()
                    .flex_wrap()
                    .gap_2()
                    .child(button(t!("folders.add"), "plus", false, Action::Pick, cx))
                    .child(button(
                        t!("folders.paste"),
                        "copy",
                        false,
                        Action::Paste,
                        cx,
                    )),
            )
            .child(
                row()
                    .gap_3()
                    .pt_3()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(button(
                        t!("folders.apply"),
                        "folder",
                        true,
                        Action::ApplyFolders,
                        cx,
                    ))
                    .child(cancel),
            )
    }

    fn folders(&self, cx: &Context<Screen>) -> Div {
        let excluded = self.settings.excluded_skills.names().len();
        let rules = self.settings.excluded_skills.rule_count();
        let exceptions = self.settings.excluded_skills.exceptions().len();
        let mut body = card().child(
            row()
                .gap_2()
                .child(bold(t!("folders.heading"), 15., INK).flex_1())
                .child(button(
                    t!("folders.edit"),
                    "plus",
                    false,
                    Action::EditFolders,
                    cx,
                )),
        );
        for (index, path) in self.settings.folders.iter().enumerate() {
            let short = folders::display(&self.layout.home, path);
            let name = if short.starts_with("~/.claude") {
                "Claude Code".into()
            } else if short.starts_with("~/.codex") || short.starts_with("~/.agents") {
                "Codex".into()
            } else {
                t!("folders.custom")
            };
            let item = row()
                .gap_3()
                .child(icon("folder", 17., MUTED))
                .child(bold(name, 13., INK).w(px(110.)))
                .child(label(short, 13., MUTED).flex_1());
            body = if self.report.checked > 0 {
                body.child(clickable(
                    ("folder", index),
                    item.child(icon("arrow", 15., TEAL)),
                    Action::Open(index),
                    cx,
                ))
            } else {
                body.child(item)
            };
        }
        body.child(label(t!("folders.duplicates"), 12., MUTED))
            .child(
                row()
                    .gap_3()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .pt_3()
                    .child(icon("filter", 17., TEAL))
                    .child(
                        label(
                            if exceptions > 0 {
                                t!(
                                    "folders.exceptions",
                                    manual = excluded,
                                    rules = rules,
                                    count = exceptions
                                )
                                .into_owned()
                            } else if rules > 0 {
                                t!("folders.rules", manual = excluded, count = rules).into_owned()
                            } else if excluded == 0 {
                                t!("folders.choose").to_string()
                            } else {
                                counted!("folders.excluded", excluded)
                            },
                            13.,
                            MUTED,
                        )
                        .flex_1(),
                    )
                    .child(button(
                        t!("nav.skills"),
                        "layers",
                        false,
                        Action::Page(Page::Skills),
                        cx,
                    )),
            )
    }

    fn pairing(&self, cx: &Context<Screen>) -> Div {
        if self.login.pending == Some(LoginOp::Setup) {
            return card().child(label(t!("preview.loading"), 14., MUTED)).when(
                self.proposed.is_some(),
                |d| {
                    d.child(button(
                        t!("common.cancel"),
                        "history",
                        false,
                        Action::Cancel,
                        cx,
                    ))
                },
            );
        }
        if let Some(proposal) = &self.proposed {
            let confirmation = if proposal.local_only {
                card()
                    .child(bold(t!("local.title"), 18., INK))
                    .child(label(t!("local.confirm"), 14., MUTED))
                    .when(!self.settings.key.is_empty(), |d| {
                        d.child(label(t!("local.leave"), 13., TEAL))
                    })
            } else {
                card()
                    .child(bold(
                        t!("group.name", id = proposal.fingerprint()).into_owned(),
                        18.,
                        INK,
                    ))
                    .child(label(t!("group.confirm"), 14., MUTED))
                    .child(label(t!("group.warning"), 13., TEAL))
            };
            return confirmation.child(
                row()
                    .gap_3()
                    .child(button(t!("group.start"), "sync", true, Action::Accept, cx))
                    .child(button(
                        t!("common.cancel"),
                        "history",
                        false,
                        Action::Cancel,
                        cx,
                    )),
            );
        }
        stack()
            .gap_3()
            .child(button(t!("group.create"), "plus", true, Action::Create, cx))
            .child(button(t!("group.join"), "join", false, Action::Join, cx))
            .when(!self.settings.local_only, |d| {
                d.child(button(
                    t!("local.title"),
                    "desktop",
                    false,
                    Action::Local,
                    cx,
                ))
            })
    }

    fn login_switch(&self, cx: &Context<Screen>) -> gpui::AnyElement {
        if self.login.pending.is_some() {
            return row()
                .justify_between()
                .py_1()
                .child(bold(t!("startup.label"), 14., INK))
                .child(label(t!("preview.loading"), 13., MUTED))
                .into_any_element();
        }
        let on = self.settings.auto_start && self.login.issue.is_none();
        let content = row()
            .gap_3()
            .py_1()
            .child(
                stack()
                    .flex_1()
                    .child(bold(t!("startup.label"), 14., INK))
                    .child(label(
                        match self.login.issue {
                            Some(LoginIssue::Missing) => t!("startup.missing"),
                            Some(LoginIssue::Other) => t!("startup.other"),
                            Some(LoginIssue::Unreadable) => t!("startup.unreadable"),
                            None if cfg!(target_os = "macos") => t!("startup.mac"),
                            None => t!("startup.windows"),
                        },
                        12.,
                        MUTED,
                    )),
            )
            .child(bold(
                if on {
                    t!("common.on")
                } else {
                    t!("common.off")
                },
                13.,
                if on { TEAL } else { MUTED },
            ))
            .child(switch(on));
        clickable("login-switch", content, Action::AutoStart, cx).into_any_element()
    }

    fn invisible_switch(&self, cx: &Context<Screen>) -> Div {
        let on = self.settings.excluded_skills.exclude_invisible;
        let control = row()
            .gap_3()
            .child(bold(
                if on {
                    t!("common.on")
                } else {
                    t!("common.off")
                },
                13.,
                if on { TEAL } else { MUTED },
            ))
            .child(switch(on));
        card().child(
            row()
                .gap_3()
                .child(
                    stack()
                        .gap_1()
                        .flex_1()
                        .child(bold(t!("invisible.title"), 15., INK))
                        .child(label(t!("invisible.hint"), 13., MUTED)),
                )
                .child(clickable(
                    "invisible-switch",
                    control,
                    Action::ToggleInvisible,
                    cx,
                )),
        )
    }

    fn confirm_exclusion_off(cx: &Context<Screen>) -> Div {
        card()
            .child(bold(t!("invisible.confirm"), 17., INK))
            .child(label(t!("invisible.risk"), 14., 0x993b26))
            .child(label(t!("invisible.exception"), 14., MUTED))
            // スイッチをダブルクリックしてもオフにならないよう、確定を左に置く。
            .child(
                row()
                    .gap_3()
                    .justify_end()
                    .child(clickable(
                        "confirm-exclusion-off",
                        warning_button(t!("invisible.disable"), "filter"),
                        Action::ConfirmExclusionOff,
                        cx,
                    ))
                    .child(button(
                        t!("common.cancel"),
                        "back",
                        false,
                        Action::Page(Page::Preferences),
                        cx,
                    )),
            )
    }

    fn conflict_picker(&self, cx: &Context<Screen>) -> Div {
        let mode = self.settings.conflict_mode;
        let hint = match mode {
            ConflictMode::Automatic => t!("conflict.automatic_hint"),
            ConflictMode::Safe => t!("conflict.safe_hint"),
            ConflictMode::Always => t!("conflict.always_hint"),
        };
        card()
            .child(
                stack()
                    .gap_1()
                    .child(bold(t!("conflict.mode"), 15., INK))
                    .child(label(hint, 13., MUTED)),
            )
            .child(Self::picker(
                "conflict-mode",
                mode,
                [
                    (ConflictMode::Automatic, t!("conflict.automatic").into()),
                    (ConflictMode::Safe, t!("conflict.safe").into()),
                    (ConflictMode::Always, t!("conflict.always").into()),
                ],
                Action::ConflictMode,
                cx,
            ))
    }

    fn welcome(&self, cx: &Context<Screen>) -> Div {
        stack()
            .gap_5()
            .child(
                stack()
                    .gap_2()
                    .child(bold(t!("home.title"), 26., INK))
                    .child(label(t!("home.intro"), 14., MUTED)),
            )
            .child(self.folders(cx))
            .child(self.login_switch(cx))
            .child(self.pairing(cx))
            .child(row().gap_2().child(icon("lock", 15., TEAL)).child(label(
                t!("home.encrypted"),
                13.,
                TEAL,
            )))
    }

    fn overview(&self, cx: &Context<Screen>) -> Div {
        let r = &self.report;
        let count = r
            .peers
            .values()
            .filter(|peer| peer.compatible && now().saturating_sub(peer.seen) < 20)
            .count();
        let mut metrics = vec![(t!("overview.skills"), r.skills.len())];
        if !self.settings.local_only {
            metrics.push((t!("overview.online"), count));
        }
        metrics.push((t!("folders.heading"), r.folders));
        let stats = row()
            .gap_3()
            .children(metrics.into_iter().map(|(name, total)| {
                card()
                    .flex_1()
                    .gap_1()
                    .child(label(name, 13., MUTED))
                    .child(bold(
                        if r.checked == 0 {
                            "–".into()
                        } else {
                            total.to_string()
                        },
                        28.,
                        INK,
                    ))
            }));
        let mut devices = card().child(
            row()
                .justify_between()
                .child(bold(t!("overview.devices"), 16., INK))
                .child(button(t!("group.copy"), "copy", true, Action::Copy, cx)),
        );
        if r.peers.is_empty() {
            devices = devices.child(label(t!("overview.empty"), 14., MUTED));
        }
        for peer in r.peers.values() {
            let online = peer.compatible && now().saturating_sub(peer.seen) < 20;
            devices = devices.child(
                row()
                    .gap_3()
                    .child(icon("desktop", 20., MUTED))
                    .child(bold(peer.name.clone(), 14., INK).flex_1().truncate())
                    .child(label(
                        format!("{}    {}", peer.ip, elapsed(peer.seen)),
                        13.,
                        MUTED,
                    ))
                    .child(badge(
                        if !peer.compatible {
                            t!("overview.update_required")
                        } else if online {
                            t!("overview.connected")
                        } else {
                            t!("overview.disconnected")
                        },
                        online,
                    )),
            );
        }
        let mut body = stack()
            .gap_4()
            .child(stats)
            .when(
                r.history
                    .iter()
                    .any(|b| b.conflict && b.skill.as_ref().is_none_or(|s| s.selected.is_none())),
                |d| {
                    d.child(
                        row()
                            .gap_3()
                            .justify_between()
                            .child(label(
                                if r.awaiting_choice {
                                    t!("conflict.waiting")
                                } else {
                                    t!("history.saved")
                                },
                                14.,
                                if r.awaiting_choice { 0x993b26 } else { INK },
                            ))
                            .child(button(
                                t!("history.conflicts"),
                                "history",
                                false,
                                Action::Conflicts(true),
                                cx,
                            )),
                    )
                },
            )
            .child(if self.settings.local_only {
                self.local_status()
            } else {
                devices
            })
            .child(self.folders(cx));
        if self.settings.enabled {
            let msg = if r.checked == 0 {
                t!("overview.checking").into()
            } else {
                t!(
                    "overview.summary",
                    time = elapsed(r.checked),
                    changed = r.changed,
                    skipped = r.skipped
                )
                .into_owned()
            };
            body = body.child(
                row()
                    .justify_between()
                    .child(label(msg, 12., MUTED))
                    .child(button(t!("overview.scan"), "sync", false, Action::Scan, cx)),
            );
        }
        body
    }

    fn pager(&self, total: usize, cx: &Context<Screen>) -> Div {
        let mut bar = row().gap_3();
        if self.offset > 0 {
            bar = bar.child(button(
                t!("common.previous"),
                "history",
                false,
                Action::Offset(self.offset.saturating_sub(ROWS)),
                cx,
            ));
        }
        bar = bar.child(label(
            format!("{} / {}", self.offset / ROWS + 1, total.div_ceil(ROWS)),
            13.,
            MUTED,
        ));
        if self.offset + ROWS < total {
            bar = bar.child(button(
                t!("common.next"),
                "join",
                false,
                Action::Offset(self.offset + ROWS),
                cx,
            ));
        }
        bar
    }

    fn local_status(&self) -> Div {
        let detail = if self.report.checked > 0 && self.report.folders < 2 {
            t!("local.add_folder")
        } else {
            t!("local.detail")
        };
        card()
            .child(row().gap_2().child(icon("desktop", 18., TEAL)).child(bold(
                t!("local.title"),
                16.,
                INK,
            )))
            .child(label(detail, 14., MUTED))
    }

    fn contents(&self, cx: &Context<Screen>) -> Div {
        match self.page {
            Page::Overview => self.overview(cx),
            Page::ConfirmExclusionOff => Self::confirm_exclusion_off(cx),
            Page::Preferences => stack()
                .gap_4()
                .child(self.language_picker(cx))
                .child(self.invisible_switch(cx))
                .child(self.conflict_picker(cx))
                .child(card().child(self.login_switch(cx))),
            Page::Connection if self.settings.local_only => stack()
                .gap_4()
                .child(self.local_status())
                .child(self.pairing(cx)),
            Page::Connection => {
                let mut connection = card()
                    .child(bold(t!("connection.title"), 16., INK))
                    .child(label(t!("connection.hint"), 13., MUTED))
                    .child(row().child(button(
                        t!("connection.connect"),
                        "join",
                        false,
                        Action::Direct,
                        cx,
                    )));
                if let Some(ip) = self.settings.manual {
                    connection = connection.child(
                        row()
                            .gap_4()
                            .child(label(ip.to_string(), 14., INK))
                            .child(button(
                                t!("connection.clear"),
                                "history",
                                false,
                                Action::Clear,
                                cx,
                            )),
                    );
                }
                stack()
                    .gap_4()
                    .child(
                        card()
                            .child(
                                row()
                                    .justify_between()
                                    .child(bold(
                                        t!("group.name", id = self.settings.fingerprint())
                                            .into_owned(),
                                        16.,
                                        INK,
                                    ))
                                    .child(button(
                                        t!("group.copy"),
                                        "copy",
                                        true,
                                        Action::Copy,
                                        cx,
                                    )),
                            )
                            .child(label(t!("connection.switch"), 13., MUTED))
                            .child(self.pairing(cx)),
                    )
                    .child(connection)
            }
            Page::Skills => self
                .manager
                .as_ref()
                .expect("management page")
                .panel(self, cx),
            Page::History => self.history_panel(cx),
        }
    }

    fn render_app(&self, cx: &Context<Screen>) -> Div {
        if self.page == Page::Skills {
            return self.contents(cx);
        }
        let mut body = stack().gap_4().p_8();
        let first = !self.settings.configured();
        if matches!(self.page, Page::Preferences | Page::ConfirmExclusionOff) {
            body = body.child(
                row()
                    .justify_between()
                    .child(bold(t!("nav.settings"), 25., INK))
                    .when(first, |d| {
                        d.child(button(
                            t!("nav.back_home"),
                            "back",
                            false,
                            Action::Page(Page::Overview),
                            cx,
                        ))
                    }),
            );
        } else if !first && self.draft.is_none() {
            let title = PAGES.iter().find(|v| v.0 == self.page).unwrap().2;
            let status = Status::current(&self.settings, &self.report, self.busy);
            let ok = matches!(status, Status::Ready | Status::Syncing);
            let toggle = if self.settings.enabled {
                (t!("overview.pause"), "pause")
            } else {
                (t!("overview.resume"), "play")
            };
            body = body.child(
                row()
                    .gap_4()
                    .child(bold(t!(title), 25., INK))
                    .child(badge(status.label(), ok))
                    .child(div().flex_1())
                    .child(button(toggle.0, toggle.1, false, Action::Toggle, cx)),
            );
        }
        if let Some(error) = self
            .sync_error()
            .or_else(|| self.report.network_error.as_ref().map(ToString::to_string))
        {
            body = body.child(
                label(error, 13., 0x993b26)
                    .p_3()
                    .bg(rgb(0xffeee9))
                    .rounded_lg(),
            );
        }
        if let Some((token, n)) = &self.report.pending_delete {
            body = body.child(
                row()
                    .gap_4()
                    .child(bold(counted!("deletion.pending", *n), 14., INK))
                    .when(self.report.pending_restore, |d| {
                        d.child(button(
                            t!("common.cancel"),
                            "history",
                            false,
                            Action::CancelRestore,
                            cx,
                        ))
                    })
                    .child(button(
                        t!("deletion.approve"),
                        "sync",
                        false,
                        Action::Approve(token.clone()),
                        cx,
                    )),
            );
        }
        if let Some((message, _)) = &self.notice {
            body = body.child(
                label(message.clone(), 13., TEAL)
                    .p_3()
                    .bg(rgb(0xdff6ee))
                    .rounded_lg(),
            );
        }
        body = body.child(if let Some(draft) = &self.draft {
            self.edit_folders(draft, cx)
        } else if first && self.page == Page::Overview {
            self.welcome(cx)
        } else {
            self.contents(cx)
        });
        row().size_full().bg(rgb(BG)).child(self.sidebar(cx)).child(
            div()
                .id((
                    "content",
                    if self.draft.is_some() {
                        5
                    } else {
                        self.page as usize + self.offset
                    },
                ))
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .child(body),
        )
    }
}

impl Render for Screen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.0 {
            Ok(app) => app.render_app(cx),
            Err(err) => stack()
                .size_full()
                .bg(rgb(BG))
                .p_8()
                .gap_3()
                .child(bold(t!("error.launch"), 23., INK))
                .child(label(format!("{err:#}"), 15., MUTED)),
        }
    }
}

#[test]
fn disabling_invisible_exclusion_requires_a_separate_confirmation() {
    let (prompt, change) = Page::Preferences.invisible_action(true, false);
    assert!(prompt == Page::ConfirmExclusionOff && change.is_none());
    let (cancelled, change) = prompt.invisible_action(true, false);
    assert!(cancelled == Page::Preferences && change.is_none());
    assert!(cancelled.invisible_action(true, true).1.is_none());
    assert_eq!(prompt.invisible_action(true, true).1, Some(false));
    assert_eq!(
        Page::Preferences.invisible_action(false, false).1,
        Some(true)
    );
}

#[test]
fn confirmation_buttons_can_be_built_without_reapplying_hover_styles() {
    let _ = warning_button(t!("invisible.disable"), "filter");
    let _ = warning_button(t!("rules.remove"), "trash");
}

#[test]
fn cancelled_folder_checks_cannot_update_a_reopened_editor() {
    let choices = || Folders {
        candidates: vec!["Work".into()],
        selected: vec!["Work".into()],
    };
    let mut first = FolderEditor {
        choices: Some(choices()),
        ..Default::default()
    };
    let cancelled = first.begin().unwrap();
    assert!(first.begin().is_none());
    assert!(first.editable().is_none());
    drop(first);

    let mut reopened = FolderEditor {
        choices: Some(choices()),
        ..Default::default()
    };
    let active = reopened.begin().unwrap();
    assert!(!reopened.finish(&cancelled));
    assert!(reopened.editable().is_none());
    assert!(reopened.finish(&active));
    reopened.editable().unwrap().toggle(0);
    assert!(!reopened.finish(&active));
    assert!(reopened.editable().unwrap().selected.is_empty());
}

#[test]
fn login_requests_are_serial_and_late_replies_are_ignored() {
    let mut login = Login::default();
    assert!(login.begin(LoginOp::Check));
    assert!(!login.begin(LoginOp::Toggle(false)));
    login
        .finish(LoginOp::Check, Ok(Some(LoginIssue::Missing)))
        .unwrap();
    let repair = LoginOp::Repair(LoginIssue::Missing);
    assert!(login.begin(repair));
    assert!(!login.begin(repair));
    login.finish(LoginOp::Check, Ok(None)).unwrap();
    assert_eq!(login.issue, Some(LoginIssue::Missing));
    assert_eq!(login.pending, Some(repair));
    assert!(
        login
            .finish(repair, Err(anyhow::anyhow!("denied")))
            .is_err()
    );
    assert_eq!(login.issue, Some(LoginIssue::Missing));
    assert_eq!(login.pending, None);
}

#[test]
fn login_completion_preserves_newer_edits_and_respects_cancelled_setup() {
    let original = Settings::default();
    let proposal = Settings {
        local_only: true,
        enabled: true,
        ..original.clone()
    };
    let current = Settings {
        hide_excluded_skills: true,
        ..original
    };
    assert!(LoginOp::Setup.settings(&current, None).is_none());
    let configured = LoginOp::Setup.settings(&current, Some(&proposal)).unwrap();
    assert!(configured.local_only && configured.enabled && configured.hide_excluded_skills);
    let updated = LoginOp::Toggle(false).settings(&configured, None).unwrap();
    assert!(!updated.auto_start && updated.hide_excluded_skills && updated.enabled);
}
