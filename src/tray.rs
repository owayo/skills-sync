use anyhow::{Context as _, Result};
use resvg::{tiny_skia, usvg};
use rust_i18n::t;
use std::time::{Duration, Instant};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::{
    i18n::Language,
    runtime::{Report, Settings},
};

const FRAME_MS: u64 = 100;
const FRAMES: usize = 12;
const CYCLE: Duration = Duration::from_millis(FRAME_MS * FRAMES as u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Setup,
    Starting,
    Ready,
    Syncing,
    Paused,
    Approval,
    Conflict,
    Error,
    NetworkError,
}

impl Status {
    pub fn current(settings: &Settings, report: &Report, busy: bool) -> Self {
        if !settings.configured() {
            Self::Setup
        } else if !settings.enabled {
            Self::Paused
        } else if report.pending_delete.is_some() {
            Self::Approval
        } else if report.error.is_some() {
            Self::Error
        } else if report.awaiting_choice {
            Self::Conflict
        } else if busy {
            Self::Syncing
        } else if report.network_error.is_some() {
            Self::NetworkError
        } else if report.checked == 0 {
            Self::Starting
        } else {
            Self::Ready
        }
    }

    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Setup => t!("status.setup"),
            Self::Starting => t!("status.starting"),
            Self::Ready => t!("status.ready"),
            Self::Syncing => t!("status.syncing"),
            Self::Paused => t!("status.paused"),
            Self::Approval => t!("status.approval"),
            Self::Conflict => t!("conflict.pending"),
            Self::Error => t!("status.error"),
            Self::NetworkError => t!("status.network"),
        }
    }
}

#[derive(Default)]
pub struct Pulse {
    until: Option<Instant>,
}

impl Pulse {
    // Show at least one full cycle for a brief save. Long transfers stop
    // animating as soon as the last outstanding operation finishes.
    pub fn update(&mut self, active: bool, now: Instant) -> bool {
        if active {
            self.until.get_or_insert(now + CYCLE);
        } else if self.until.is_some_and(|end| now >= end) {
            self.until = None;
        }
        self.until.is_some()
    }
}

pub enum Action {
    Open,
    History,
    Toggle,
    Scan,
    Quit,
}

pub fn next_action() -> Option<Action> {
    MenuEvent::receiver()
        .try_iter()
        .find_map(|event| match event.id.as_ref() {
            "open" => Some(Action::Open),
            "history" => Some(Action::History),
            "toggle" => Some(Action::Toggle),
            "scan" => Some(Action::Scan),
            "quit" => Some(Action::Quit),
            _ => None,
        })
}

pub struct Tray {
    icon: TrayIcon,
    title: MenuItem,
    open: MenuItem,
    history: MenuItem,
    quit: MenuItem,
    language: Option<Language>,
    toggle: MenuItem,
    scan: MenuItem,
    status: Option<Status>,
    frames: Vec<Icon>,
    frame: usize,
}

