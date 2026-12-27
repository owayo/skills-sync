use rust_i18n::t;
use std::{
    cell::Cell,
    fs,
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::Result;
use gpui::{
    App, Bounds, Context, Entity, GraphicalEnvironment, KeyBinding, QuitMode, TitlebarOptions,
    WindowBounds, WindowOptions, WindowingRequest, actions, prelude::*, px, size,
};

use super::{Action, Dashboard, Page, Screen};
use crate::{
    Session,
    icons::Icons,
    model::{Exclusions, now},
    runtime::{Report, Worker},
    tray::{self, Pulse, Status, Tray},
};

actions!(skills_sync, [Close, Quit]);

pub fn launch(init: Result<Session>, login: bool) {
    let app = gpui_platform::application()
        .with_assets(Icons)
        .with_quit_mode(QuitMode::Explicit);
    let app = if login {
        app.with_windowing(WindowingRequest::Headless)
    } else {
        app
    };
    let reopen = Rc::new(Cell::new(false));
    let requested = reopen.clone();
    app.on_reopen(move |_| requested.set(true));
    app.run(move |cx| {
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &Close, cx| {
            cx.defer(|cx| {
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
            });
        });
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", Close, None),
        ]);

        let mut tray = None;
        let screen = cx.new(|cx| {
            Screen(init.map(|(lock, layout, settings)| {
                let result = Tray::new().and_then(|icon| {
                    fs::write(layout.data.join("tray.running"), [])?;
                    tray = Some(icon);
                    Ok(())
                });
                let mut dashboard = Dashboard {
                    login: Default::default(),
                    worker: Worker::start(layout.clone(), settings.clone()),
                    _lock: lock,
                    layout,
                    settings,
                    proposed: None,
                    draft: None,
                    manager: None,
                    report: Report::default(),
                    history: Default::default(),
                    busy: false,
                    page: Page::Overview,
                    offset: 0,
                    notice: None,
                    failure: result
                        .err()
                        .map(|e| t!("error.tray", error = e).into_owned()),
                };
                dashboard.start_login(super::LoginOp::Check, cx);
                dashboard
            }))
        });
        let resident = tray.is_some();
        let on_close = screen.downgrade();
        cx.on_window_closed(move |cx, _| {
            let windows = cx.windows();
            let last = windows.is_empty();
            // プレビューが残っていても、メイン画面を閉じたら検証結果は破棄する。
            if !windows
                .into_iter()
                .any(|window| window.downcast::<Screen>().is_some())
            {
                let _ = on_close.update(cx, |screen, _| {
                    if let Ok(app) = &mut screen.0 {
                        app.draft = None;
                        if last && app.manager.take().is_some() {
                            app.page = Page::Overview;
                        }
                    }
                });
            }
            if last {
                if resident {
                    cx.request_windowing(WindowingRequest::Headless).detach();
                } else {
                    cx.quit();
                }
            }
        })
        .detach();
        let shutdown = screen.clone();
        cx.on_app_quit(move |cx| {
            shutdown.update(cx, |screen, _| {
                if let Ok(app) = &mut screen.0 {
                    app.worker.stop();
                    let _ = fs::remove_file(app.layout.data.join("tray.running"));
                }
            });
            async {}
        })
        .detach();

        if !login || !resident {
            show(&screen, cx);
        }
        // ウィンドウや GPU の描画領域を破棄しても、アプリの状態は保持する。
        cx.spawn(async move |cx| {
            let mut pulse = Pulse::default();
            let mut check_request = Instant::now();
            loop {
                let mut open = reopen.replace(false);
                let mut quit = false;
                screen.update(cx, |view, cx| {
                    let Ok(app) = &mut view.0 else { return };
                    if resident && Instant::now() >= check_request {
                        check_request = Instant::now() + Duration::from_millis(500);
                        quit =
                            matches!(app.layout.data.join("tray.running").try_exists(), Ok(false));
                        let request = app.layout.data.join("open.request");
                        if request.exists() && fs::remove_file(request).is_ok() {
                            open = true;
                        }
                    }
                    while let Some(action) = tray::next_action() {
                        let action = match action {
                            tray::Action::Open => {
                                open = true;
                                continue;
                            }
                            tray::Action::History => {
                                open = true;
                                Action::Page(Page::History)
                            }
                            tray::Action::Quit => {
                                quit = true;
                                continue;
                            }
                            tray::Action::Toggle => Action::Toggle,
                            tray::Action::Scan => Action::Scan,
                        };
                        app.failure = app.handle(action, None, cx).err().map(|e| format!("{e:#}"));
                        open |= app.failure.is_some();
                        cx.notify();
                    }
                    app.tick(&mut pulse, cx);
                    let status = Status::current(&app.settings, &app.report, app.busy);
                    if let Some(icon) = &mut tray
                        && let Err(e) = icon.refresh(status, app.settings.language)
                    {
                        app.failure = Some(t!("error.tray_update", error = e).into_owned());
                        cx.notify();
                    }
                });
                if quit {
                    cx.update(|cx| cx.quit());
                    break;
                }
                if open {
                    cx.update(|cx| show(&screen, cx));
                }
                let delay = tray
                    .as_ref()
                    .map_or(Duration::from_millis(500), Tray::interval);
                cx.background_executor().timer(delay).await;
            }
        })
        .detach();
    });
}

