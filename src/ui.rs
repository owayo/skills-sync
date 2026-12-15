use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, ClipboardItem, Context, Div, FontWeight, SharedString, Window, div, img, prelude::*, px,
    rgb,
};
use std::{fs::File, net::Ipv4Addr};

use crate::{
    folders::{self, Folders},
    icons::icon,
    model::{Backup, now, random_key},
    runtime::{Command, Layout, Report, Settings, Worker},
    tray::Status,
};

mod desktop;
mod management;
mod search;
pub use desktop::launch;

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
}
const PAGES: [(Page, &str, &str); 4] = [
    (Page::Overview, "home", "同期状況"),
    (Page::Skills, "layers", "スキル管理"),
    (Page::History, "history", "変更履歴"),
    (Page::Connection, "key", "接続設定"),
];

#[derive(Clone)]
enum Action {
    Manage(management::Edit),
    AutoStart,
    EditFolders,
    Pick,
    Paste,
    Select(usize),
    ApplyFolders,
    CloseFolders,
    Page(Page),
    Offset(usize),
    Create,
    Join,
    Accept,
    Cancel,
    Copy,
    Toggle,
    Scan,
    Direct,
    Clear,
    Restore(Backup),
    Approve(String),
    Open(usize),
}

struct Dashboard {
    _lock: File,
    layout: Layout,
    settings: Settings,
    proposed: Option<Settings>,
    draft: Option<Folders>,
    manager: Option<Box<management::Manager>>,
    worker: Worker,
    report: Report,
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
        0..=2 => "たった今".into(),
        s @ 3..=59 => format!("{s} 秒前"),
        s @ 60..=3599 => format!("{} 分前", s / 60),
        s @ 3600..=86399 => format!("{} 時間前", s / 3600),
        s => format!("{} 日前", s / 86400),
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
    text: &'static str,
    symbol: &'static str,
    primary: bool,
    action: Action,
    cx: &Context<Screen>,
) -> impl IntoElement {
    clickable(text, button_body(text, symbol, primary), action, cx)
}