impl Tray {
    pub fn new() -> Result<Self> {
        // The native menu handles clicks. Do not queue unused mouse-move events.
        TrayIconEvent::set_event_handler(Some(|_| {}));
        let title = MenuItem::new("Skills Sync", false, None);
        let toggle = MenuItem::with_id("toggle", t!("tray.pause"), false, None);
        let scan = MenuItem::with_id("scan", t!("tray.scan"), false, None);
        let open = MenuItem::with_id("open", t!("tray.open"), true, None);
        let history = MenuItem::with_id("history", t!("tray.history"), false, None);
        let quit = MenuItem::with_id("quit", t!("tray.quit"), true, None);
        let menu = Menu::with_items(&[
            &title,
            &PredefinedMenuItem::separator(),
            &open,
            &history,
            &toggle,
            &scan,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(true)
            .with_tooltip("Skills Sync");
        let initial = icon(Status::Ready, 0)?;
        #[cfg(target_os = "macos")]
        let builder = builder
            .with_icon_templated(initial)
            .with_autosave_name("SkillsSync");
        #[cfg(windows)]
        let builder = builder.with_icon(initial);
        Ok(Self {
            icon: builder.build()?,
            title,
            open,
            history,
            quit,
            language: None,
            toggle,
            scan,
            status: None,
            frames: (0..FRAMES)
                .map(|i| icon(Status::Syncing, i))
                .collect::<Result<_>>()?,
            frame: 0,
        })
    }

    pub fn refresh(&mut self, status: Status, language: Language) -> Result<()> {
        if self.status != Some(status) || self.language != Some(language) {
            if self.language != Some(language) {
                self.open.set_text(t!("tray.open"));
                self.history.set_text(t!("tray.history"));
                self.quit.set_text(t!("tray.quit"));
                self.scan.set_text(t!("tray.scan"));
            }
            let text = format!("Skills Sync  ·  {}", status.label());
            self.icon.set_tooltip(Some(&text))?;
            self.title.set_text(&text);
            self.history.set_enabled(status != Status::Setup);
            self.toggle.set_enabled(status != Status::Setup);
            self.toggle.set_text(if status == Status::Paused {
                t!("tray.resume")
            } else {
                t!("tray.pause")
            });
            self.scan
                .set_enabled(!matches!(status, Status::Setup | Status::Paused));
            self.frame = 0;
        } else if status != Status::Syncing {
            return Ok(());
        }
        let image = if status == Status::Syncing {
            let image = self.frames[self.frame].clone();
            self.frame = (self.frame + 1) % FRAMES;
            image
        } else {
            icon(status, 0)?
        };
        #[cfg(target_os = "macos")]
        self.icon.set_icon_templated(Some(image))?;
        #[cfg(windows)]
        self.icon.set_icon(Some(image))?;
        self.language = Some(language);
        self.status = Some(status);
        Ok(())
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(if self.status == Some(Status::Syncing) {
            FRAME_MS
        } else {
            250
        })
    }
}

const SIZE: u32 = 36;

fn icon(status: Status, frame: usize) -> Result<Icon> {
    let rgba = pixels(status, frame, cfg!(windows))?;
    Ok(Icon::from_rgba(rgba, SIZE, SIZE)?)
}

fn pixels(status: Status, frame: usize, color: bool) -> Result<Vec<u8>> {
    let alpha = |layer: usize| {
        if status == Status::Syncing {
            let phase = frame as f32 / FRAMES as f32 - layer as f32 / 3.;
            0.65 + 0.35 * (phase * std::f32::consts::TAU).cos()
        } else {
            1.
        }
    };
    let (middle, bottom, badge) = match status {
        Status::Paused => ("M2.5 12l9.5 4.6", "M2.5 17l9.5 4.6", "M16 14v7m5-7v7"),
        Status::Error | Status::Approval | Status::Conflict | Status::NetworkError => (
            "M2.5 12l9.5 4.6 1.6-.8",
            "M2.5 17l9.5 4.6 1.6-.8",
            "M19 12v4.8m0 4v.1",
        ),
        _ => ("M2.5 12l9.5 4.6 9.5-4.6", "M2.5 17l9.5 4.6 9.5-4.6", ""),
    };
    // Keep the gaps transparent. macOS tints the outline as a template.
    let top = "M2.5 7l9.5-4.6L21.5 7 12 11.6Z";
    let layers = if color {
        let symbol = if status == Status::Paused {
            "#3573cd"
        } else {
            "#eb573d"
        };
        format!(
            r##"<defs>
            <linearGradient id="surface">
                <stop stop-color="#3eb5e2"/><stop offset="1" stop-color="#79e9b8"/>
            </linearGradient>
            <linearGradient id="base">
                <stop stop-color="#505bc6"/><stop offset="1" stop-color="#329fe0"/>
            </linearGradient>
            </defs>
            <path d="{top}" fill="url(#surface)" stroke="#228da9" stroke-width="1.6" opacity="{}"/>
            <path d="{middle}" stroke="#11aaa0" opacity="{}"/>
            <path d="{bottom}" stroke="url(#base)" opacity="{}"/>
            <path d="{badge}" stroke="{symbol}"/>"##,
            alpha(0),
            alpha(1),
            alpha(2)
        )
    } else {
        format!(
            r#"<g stroke="black" stroke-width="2.35">
            <path d="{top}" opacity="{}"/>
            <path d="{middle}" opacity="{}"/><path d="{bottom}" opacity="{}"/>
            <path d="{badge}" stroke-width="2.8"/></g>"#,
            alpha(0),
            alpha(1),
            alpha(2)
        )
    };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{SIZE}" height="{SIZE}" viewBox="0 0 24 24">
        <g fill="none" stroke-width="3.1" stroke-linecap="round" stroke-linejoin="round">{layers}</g></svg>"#
    );
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default())?;
    let mut pixmap = tiny_skia::Pixmap::new(SIZE, SIZE).context(t!("error.icon"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_runs_for_one_cycle_or_the_duration_of_the_transfer() {
        let now = Instant::now();
        let mut pulse = Pulse::default();
        assert!(!pulse.update(false, now));
        assert!(pulse.update(true, now));
        assert!(pulse.update(false, now + CYCLE / 2));
        assert!(!pulse.update(false, now + CYCLE));
        assert!(pulse.update(true, now + CYCLE * 2));
        assert!(pulse.update(true, now + CYCLE * 4));
        assert!(!pulse.update(false, now + CYCLE * 4 + Duration::from_millis(1)));
    }

    #[test]
    fn paused_and_blocking_errors_override_activity() {
        let mut settings = Settings::default();
        let mut report = Report::default();
        let state = Status::current;
        assert_eq!(state(&settings, &report, true), Status::Setup);
        settings.local_only = true;
        assert_eq!(state(&settings, &report, true), Status::Paused);
        settings.enabled = true;
        assert_eq!(state(&settings, &report, false), Status::Starting);
        settings.enabled = false;
        settings.local_only = false;
        settings.key = "test".into();
        assert_eq!(state(&settings, &report, true), Status::Paused);
        settings.enabled = true;
        assert_eq!(state(&settings, &report, false), Status::Starting);
        report.checked = 1;
        assert_eq!(state(&settings, &report, false), Status::Ready);
        assert_eq!(state(&settings, &report, true), Status::Syncing);
        report.network_error = Some(crate::network::NetworkIssue::Discovery("offline".into()));
        assert_eq!(state(&settings, &report, false), Status::NetworkError);
        report.awaiting_choice = true;
        assert_eq!(state(&settings, &report, false), Status::Conflict);
        report.error = Some(std::sync::Arc::new(anyhow::anyhow!("failed")));
        assert_eq!(state(&settings, &report, true), Status::Error);
        report.pending_delete = Some(("pending".into(), 10));
        assert_eq!(state(&settings, &report, true), Status::Approval);
    }

    #[test]
    fn windows_layers_use_color_without_a_backplate() {
        let rgba = pixels(Status::Ready, 0, true).unwrap();
        let sample = |x: usize, y: usize| -> [u8; 4] {
            let offset = 4 * (y * SIZE as usize + x);
            rgba[offset..offset + 4].try_into().unwrap()
        };
        // Sample inside the old background and between the lower layers.
        assert_eq!(sample(6, 6)[3], 0);
        assert_eq!(sample(18, 28)[3], 0);
        let [r, g, b, a] = sample(18, 10);
        assert!(a == 255 && g > r && b > r);
        let [r, g, b, a] = sample(18, 24);
        assert!(a == 255 && g > b && b > r);
        let [r, g, b, a] = sample(18, 32);
        assert!(a == 255 && b > g && g > r);
    }

    #[test]
    fn layer_frames_and_badges_are_visually_distinct() {
        for color in [false, true] {
            let mut seen = std::collections::HashSet::new();
            for status in [Status::Ready, Status::Paused, Status::Error] {
                assert!(seen.insert(pixels(status, 0, color).unwrap()));
            }
            for i in 0..FRAMES {
                let image = pixels(Status::Syncing, i, color).unwrap();
                assert_eq!(image.len(), (SIZE * SIZE * 4) as usize);
                assert!(seen.insert(image));
            }
        }
    }
}