fn update_inventory(
    previous: &Report,
    report: &Report,
    excluded: &mut Exclusions,
    managing: bool,
) -> bool {
    let applied = report.rule_matches.as_ref().filter(|rules| {
        rules.rules() == excluded.rules() && rules.exclude_invisible == excluded.exclude_invisible
    });
    // 管理画面では個別除外したコピーも検査するため、同期側の一致で上書きしない。
    if !managing {
        if let Some(applied) = applied {
            excluded.body_hits = applied.body_hits.clone();
        }
        return false;
    }
    report.inventory_changed_since(previous)
        || applied.is_some_and(|new| {
            previous.rule_matches.as_ref().is_none_or(|old| {
                !std::sync::Arc::ptr_eq(old, new) && old.body_hits != new.body_hits
            })
        })
}

impl Dashboard {
    fn tick(&mut self, pulse: &mut Pulse, cx: &mut Context<Screen>) {
        if let Some(report) = self.worker.take_report(&self.settings) {
            if update_inventory(
                &self.report,
                &report,
                &mut self.settings.excluded_skills,
                self.manager.is_some(),
            ) && let Some(manager) = &mut self.manager
            {
                manager.request_refresh();
            }
            self.report = report;
            cx.notify();
        }
        self.poll_management(cx);
        let busy = pulse.update(self.worker.activity.take_active(), Instant::now());
        if self.busy != busy {
            self.busy = busy;
            cx.notify();
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, until)| now() >= *until)
        {
            self.notice = None;
            cx.notify();
        }
    }
}

fn show(screen: &Entity<Screen>, cx: &mut App) {
    // プレビューだけが残っている場合もあるので、メイン画面を型で探す。
    if let Some(window) = cx
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<Screen>())
    {
        cx.activate(true);
        let _ = window.update(cx, |_, window, _| window.activate_window());
        return;
    }
    if cx.graphical_environment().is_none() {
        let ready =
            cx.request_windowing(WindowingRequest::Windowed(GraphicalEnvironment::detect()));
        let screen = screen.clone();
        cx.spawn(async move |cx| {
            if let Err(error) = ready.await {
                eprintln!("{}", t!("error.window_setup", error = error));
                return;
            }
            cx.update(|cx| open_window(&screen, cx));
        })
        .detach();
    } else {
        open_window(screen, cx);
    }
}

fn open_window(screen: &Entity<Screen>, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(990.), px(678.)), cx);
    let screen = screen.clone();
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(840.), px(580.))),
            titlebar: Some(TitlebarOptions {
                title: Some(super::APP_TITLE.into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        move |_, _| screen,
    );
    cx.spawn(async move |cx| match opening.await {
        Ok(_) => cx.update(|cx| cx.activate(true)),
        Err(error) => eprintln!("{}  {error}", t!("error.window")),
    })
    .detach();
}

#[test]
fn management_only_body_hits_do_not_trigger_repeated_scans() {
    use crate::model::exclusions::{RuleMatch, Target};
    use std::sync::Arc;

    let mut rules = Exclusions::from(vec!["review".into()]);
    rules.save_rule(None, Target::Body, "keyword").unwrap();
    let report = Report {
        checked: 1,
        rule_matches: Some(Arc::new(rules.clone())),
        ..Default::default()
    };
    let initial = Report::default();
    assert!(update_inventory(&initial, &report, &mut rules, true));
    rules.body_hits = Arc::new([("review".into(), RuleMatch::Keyword(0))].into());
    for _ in 0..3 {
        assert!(!update_inventory(&report, &report, &mut rules, true));
        assert_eq!(rules.rule_for("review"), Some(RuleMatch::Keyword(0)));
    }
    let mut changed = report.clone();
    let applied = Arc::make_mut(changed.rule_matches.as_mut().unwrap());
    applied.body_hits = Arc::new([("other".into(), RuleMatch::Keyword(0))].into());
    assert!(update_inventory(&report, &changed, &mut rules, true));
    assert_eq!(rules.rule_for("review"), Some(RuleMatch::Keyword(0)));
    assert!(!update_inventory(&changed, &changed, &mut rules, true));
    update_inventory(&changed, &changed, &mut rules, false);
    assert_eq!(rules.rule_for("other"), Some(RuleMatch::Keyword(0)));
}