fn button_body(text: &'static str, symbol: &'static str, primary: bool) -> Div {
    let (base, ink, edge, hover) = if primary {
        (TEAL, WHITE, TEAL, 0x066759)
    } else {
        (WHITE, INK, LINE, 0xeff4f8)
    };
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
    fn configure(&mut self, settings: Settings) -> Result<()> {
        crate::startup::save(&self.layout, &self.settings, &settings)?;
        self.worker
            .send(Command::Configure(settings.clone()))
            .context("同期を再開できません")?;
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
                self.manage(edit, window.context("ウィンドウがありません")?, cx)?
            }
            Action::AutoStart => {
                let mut next = self.settings.clone();
                next.auto_start = !next.auto_start;
                if !next.key.is_empty() {
                    crate::startup::save(&self.layout, &self.settings, &next)?;
                }
                if let Some(proposal) = self.proposed.as_mut() {
                    proposal.auto_start = next.auto_start;
                }
                self.settings = next;
            }
            Action::EditFolders => {
                self.proposed = None;
                self.draft = Some(Folders::new(&self.layout, &self.settings.folders)?);
            }
            Action::CloseFolders => self.draft = None,
            Action::Select(i) => {
                if let Some(draft) = &mut self.draft {
                    draft.toggle(i);
                }
            }
            Action::ApplyFolders => {
                if let Some(draft) = &self.draft {
                    let folders = draft.checked(&self.layout.data)?;
                    if self.settings.key.is_empty() {
                        self.settings.folders = folders;
                    } else {
                        self.configure(Settings {
                            folders,
                            ..self.settings.clone()
                        })?;
                    }
                    self.draft = None;
                }
            }
            Action::Paste => {
                let text = clipboard(cx);
                let path = std::path::Path::new(text.trim().trim_matches('"'));
                let absolute = match path.strip_prefix("~") {
                    Ok(relative) => self.layout.home.join(relative),
                    Err(_) => path.to_owned(),
                };
                if let Some(draft) = &mut self.draft {
                    draft.add(absolute)?;
                }
            }
            Action::Pick => {
                let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: Some("同期フォルダを追加".into()),
                });
                cx.spawn(async move |this, cx| {
                    let result = prompt.await;
                    let _ = this.update(cx, |screen, cx| {
                        if let Ok(app) = &mut screen.0
                            && let Some(draft) = &mut app.draft
                        {
                            app.failure = match result {
                                Ok(Ok(Some(paths))) => paths
                                    .into_iter()
                                    .try_for_each(|p| draft.add(p))
                                    .err()
                                    .map(|e| e.to_string()),
                                Ok(Ok(None)) => None,
                                _ => Some(
                                    "フォルダを選択できません。パスを貼り付けてください。".into(),
                                ),
                            };
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Action::Offset(offset) => self.offset = offset,
            Action::Page(page) => {
                self.manager = if page == Page::Skills {
                    Some(Box::new(management::Manager::start(
                        &self.settings,
                        window.context("ウィンドウがありません")?,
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
            Action::Create | Action::Join => {
                let key = if matches!(action, Action::Create) {
                    random_key()?
                } else {
                    Settings::parse(&clipboard(cx))?
                };
                self.proposed = Some(Settings {
                    key,
                    enabled: true,
                    manual: None,
                    ..self.settings.clone()
                });
            }
            Action::Cancel => self.proposed = None,
            Action::Accept => {
                self.configure(self.proposed.clone().context("グループが未選択です")?)?
            }
            Action::Toggle => self.configure(Settings {
                enabled: !self.settings.enabled,
                ..self.settings.clone()
            })?,
            Action::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.settings.invite()));
                self.notice = Some((
                    "参加キーをコピーしました。信頼できる PC にだけ渡してください。".into(),
                    now() + 5,
                ));
            }
            Action::Scan => {
                self.worker.send(Command::Scan)?;
                self.notice = Some(("フォルダの再確認を依頼しました。".into(), now() + 3));
            }
            Action::Direct | Action::Clear => {
                let manual = if matches!(action, Action::Direct) {
                    let ip: Ipv4Addr = clipboard(cx)
                        .trim()
                        .parse()
                        .context("相手の IPv4 アドレスをコピーしてください")?;
                    ensure!(
                        ip.is_private()
                            || ip.is_link_local()
                            || matches!(ip.octets(), [100, 64..=127, _, _]),
                        "プライベート、リンクローカル、共有アドレス範囲の IPv4 を指定してください"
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
            Action::Restore(backup) => {
                ensure!(self.settings.enabled, "同期を再開してください");
                self.worker.send(Command::Restore(backup))?;
                self.notice = Some(("選んだ版の復元を依頼しました。".into(), now() + 3));
            }
            Action::Approve(token) => self.worker.send(Command::Approve(token))?,
            Action::Open(index) => cx.open_with_system(&self.settings.folders[index]),
        }
        Ok(())
    }

    fn sidebar(&self, cx: &Context<Screen>) -> Div {
        let first = self.settings.key.is_empty();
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
                            .child(bold("いつものスキルを", 26., WHITE))
                            .child(bold("どの PC でも。", 26., WHITE)),
                    )
                    .child(label(
                        "同じ参加キーを使う PC 間で、スキルの変更を自動で同期します。",
                        14.,
                        LIGHT,
                    )),
            );
        } else {
            rail = rail.child(div().h_8());
            for (page, symbol, title) in PAGES {
                let selected = self.page == page;
                let ink = if selected { MINT } else { 0xc3cfe3 };
                let tab = row()
                    .gap_3()
                    .h(px(44.))
                    .px_3()
                    .rounded_lg()
                    .when(selected, |d| d.bg(rgb(0x263b54)))
                    .hover(|d| d.bg(rgb(0x2a405c)))
                    .child(icon(symbol, 18., ink))
                    .child(bold(title, 14., ink));
                rail = rail.child(clickable(title, tab, Action::Page(page), cx));
            }
            rail = rail.child(div().flex_1());
        }
        rail.child(
            stack()
                .border_t_1()
                .border_color(rgb(0x334462))
                .pt_4()
                .gap_1()
                .child(label("この PC", 12., LIGHT))
                .child(
                    row()
                        .gap_2()
                        .child(icon("desktop", 16., LIGHT))
                        .child(bold(self.layout.name.clone(), 14., WHITE).truncate()),
                ),
        )
    }

    fn edit_folders(&self, draft: &Folders, cx: &Context<Screen>) -> Div {
        let mut list = card().child(bold("同期するフォルダを選択", 19., INK))
            .child(label("選択したフォルダのスキルをグループ内で共有します。チェックを外しても、その場所のファイルは残ります。", 13., MUTED));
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
        list.child(label(
            "追加する場合は、各スキルの親フォルダを指定します。",
            13.,
            MUTED,
        ))
        .child(
            row()
                .flex_wrap()
                .gap_2()
                .child(button("フォルダを追加", "plus", false, Action::Pick, cx))
                .child(button("パスを貼り付け", "copy", false, Action::Paste, cx)),
        )
        .child(
            row()
                .gap_3()
                .pt_3()
                .border_t_1()
                .border_color(rgb(LINE))
                .child(button(
                    "選択を適用",
                    "folder",
                    true,
                    Action::ApplyFolders,
                    cx,
                ))
                .child(button(
                    "キャンセル",
                    "history",
                    false,
                    Action::CloseFolders,
                    cx,
                )),
        )
    }

    fn folders(&self, cx: &Context<Screen>) -> Div {
        let excluded = self.settings.excluded_skills.names().len();
        let mut body = card().child(
            row()
                .gap_2()
                .child(bold("同期フォルダ", 15., INK).flex_1())
                .child(button("追加・変更", "plus", false, Action::EditFolders, cx)),
        );
        for (index, path) in self.settings.folders.iter().enumerate() {
            let short = folders::display(&self.layout.home, path);
            let name = if short.starts_with("~/.claude") {
                "Claude Code"
            } else if short.starts_with("~/.codex") || short.starts_with("~/.agents") {
                "Codex"
            } else {
                "カスタム"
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
        body.child(label(
            "同じ場所を指すフォルダはひとつにまとめます。",
            12.,
            MUTED,
        ))
        .child(
            row()
                .gap_3()
                .border_t_1()
                .border_color(rgb(LINE))
                .pt_3()
                .child(icon("filter", 17., TEAL))
                .child(
                    label(
                        if excluded == 0 {
                            "この PC で同期するスキルを選べます。".to_string()
                        } else {
                            format!("この PC で {excluded} 件を同期から除外中")
                        },
                        13.,
                        MUTED,
                    )
                    .flex_1(),
                )
                .child(button(
                    "スキル管理",
                    "layers",
                    false,
                    Action::Page(Page::Skills),
                    cx,
                )),
        )
    }

    fn pairing(&self, cx: &Context<Screen>) -> Div {
        if let Some(proposal) = &self.proposed {
            return card().child(bold(format!("グループ  {}", proposal.fingerprint()), 18., INK))
                .child(label("この PC と参加中の PC のスキルを統合します。以後、変更と削除が双方向に反映されます。既存の別の版は変更履歴に残ります。", 14., MUTED))
                .child(label("参加キーを持つ人はスクリプトも変更できます。信頼できる PC だけで使ってください。", 13., TEAL))
                .child(row().gap_3()
                    .child(button("同期を開始", "sync", true, Action::Accept, cx))
                    .child(button("キャンセル", "history", false, Action::Cancel, cx)));
        }
        stack()
            .gap_3()
            .child(button(
                "新しいグループを作成",
                "plus",
                true,
                Action::Create,
                cx,
            ))
            .child(button(
                "参加キーを貼り付けて参加",
                "join",
                false,
                Action::Join,
                cx,
            ))
    }

    fn login_switch(&self, cx: &Context<Screen>) -> impl IntoElement {
        let on = self.settings.auto_start;
        let content = row()
            .gap_3()
            .py_1()
            .child(
                stack()
                    .flex_1()
                    .child(bold("PC 起動時に開始", 14., INK))
                    .child(label(
                        if cfg!(target_os = "macos") {
                            "ログイン時はメニューバーにアイコンだけを表示します。"
                        } else {
                            "ログイン時は通知領域にアイコンだけを表示します。"
                        },
                        12.,
                        MUTED,
                    )),
            )
            .child(bold(
                if on { "オン" } else { "オフ" },
                13.,
                if on { TEAL } else { MUTED },
            ))
            .child(switch(on));
        clickable("login-switch", content, Action::AutoStart, cx)
    }

    fn welcome(&self, cx: &Context<Screen>) -> Div {
        stack().gap_5()
            .child(stack().gap_2().child(bold("同期をはじめる", 26., INK))
                .child(label("最初の PC でグループを作成します。2 台目以降は、最初の PC でコピーした参加キーを使ってください。", 14., MUTED)))
            .child(self.folders(cx))
            .child(self.login_switch(cx))
            .child(self.pairing(cx))
            .child(row().gap_2().child(icon("lock", 15., TEAL))
                .child(label("PC 間の通信は暗号化されます。", 13., TEAL)))
    }

    fn overview(&self, cx: &Context<Screen>) -> Div {
        let r = &self.report;
        let count = r
            .peers
            .values()
            .filter(|(_, _, t)| now().saturating_sub(*t) < 20)
            .count();
        let stats = row().gap_3().children(
            [
                ("スキル", r.skills.len()),
                ("接続中の PC", count),
                ("同期フォルダ", r.folders),
            ]
            .map(|(name, total)| {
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
            }),
        );
        let mut devices = card().child(
            row()
                .justify_between()
                .child(bold("グループの PC", 16., INK))
                .child(button("参加キーをコピー", "copy", true, Action::Copy, cx)),
        );
        if r.peers.is_empty() {
            devices = devices.child(label("別の PC で参加キーを貼り付けると、ここに表示されます。自動検出できない場合は接続設定で IP を指定できます。", 14., MUTED));
        }
        for (name, ip, seen) in r.peers.values() {
            let online = now().saturating_sub(*seen) < 20;
            devices = devices.child(
                row()
                    .gap_3()
                    .child(icon("desktop", 20., MUTED))
                    .child(bold(name.clone(), 14., INK).flex_1().truncate())
                    .child(label(format!("{ip}    {}", elapsed(*seen)), 13., MUTED))
                    .child(badge(if online { "接続中" } else { "未接続" }, online)),
            );
        }
        let mut body = stack()
            .gap_4()
            .child(stats)
            .child(devices)
            .child(self.folders(cx));
        if self.settings.enabled {
            let msg = if r.checked == 0 {
                "フォルダを確認しています".into()
            } else {
                format!(
                    "最終確認  {}    ·    反映 {} 件    ·    対象外 {} 件",
                    elapsed(r.checked),
                    r.changed,
                    r.skipped
                )
            };
            body = body.child(
                row()
                    .justify_between()
                    .child(label(msg, 12., MUTED))
                    .child(button("再スキャン", "sync", false, Action::Scan, cx)),
            );
        }
        body
    }

    fn pager(&self, total: usize, cx: &Context<Screen>) -> Div {
        let mut bar = row().gap_3();
        if self.offset > 0 {
            bar = bar.child(button(
                "前へ",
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
                "次へ",
                "join",
                false,
                Action::Offset(self.offset + ROWS),
                cx,
            ));
        }
        bar
    }

    fn contents(&self, cx: &Context<Screen>) -> Div {
        match self.page {
            Page::Overview => self.overview(cx),
            Page::Connection => {
                let mut connection = card()
                    .child(bold("自動検出できないとき", 16., INK))
                    .child(label(
                        "参加キーが同じでも、PC 同士が通信できる必要があります。相手のプライベート IP や VPN の IPv4 アドレスを貼り付けてください。",
                        13.,
                        MUTED,
                    ))
                    .child(row().child(button(
                        "IP を貼り付けて接続",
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
                            .child(button("指定を解除", "history", false, Action::Clear, cx)),
                    );
                }
                stack().gap_4().child(card().child(self.login_switch(cx))).child(card().child(row().justify_between()
                    .child(bold(format!("グループ  {}", self.settings.fingerprint()), 16., INK))
                    .child(button("参加キーをコピー", "copy", true, Action::Copy, cx)))
                    .child(label("別のグループへ移る場合やキーを再発行する場合は、各 PC で新しい参加キーを設定します。", 13., MUTED))
                    .child(self.pairing(cx))).child(connection)
            }
            Page::Skills => self
                .manager
                .as_ref()
                .expect("management page")
                .panel(self, cx),
            Page::History => {
                let mut list = card().child(label("上書き前と削除前のファイルをこの PC に保存しています。復元すると、その内容がほかの PC にも反映されます。",14.,MUTED));
                if self.report.history.is_empty() {
                    list = list.child(bold("まだ変更履歴はありません", 14., INK));
                }
                if self.report.history.len() > ROWS {
                    list = list.child(self.pager(self.report.history.len(), cx));
                }
                for (i, backup) in self
                    .report
                    .history
                    .iter()
                    .enumerate()
                    .rev()
                    .skip(self.offset)
                    .take(ROWS)
                {
                    let kind = if backup.conflict {
                        "競合"
                    } else {
                        "以前の版"
                    };
                    let detail = format!(
                        "{kind}    {}    ·    {} B    ·    {}",
                        elapsed(backup.when),
                        backup.blob.size,
                        &backup.blob.hash[..8]
                    );
                    let line = row()
                        .gap_3()
                        .border_t_1()
                        .border_color(rgb(LINE))
                        .pt_3()
                        .child(
                            stack()
                                .flex_1()
                                .min_w_0()
                                .child(bold(backup.path.clone(), 14., INK).truncate())
                                .child(label(detail, 12., MUTED)),
                        )
                        .when_else(
                            self.settings.excluded_skills.matches(&backup.path),
                            |d| d.child(label("同期から除外中", 13., MUTED)),
                            |d| {
                                d.child(clickable(
                                    ("restore", i),
                                    row()
                                        .gap_2()
                                        .p_2()
                                        .child(icon("history", 16., TEAL))
                                        .child(bold("復元", 13., TEAL)),
                                    Action::Restore(backup.clone()),
                                    cx,
                                ))
                            },
                        );
                    list = list.child(line);
                }
                list
            }
        }
    }

    fn render_app(&self, cx: &Context<Screen>) -> Div {
        if self.page == Page::Skills {
            return self.contents(cx);
        }
        let mut body = stack().gap_4().p_8();
        let first = self.settings.key.is_empty();
        if !first && self.draft.is_none() {
            let title = PAGES.iter().find(|v| v.0 == self.page).unwrap().2;
            let status = Status::current(&self.settings, &self.report, self.busy);
            let ok = matches!(status, Status::Ready | Status::Syncing);
            let toggle = if self.settings.enabled {
                ("一時停止", "pause")
            } else {
                ("再開", "play")
            };
            body = body.child(
                row()
                    .gap_4()
                    .child(bold(title, 25., INK))
                    .child(badge(status.label(), ok))
                    .child(div().flex_1())
                    .child(button(toggle.0, toggle.1, false, Action::Toggle, cx)),
            );
        }
        if let Some(error) = self
            .failure
            .as_ref()
            .or(self.report.error.as_ref())
            .or(self.report.network_error.as_ref())
        {
            body = body.child(
                label(error.clone(), 13., 0x993b26)
                    .p_3()
                    .bg(rgb(0xffeee9))
                    .rounded_lg(),
            );
        }
        if let Some((token, n)) = &self.report.pending_delete {
            body = body.child(
                row()
                    .gap_4()
                    .child(bold(format!("{n} ファイルを削除予定"), 14., INK))
                    .child(button(
                        "削除を承認",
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
        } else if first {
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
                .child(bold("Skills Sync を開始できません", 23., INK))
                .child(label(format!("{err:#}"), 15., MUTED)),
        }
    }
}
