use crate::i18n::msg;
use anyhow::{Context, Result, ensure};
use notify::{RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env, fs,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    activity::Activity,
    engine::{Engine, read_ledger},
    model::{Backup, Catalog, ConflictMode, Exclusions, Ledger, Restore, now, valid_hash},
    network::{Network, NetworkIssue},
    storage::{management::Removal, save_json, watched_path},
    wire::{Snapshot, Update},
};

#[derive(Clone)]
pub struct Layout {
    pub data: PathBuf,
    pub home: PathBuf,
    pub name: String,
}

impl Layout {
    pub fn discover() -> Result<Self> {
        let home = env::var_os("SKILLS_SYNC_HOME")
            .map(PathBuf::from)
            .or_else(env::home_dir)
            .context(msg("error.home_missing"))?;
        ensure!(home.is_absolute(), msg("error.home_absolute"));
        let name = env::var("COMPUTERNAME")
            .or_else(|_| env::var("HOSTNAME"))
            .unwrap_or_else(|_| {
                #[cfg(target_os = "macos")]
                if let Ok(out) = std::process::Command::new("/bin/hostname")
                    .arg("-s")
                    .output()
                    && out.status.success()
                {
                    return String::from_utf8_lossy(&out.stdout).trim().to_string();
                }
                env::consts::OS.into()
            });
        Ok(Self {
            data: home.join(".skills-sync"),
            home,
            name,
        })
    }

    pub fn defaults(home: &Path) -> Vec<PathBuf> {
        let mut paths = vec![home.join(".claude/skills")];
        for path in [home.join(".agents/skills"), home.join(".codex/skills")] {
            if path.is_dir() {
                paths.push(path);
            }
        }
        paths
    }

    pub fn candidates(&self) -> Result<Vec<PathBuf>> {
        let mut paths = Self::defaults(&self.home);
        let mut profiles = Vec::new();
        for entry in fs::read_dir(&self.home)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if [".claude-", ".codex-", ".agents-"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
                && entry.path().is_dir()
            {
                profiles.push(entry.path().join("skills"));
            }
        }
        if env::var_os("SKILLS_SYNC_HOME").is_none() {
            for key in ["CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
                if let Some(base) = env::var_os(key).map(PathBuf::from)
                    && base.is_absolute()
                    && base.is_dir()
                {
                    profiles.push(base.join("skills"));
                }
            }
        }
        profiles.sort();
        for path in profiles {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    pub fn load(&self) -> Result<Settings> {
        let path = self.data.join("settings.json");
        let mut settings = Settings::default();
        if path.try_exists()? {
            settings = serde_json::from_slice(&fs::read(path)?)?;
            settings.network_key()?;
        }
        if settings.folders.is_empty() {
            settings.folders = Self::defaults(&self.home);
        }
        Ok(settings)
    }

    pub fn save(&self, settings: &Settings) -> Result<()> {
        settings.network_key()?;
        ensure!(!settings.folders.is_empty(), msg("error.choose_sync"));
        save_json(&self.data.join("settings.json"), settings)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub language: crate::i18n::Language,
    #[serde(default = "start_by_default")]
    pub auto_start: bool,
    pub key: String,
    #[serde(default)]
    pub local_only: bool,
    pub enabled: bool,
    pub manual: Option<Ipv4Addr>,
    #[serde(default)]
    pub folders: Vec<PathBuf>,
    #[serde(flatten)]
    pub excluded_skills: Exclusions,
    #[serde(default)]
    pub hide_excluded_skills: bool,
    #[serde(
        default,
        alias = "confirm_conflicts",
        deserialize_with = "read_conflict_mode"
    )]
    pub conflict_mode: ConflictMode,
}

fn read_conflict_mode<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<ConflictMode, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Mode(ConflictMode),
        Legacy(bool),
    }
    Saved::deserialize(input).map(|saved| match saved {
        Saved::Mode(mode) => mode,
        Saved::Legacy(true) => ConflictMode::Always,
        Saved::Legacy(false) => ConflictMode::Safe,
    })
}

fn start_by_default() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            key: String::new(),
            local_only: false,
            language: Default::default(),
            auto_start: start_by_default(),
            enabled: false,
            manual: None,
            folders: Vec::new(),
            excluded_skills: Exclusions::default(),
            hide_excluded_skills: false,
            conflict_mode: ConflictMode::default(),
        }
    }
}

impl Settings {
    pub fn configured(&self) -> bool {
        self.local_only || !self.key.is_empty()
    }

    // 本文の一致は走査結果。画面と同期で検査するコピーが異なる。
    fn can_keep_worker(&self, next: &Self) -> bool {
        let mut rules = next.excluded_skills.clone();
        rules.body_hits = self.excluded_skills.body_hits.clone();
        self.enabled
            && next.enabled
            && self.key == next.key
            && self.local_only == next.local_only
            && self.folders == next.folders
            && self.excluded_skills == rules
    }

    fn network_key(&self) -> Result<Option<[u8; 32]>> {
        // 参加キーが空でも、明示的に選択するまでローカル同期を開始しない。
        if self.key.is_empty() {
            ensure!(self.local_only || !self.enabled, msg("error.invalid_key"));
            return Ok(None);
        }
        ensure!(!self.local_only, msg("error.invalid_key"));
        ensure!(valid_hash(&self.key), msg("error.invalid_key"));
        Ok(Some(*blake3::Hash::from_hex(&self.key)?.as_bytes()))
    }

    pub fn fingerprint(&self) -> String {
        blake3::hash(self.key.as_bytes()).to_hex()[..8].to_uppercase()
    }

    pub fn invite(&self) -> String {
        format!("skills-sync-v1-{}-{}", self.key, self.fingerprint())
    }

    pub fn parse(text: &str) -> Result<String> {
        let text = text.trim();
        let key = text
            .strip_prefix("skills-sync-v1-")
            .and_then(|s| s.split_once('-'))
            .map(|(k, _)| k)
            .unwrap_or_default();
        let settings = Self {
            key: key.to_owned(),
            ..Default::default()
        };
        ensure!(
            valid_hash(key) && settings.invite() == text,
            msg("error.copy_key")
        );
        Ok(settings.key)
    }
}

#[derive(Clone)]
pub struct PeerStatus {
    pub name: String,
    pub ip: String,
    pub seen: u64,
    pub compatible: bool,
}

#[derive(Default, Clone)]
pub struct Report {
    pub paused: bool,
    pub rule_matches: Option<Arc<Exclusions>>,
    pub skills: Arc<Vec<(String, usize)>>,
    pub catalog: Arc<Catalog>,
    pub history: Arc<Vec<Backup>>,
    pub peers: BTreeMap<String, PeerStatus>,
    pub folders: usize,
    pub skipped: usize,
    pub checked: u64,
    pub changed: usize,
    pub error: Option<Arc<anyhow::Error>>,
    pub network_error: Option<NetworkIssue>,
    pub pending_delete: Option<(String, usize)>,
    pub pending_restore: bool,
    pub awaiting_choice: bool,
}

impl Report {
    #[cfg(any(test, target_os = "macos", windows))]
    pub fn inventory_changed_since(&self, previous: &Self) -> bool {
        // コピーの補完ではカタログが変わらないことがある。
        // 全保存先で同じ編集をした場合は書き込みがなくてもカタログが変わる。
        self.checked != 0
            && (previous.checked == 0
                || self.changed != previous.changed
                || !Arc::ptr_eq(&self.catalog, &previous.catalog))
    }

    fn update_history(&mut self, ledger: &Ledger) {
        self.history = ledger.history.clone();
        self.awaiting_choice = ledger.pending().next().is_some();
        if !Arc::ptr_eq(&self.catalog, &ledger.catalog) {
            self.catalog = ledger.catalog.clone();
            self.skills = Arc::new(ledger.skill_counts());
        }
    }

    // 停止中は同期先を開かず、比較に使う版と履歴だけを台帳から読み出す。
    fn paused_history(data: &Path) -> Self {
        let mut report = Self {
            paused: true,
            ..Default::default()
        };
        match read_ledger(data).context(msg("error.read_history")) {
            Ok(Some(ledger)) => report.update_history(&ledger),
            Ok(None) => {}
            Err(error) => report.error = Some(Arc::new(error)),
        }
        report
    }

    fn synced(&mut self, engine: &Engine, changed: usize) {
        self.error = None;
        self.changed += changed;
        self.checked = now();
        self.skipped = engine.skipped;
        self.update_history(&engine.ledger);
        let excluded = &engine.scanner.excluded;
        if excluded.has_body_rules()
            && self
                .rule_matches
                .as_ref()
                .is_none_or(|old| old.body_hits != excluded.body_hits)
        {
            self.rule_matches = Some(Arc::new(excluded.clone()));
        }
    }
}

pub enum Command {
    Remove(Removal, Sender<Result<()>>),
    Configure(Settings),
    Scan,
    Restore(Restore),
    CancelRestore,
    Approve(String),
}

pub struct Worker {
    channel: Option<(Sender<Command>, thread::JoinHandle<()>)>,
    pub activity: Arc<Activity>,
    pub reports: Arc<Mutex<Option<Report>>>,
}

impl Worker {
    pub fn start(layout: Layout, initial: Settings) -> Self {
        let (send, commands) = mpsc::channel();
        let reports = Arc::new(Mutex::new(None));
        let output = reports.clone();
        let activity = Arc::new(Activity::default());
        let events = activity.clone();
        let thread = thread::spawn(move || {
            let mut settings = initial;
            loop {
                if settings.enabled {
                    match run(&layout, &settings, &commands, &output, &events) {
                        Ok(next) => {
                            settings = next;
                            continue;
                        }
                        Err(e) => {
                            *output.lock().unwrap() = Some(Report {
                                error: Some(Arc::new(e)),
                                ..Default::default()
                            });
                        }
                    }
                } else if settings.configured() {
                    let report = Report::paused_history(&layout.data);
                    *output.lock().unwrap() = Some(report);
                }
                match commands.recv() {
                    Ok(Command::Configure(next)) => settings = next,
                    Ok(Command::Remove(request, reply)) => {
                        let result = if settings.enabled {
                            Err(anyhow::anyhow!(msg("error.resolve_sync")))
                        } else if settings.configured() && request.roots != settings.folders {
                            Err(anyhow::anyhow!(msg("error.roots_changed")))
                        } else {
                            let _moving = events.begin();
                            crate::engine::remove_paused(
                                &layout.data,
                                &settings.excluded_skills,
                                &request,
                            )
                        };
                        let _ = reply.send(result);
                    }
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        });
        Self {
            channel: Some((send, thread)),
            reports,
            activity,
        }
    }

    // 停止・再開の切り替え前に届いた報告では、現在の画面を更新しない。
    #[cfg(any(test, target_os = "macos", windows))]
    pub fn take_report(&self, settings: &Settings) -> Option<Report> {
        self.reports
            .lock()
            .unwrap()
            .take()
            .filter(|report| settings.configured() && report.paused != settings.enabled)
    }

    pub fn send(&self, command: Command) -> Result<()> {
        let (sender, thread) = self.channel.as_ref().context(msg("error.stopped"))?;
        sender.send(command)?;
        thread.thread().unpark();
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some((sender, thread)) = self.channel.take() {
            drop(sender);
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn publish(
    network: &mut Option<Network>,
    key: [u8; 32],
    engine: &Engine,
    layout: &Layout,
) -> Result<()> {
    if let Some(net) = network {
        if !net.shared.is_current(engine) {
            net.publish(Snapshot::from_engine(engine, layout.name.clone())?);
        }
    } else {
        let snapshot = Snapshot::from_engine(engine, layout.name.clone())?;
        *network = Some(Network::bind(
            key,
            snapshot,
            engine.scanner.activity.clone(),
        )?);
    }
    Ok(())
}

// 通知の個数にかかわらず、未処理のスキル集合を一つだけ持つ。
#[derive(Default)]
struct Changes {
    keys: BTreeSet<String>,
    paths: BTreeSet<PathBuf>,
    // Windows は改名前後を別々に通知する。ワーカーが途中でキューを
    // 取り出しても、走査時に同じルートの両端が揃ったか判断できるようにする。
    renames: Vec<(usize, notify::event::RenameMode)>,
    all: bool,
}

impl Changes {
    const LIMIT: usize = 256;

    fn merge(&mut self, other: Self) {
        if self.all {
            return;
        }
        self.keys.extend(other.keys);
        self.paths.extend(other.paths);
        self.renames.extend(other.renames);
        if other.all
            || self.paths.len() > Self::LIMIT
            || self.keys.len() > Self::LIMIT
            || self.renames.len() > Self::LIMIT
        {
            self.keys.clear();
            self.paths.clear();
            self.renames.clear();
            self.all = true;
        }
    }

    fn needs_full_scan(&self) -> bool {
        use notify::event::RenameMode::{From, To};
        self.all
            || self.renames.chunks(2).any(
                |pair| !matches!(pair, [(from, From), (to, To)] if cfg!(windows) && from == to),
            )
    }

    fn event(
        roots: &[PathBuf],
        excluded: &Exclusions,
        event: notify::Result<notify::Event>,
    ) -> Self {
        let full = || Self {
            all: true,
            ..Default::default()
        };
        let Ok(event) = event else { return full() };
        if event.need_rescan() {
            return full();
        }
        let mut changes = Self::default();
        if event.kind.is_access() {
            return changes;
        }
        if event.paths.is_empty() {
            return full();
        }
        if let notify::EventKind::Modify(notify::event::ModifyKind::Name(mode)) = event.kind
            && let [path] = event.paths.as_slice()
        {
            let Some(root) = roots
                .iter()
                .position(|root| path.starts_with(root) && path != root)
            else {
                return full();
            };
            // 対を識別できないときも、全件走査で再検査するパスは残す。
            // 無視対象の一時ファイルから SKILL.md への移動も対として数える。
            changes.renames.push((root, mode));
        }
        for path in event.paths {
            if !watched_path(roots, &path, excluded) {
                continue;
            }
            let Some(name) = roots
                .iter()
                .find_map(|root| path.strip_prefix(root).ok())
                .and_then(|p| p.iter().next())
                .and_then(|s| s.to_str())
            else {
                return full();
            };
            changes.keys.insert(crate::model::skill_key(name));
            changes.paths.insert(path);
            if changes.paths.len() > Self::LIMIT {
                return full();
            }
        }
        changes
    }

    fn pending(&self) -> bool {
        !self.keys.is_empty() || self.needs_full_scan()
    }
}

fn run(
    layout: &Layout,
    settings: &Settings,
    commands: &Receiver<Command>,
    output: &Mutex<Option<Report>>,
    activity: &Arc<Activity>,
) -> Result<Settings> {
    let network_key = settings.network_key()?;
    let mut engine = Engine::open_filtered(
        &layout.data,
        &settings.folders,
        settings.excluded_skills.clone(),
    )?;
    engine.scanner.activity = activity.clone();
    engine.conflict_mode = settings.conflict_mode;
    let events = Arc::new(Mutex::new(Changes::default()));
    let notifications = events.clone();
    let worker = thread::current();
    // 連続する通知は一度のスキャンにまとめる。通知の欠落や再帰監視に
    // 対応しないボリュームを考慮し、定期スキャンも続ける。
    let roots = engine.roots.clone();
    let mut excluded = settings.excluded_skills.clone();
    // SKILL.md の編集により、除外中のスキルが再び対象になることがある。
    excluded.body_hits = Default::default();
    let _watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let change = Changes::event(&roots, &excluded, event);
        if change.pending() {
            let mut pending = notifications.lock().unwrap();
            let wake = !pending.pending();
            pending.merge(change);
            drop(pending);
            if wake {
                worker.unpark();
            }
        }
    })
    .and_then(|mut watcher| {
        for root in &engine.roots {
            watcher.watch(root, RecursiveMode::Recursive)?;
        }
        Ok(watcher)
    })
    .ok();
    Ok(sync_loop(
        layout,
        settings,
        engine,
        network_key,
        |wait| poll_input(commands, &events, wait),
        Instant::now,
        |report| {
            *output.lock().unwrap() = Some(report.clone());
        },
    ))
}

fn poll_input(
    commands: &Receiver<Command>,
    events: &Mutex<Changes>,
    wait: Duration,
) -> (Result<Command, mpsc::RecvTimeoutError>, Changes) {
    // unpark は待機直前に届いても次の park を解除する。先に届いた依頼も取りこぼさない。
    let read = || {
        (
            commands.recv_timeout(Duration::ZERO),
            std::mem::take(&mut *events.lock().unwrap()),
        )
    };
    let input = read();
    if !wait.is_zero()
        && matches!(input.0, Err(mpsc::RecvTimeoutError::Timeout))
        && !input.1.pending()
    {
        thread::park_timeout(wait);
        read()
    } else {
        input
    }
}

pub(crate) fn reconcile_updates(
    engine: &mut Engine,
    pending: &mut BTreeMap<String, Update>,
    restore: Option<&Restore>,
    approval: Option<&str>,
) -> Result<usize> {
    let changed = engine.reconcile_sources(
        pending.values().filter_map(|update| {
            Some((
                update.hello.name.as_str(),
                update.remote.as_ref()?,
                update.hello.conflict_mode,
            ))
        }),
        restore,
        approval,
    )?;
    // 承認待ちや保存失敗では既知にせず、同じ入力を再試行できるようにする。
    for (_, update) in std::mem::take(pending) {
        update.remember();
    }
    Ok(changed)
}

fn sync_loop(
    layout: &Layout,
    settings: &Settings,
    mut engine: Engine,
    network_key: Option<[u8; 32]>,
    mut poll: impl FnMut(Duration) -> (Result<Command, mpsc::RecvTimeoutError>, Changes),
    clock: impl Fn() -> Instant,
    mut notify: impl FnMut(&Report),
) -> Settings {
    const QUIET: Duration = Duration::from_millis(950);
    const MAX_WAIT: Duration = Duration::from_secs(3);
    const MAX_DEFER: Duration = Duration::from_secs(2);

    let activity = engine.scanner.activity.clone();
    let mut report = Report {
        folders: engine.roots.len(),
        ..Default::default()
    };
    let mut network: Option<Network> = None;
    let mut manual = settings.manual;
    let mut pending = BTreeMap::new();
    let mut due = clock();
    let mut wake = due;
    let mut changes = Changes::default();
    let mut scanned = false;
    let mut first_change = None;
    let mut last_change = due;
    let mut full = due + Duration::from_secs(300);
    let mut restores = VecDeque::new();
    let mut restore_error = None;
    let mut approval = None;
    loop {
        let mut wait = wake.saturating_duration_since(clock());
        // 受信ソケットの確認だけは従来の応答間隔を守る。
        if network.is_some() {
            wait = wait.min(Duration::from_millis(100));
        }
        let (command, changed) = poll(wait);
        match command {
            Ok(Command::Configure(next)) if settings.can_keep_worker(&next) => {
                let mode_changed = engine.conflict_mode != next.conflict_mode;
                engine.conflict_mode = next.conflict_mode;
                if mode_changed && let Some(net) = &mut network {
                    // 次の接続から新しいモードで通知する。復元や承認待ちは保持する。
                    match Snapshot::from_engine(&engine, layout.name.clone()) {
                        Ok(snapshot) => net.publish(snapshot),
                        Err(error) => {
                            network = None;
                            report.network_error =
                                Some(NetworkIssue::Unavailable(format!("{error:#}")));
                        }
                    }
                }
                if manual != next.manual {
                    manual = next.manual;
                    if let Some(net) = &mut network {
                        net.advertise_now();
                    }
                }
                notify(&report);
            }
            Ok(Command::Configure(next)) => return next,
            Ok(cmd) => {
                match cmd {
                    Command::Remove(request, reply) => {
                        let _moving = activity.begin();
                        let result = engine.remove_skills(&request).map(|token| {
                            approval = Some(token);
                        });
                        let _ = reply.send(result);
                    }
                    Command::Restore(request) => restores.push_back(request),
                    Command::CancelRestore => {
                        if report.pending_restore {
                            restores.pop_front();
                            report.pending_restore = false;
                            report.pending_delete = None;
                            approval = None;
                        }
                    }
                    Command::Approve(token) => {
                        if report
                            .pending_delete
                            .as_ref()
                            .is_some_and(|(id, _)| id == &token)
                        {
                            approval = Some(token);
                        }
                    }
                    Command::Scan => engine.scanner.invalidate(),
                    Command::Configure(_) => unreachable!(),
                }
                due = due.min(clock());
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Settings::default(),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if changed.pending() {
            changes.merge(changed);
            if changes.pending() {
                last_change = clock();
                first_change.get_or_insert(last_change);
            } else {
                // 分割されていた改名の両端とも監視対象外だった。
                first_change = None;
            }
        }
        if let Some(net) = &mut network {
            let old = report.network_error.clone();
            let updates = net.poll(manual, &mut report.network_error);
            if !updates.is_empty() {
                report.network_error = None;
                report
                    .peers
                    .retain(|_, peer| now().saturating_sub(peer.seen) < 3600);
                for (addr, update) in updates {
                    let compatible = update.hello.compatible();
                    let id = update.hello.id.clone();
                    report.peers.insert(
                        id.clone(),
                        PeerStatus {
                            name: update.hello.name.clone(),
                            ip: addr.ip().to_string(),
                            seen: now(),
                            compatible,
                        },
                    );
                    if !compatible {
                        pending.remove(&id);
                    } else if update.remote.is_some()
                        && (pending.len() < 4 || pending.contains_key(&id))
                    {
                        pending.insert(id, update);
                        due = due.min(clock());
                    }
                }
                notify(&report);
            } else if old != report.network_error {
                notify(&report);
            }
        }
        // 短い連続書き込みは最後の通知から待つ。管理外の更新が続く場合は
        // 最初の通知からの待ち時間を制限し、手動・定期の確認があればさらに短くする。
        // 起動時など、すでに確認の時刻を過ぎていても最初の通知から猶予を取る。
        let scan_at = first_change.map_or(due, |first| {
            (last_change + QUIET)
                .min(first + MAX_WAIT)
                .min(due.max(first) + MAX_DEFER)
        });
        if clock() < scan_at {
            wake = scan_at;
            continue;
        }
        first_change = None;
        let changes = std::mem::take(&mut changes);
        let limited = scanned
            && !changes.needs_full_scan()
            && !changes.keys.is_empty()
            && clock() < due
            && clock() < full
            && pending.is_empty()
            && approval.is_none()
            && restores.is_empty()
            && report.pending_delete.is_none();
        // 更新時刻とサイズを保つコピーもある。定期走査と重なった場合にも
        // 通知されたパスだけは本文検査とファイル取り込みをやり直す。
        if changes.all || clock() >= full {
            engine.scanner.invalidate();
            full = clock() + Duration::from_secs(300);
        } else {
            for path in &changes.paths {
                engine.scanner.invalidate_path(path);
            }
        }
        // 通常の一括削除と復元に伴う削除の承認を混ぜない。
        let restore =
            if report.pending_restore || (report.pending_delete.is_none() && approval.is_none()) {
                restores.front()
            } else {
                None
            };
        let result = if limited {
            engine.reconcile_changed(&changes.keys)
        } else {
            reconcile_updates(
                &mut engine,
                &mut pending,
                restore,
                approval.take().as_deref(),
            )
        };
        scanned = result.is_ok();
        report.pending_delete = engine.pending_delete.clone();
        report.pending_restore = report.pending_delete.is_some() && restore.is_some();
        match result {
            Ok(changed) => {
                report.synced(&engine, changed);
                // 画面は最新の報告だけを読むため、後続の成功で途中の失敗を隠さない。
                report.error = restore_error.clone();
                if let Some(key) = network_key {
                    // ポートが使用中でもローカル同期を続ける。古いカタログの配信を止め、
                    // 次のスキャンで接続を再試行する。
                    if let Err(error) = publish(&mut network, key, &engine, layout) {
                        network = None;
                        report.network_error =
                            Some(NetworkIssue::Unavailable(format!("{error:#}")));
                    } else if matches!(report.network_error, Some(NetworkIssue::Unavailable(_))) {
                        report.network_error = None;
                    }
                }
            }
            Err(e) => {
                report.error = Some(Arc::new(e));
                if restore.is_some() && !report.pending_restore {
                    restore_error = report.error.clone();
                }
            }
        }
        // 承認待ちの間は対象を先頭に残し、後続の復元を保留する。
        if restore.is_some() && !report.pending_restore {
            restores.pop_front();
        }
        notify(&report);
        if restores.is_empty() {
            restore_error = None;
        }
        // 部分走査が続いても、通知を取りこぼしたコピーを定期的に調べる。
        if !restores.is_empty() && report.pending_delete.is_none() {
            due = clock();
        } else if !limited {
            due = clock() + Duration::from_secs(30);
        }
        wake = due;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_config(engine: &Engine) -> (Layout, Settings) {
        let layout = Layout {
            data: engine.data.clone(),
            home: engine.data.parent().unwrap().into(),
            name: "Test".into(),
        };
        let settings = Settings {
            enabled: true,
            local_only: true,
            folders: engine.roots.clone(),
            ..Default::default()
        };
        (layout, settings)
    }

    fn with_restores(
        engine: Engine,
        requests: [Restore; 2],
        check: impl FnOnce(&Sender<Command>, &Receiver<Report>),
    ) {
        let (layout, settings) = local_config(&engine);
        thread::scope(|scope| {
            let (send, commands) = mpsc::channel();
            let events = Mutex::new(Changes {
                all: true,
                ..Default::default()
            });
            let (output, reports) = mpsc::channel();
            // 最初の復元依頼と同時に通知を受け、待機中に二つ目の依頼を読む。
            for request in requests {
                send.send(Command::Restore(request)).unwrap();
            }
            scope.spawn(move || {
                sync_loop(
                    &layout,
                    &settings,
                    engine,
                    None,
                    |wait| {
                        (
                            commands.recv_timeout(wait),
                            std::mem::take(&mut *events.lock().unwrap()),
                        )
                    },
                    Instant::now,
                    |report| {
                        let _ = output.send(report.clone());
                    },
                );
            });
            check(&send, &reports);
        });
    }

    fn next_report(reports: &Receiver<Report>) -> Report {
        reports.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn two_files() -> (tempfile::TempDir, Engine, [Backup; 2]) {
        let temp = tempfile::tempdir().unwrap();
        let roots = ["one", "two"].map(|name| temp.path().join(name));
        let mut engine = Engine::open(&temp.path().join("state"), &roots).unwrap();
        let paths = ["a/SKILL.md", "b/SKILL.md"];
        for value in ["old", "new"] {
            for path in paths {
                let file = roots[0].join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, value).unwrap();
            }
            engine.scanner.invalidate();
            engine.reconcile(&[], None, None).unwrap();
        }
        let backups = paths.map(|path| {
            engine
                .ledger
                .history
                .iter()
                .find(|b| b.path == path)
                .unwrap()
                .clone()
        });
        (temp, engine, backups)
    }

    fn simulate(
        engine: Engine,
        mut inputs: impl Iterator<Item = (u64, bool, Option<Command>)>,
    ) -> Vec<u64> {
        let (layout, settings) = local_config(&engine);
        let start = Instant::now();
        let millis = std::cell::Cell::new(0);
        let mut scans = Vec::new();
        sync_loop(
            &layout,
            &settings,
            engine,
            None,
            |_| {
                let Some((at, changed, command)) = inputs.next() else {
                    return (
                        Err(mpsc::RecvTimeoutError::Disconnected),
                        Changes::default(),
                    );
                };
                millis.set(at);
                (
                    command.ok_or(mpsc::RecvTimeoutError::Timeout),
                    Changes {
                        all: changed,
                        ..Default::default()
                    },
                )
            },
            || start + Duration::from_millis(millis.get()),
            |report| {
                assert!(report.error.is_none(), "{:?}", report.error);
                scans.push(millis.get());
            },
        );
        scans
    }

    #[test]
    fn parked_worker_wakes_for_changes_commands_and_shutdown() {
        let events = Arc::new(Mutex::new(Changes::default()));
        let pending = events.clone();
        let (send, commands) = mpsc::channel();
        let (ready, waiting) = mpsc::channel();
        let join = thread::spawn(move || {
            loop {
                let (cmd, change) = poll_input(&commands, &pending, Duration::from_secs(30));
                if change.pending() {
                    ready.send("event").unwrap();
                }
                match cmd {
                    Ok(Command::Scan) => ready.send("scan").unwrap(),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => {}
                }
            }
            ready.send("stopped").unwrap();
        });
        let mut worker = Worker {
            channel: Some((send, join)),
            activity: Default::default(),
            reports: Default::default(),
        };
        events.lock().unwrap().all = true;
        worker.channel.as_ref().unwrap().1.thread().unpark();
        let next = || waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next(), "event");
        worker.send(Command::Scan).unwrap();
        assert_eq!(next(), "scan");
        worker.stop();
        assert_eq!(next(), "stopped");
    }

    #[test]
    fn watcher_keeps_both_names_and_falls_back_for_unknown_events() {
        use notify::event::{ModifyKind, RenameMode};
        use notify::{Event, EventKind};
        let roots = [PathBuf::from("root")];
        let rules = Exclusions::default();
        let renamed = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(roots[0].join("OLD"))
            .add_path(roots[0].join("New"));
        let mut changes = Changes::event(&roots, &rules, Ok(renamed));
        assert_eq!(
            changes.keys,
            BTreeSet::from(["old".to_owned(), "new".to_owned()])
        );
        for i in 0..256 {
            let event =
                Event::new(EventKind::Any).add_path(roots[0].join(format!("item{i}/SKILL.md")));
            changes.merge(Changes::event(&roots, &rules, Ok(event)));
        }
        assert!(changes.all && changes.keys.is_empty());
        let path = roots[0].join("item/SKILL.md");
        let single =
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Any))).add_path(path.clone());
        let changes = Changes::event(&roots, &rules, Ok(single));
        assert!(changes.needs_full_scan());
        assert!(!changes.all);
        assert_eq!(changes.paths, BTreeSet::from([path]));
        for path in [roots[0].clone(), PathBuf::from("unknown")] {
            let event = Event::new(EventKind::Any).add_path(path);
            assert!(Changes::event(&roots, &rules, Ok(event)).all);
        }
    }

    #[test]
    #[cfg(windows)]
    fn split_renames_across_polls_preserve_both_ends_and_ignore_unwatched_pairs() {
        use notify::{
            Event, EventKind,
            event::{
                ModifyKind,
                RenameMode::{From, To},
            },
        };
        let roots = [PathBuf::from("one"), PathBuf::from("two")];
        let change = |root: usize, path: &str, mode| {
            let event = Event::new(EventKind::Modify(ModifyKind::Name(mode)))
                .add_path(roots[root].join(path));
            Changes::event(&roots, &Exclusions::default(), Ok(event))
        };
        let mut batch = change(0, "first/a", From);
        assert!(batch.needs_full_scan());
        let mut next = change(0, "second/b", To);
        next.merge(change(0, "draft/write.tmp", From));
        next.merge(change(0, "draft/SKILL.md", To));
        batch.merge(next);
        assert!(!batch.needs_full_scan());
        assert_eq!(
            batch.keys,
            BTreeSet::from(["first".into(), "second".into(), "draft".into()])
        );

        let mut ignored = change(0, ".git/index.lock", From);
        assert!(ignored.pending());
        ignored.merge(change(0, ".git/index", To));
        assert!(!ignored.pending());
        for (a, b, root) in [(From, To, 1), (To, From, 0), (From, From, 0)] {
            let mut unknown = change(0, "a", a);
            unknown.merge(change(root, "b", b));
            assert!(unknown.needs_full_scan());
        }
        for _ in 0..=Changes::LIMIT {
            batch.merge(change(0, "a", From));
        }
        assert!(batch.all && batch.renames.is_empty());
    }

    #[test]
    fn notified_same_stamp_edits_refresh_only_the_edited_file() {
        use crate::storage::{BODY_CHECKS, CAPTURE_MISSES};
        use notify::{Event, EventKind, event::ModifyKind};

        for at in [1000, 29900] {
            let (_temp, mut engine, _) = two_files();
            let (layout, settings) = local_config(&engine);
            let roots = engine.roots.clone();
            let file = roots[0].join("a/SKILL.md");
            fs::write(roots[0].join("a/help"), "unchanged").unwrap();
            engine.reconcile(&[], None, None).unwrap();
            let start = Instant::now();
            let elapsed = std::cell::Cell::new(0);
            let mut times =
                [0, at, at + 950, at + 2000, at + 2950, at + 4000, at + 4950].into_iter();
            let mut history = None;
            let mut reports = 0;
            sync_loop(
                &layout,
                &settings,
                engine,
                None,
                |_| {
                    let Some(time) = times.next() else {
                        return (
                            Err(mpsc::RecvTimeoutError::Disconnected),
                            Changes::default(),
                        );
                    };
                    elapsed.set(time);
                    let mut changes = Changes::default();
                    if [at, at + 2000, at + 4000].contains(&time) {
                        let old = file.metadata().unwrap().modified().unwrap();
                        let value = if time == at + 4000 { "\u{200b}" } else { "now" };
                        fs::write(&file, value).unwrap();
                        fs::File::options()
                            .write(true)
                            .open(&file)
                            .unwrap()
                            .set_modified(old)
                            .unwrap();
                        let event =
                            Event::new(EventKind::Modify(ModifyKind::Any)).add_path(file.clone());
                        changes = Changes::event(&roots, &settings.excluded_skills, Ok(event));
                        BODY_CHECKS.set(0);
                        CAPTURE_MISSES.set(0);
                    }
                    (Err(mpsc::RecvTimeoutError::Timeout), changes)
                },
                || start + Duration::from_millis(elapsed.get()),
                |report| {
                    reports += 1;
                    assert!(report.error.is_none(), "{:?}", report.error);
                    if elapsed.get() == 0 {
                        return;
                    }
                    assert_eq!(fs::read(roots[1].join("a/SKILL.md")).unwrap(), b"now");
                    assert_eq!(report.changed, 1);
                    if elapsed.get() == at + 4950 {
                        assert!(report.rule_matches.as_ref().unwrap().contains_key("a"));
                    } else if let Some(count) = history {
                        assert_eq!(report.history.len(), count);
                    } else {
                        history = Some(report.history.len());
                        assert_eq!(BODY_CHECKS.get(), 1);
                        assert_eq!(CAPTURE_MISSES.get(), 1);
                    }
                },
            );
            assert_eq!(reports, 4);
        }
    }

    #[test]
    fn periodic_scan_follows_partial_refresh_even_with_more_notifications() {
        let (_temp, engine, _) = two_files();
        let (layout, settings) = local_config(&engine);
        let roots = engine.roots.clone();
        let start = Instant::now();
        let elapsed = std::cell::Cell::new(0);
        let mut times = [0, 1000, 1950, 30000].into_iter();
        let reports_pending = std::cell::Cell::new(false);
        let mut reports = Vec::new();
        sync_loop(
            &layout,
            &settings,
            engine,
            None,
            |wait| {
                match elapsed.get() {
                    0 if !reports_pending.get() => assert_eq!(wait, Duration::ZERO),
                    0 => assert_eq!(wait, Duration::from_secs(30)),
                    1000 => assert_eq!(wait, Duration::from_millis(950)),
                    1950 => assert_eq!(wait, Duration::from_millis(28050)),
                    _ => {}
                }
                let Some(at) = times.next() else {
                    return (
                        Err(mpsc::RecvTimeoutError::Disconnected),
                        Changes::default(),
                    );
                };
                elapsed.set(at);
                let mut changes = Changes::default();
                if at == 1000 {
                    for name in ["a", "b"] {
                        fs::write(roots[0].join(name).join("SKILL.md"), "updated").unwrap();
                    }
                    changes.keys.insert("a".to_owned());
                }
                (Err(mpsc::RecvTimeoutError::Timeout), changes)
            },
            || start + Duration::from_millis(elapsed.get()),
            |report| {
                assert!(report.error.is_none(), "{:?}", report.error);
                reports_pending.set(true);
                reports.push(elapsed.get());
                if elapsed.get() == 1950 {
                    assert_eq!(fs::read(roots[1].join("a/SKILL.md")).unwrap(), b"updated");
                    assert_eq!(fs::read(roots[1].join("b/SKILL.md")).unwrap(), b"new");
                }
            },
        );
        assert_eq!(reports, [0, 1950, 30000]);
        assert_eq!(fs::read(roots[1].join("b/SKILL.md")).unwrap(), b"updated");
    }

    #[test]
    fn live_settings_keep_the_worker_and_scheduled_scan() {
        let (_temp, engine, _) = two_files();
        let (_, mut settings) = local_config(&engine);
        settings.conflict_mode = ConflictMode::Always;
        let mut manual = settings.clone();
        manual.manual = Some(Ipv4Addr::LOCALHOST);
        let inputs = [
            (0, false, None),
            (100, false, Some(Command::Configure(settings.clone()))),
            (200, false, Some(Command::Configure(manual))),
            (30000, false, None),
        ];
        assert_eq!(simulate(engine, inputs.into_iter()), [0, 100, 200, 30000]);
        for changed in [
            Settings {
                enabled: false,
                ..settings.clone()
            },
            Settings {
                folders: Vec::new(),
                ..settings.clone()
            },
            Settings {
                key: "a".repeat(64),
                local_only: false,
                ..settings.clone()
            },
        ] {
            assert!(!settings.can_keep_worker(&changed));
        }
        let mut changed = settings.clone();
        changed.excluded_skills.exclude_invisible = false;
        assert!(!settings.can_keep_worker(&changed));
    }

    #[test]
    fn removing_one_skill_rechecks_only_its_copies_and_reuses_the_others() {
        use crate::storage::{BODY_CHECKS, CAPTURE_MISSES, management::inventory};
        let temp = tempfile::tempdir().unwrap();
        let roots = ["one", "two"].map(|name| temp.path().join(name));
        let data = temp.path().join("state");
        let mut engine = Engine::open(&data, &roots).unwrap();
        for root in &roots {
            for i in 0..100 {
                let dir = root.join(format!("skill-{i}"));
                fs::create_dir(&dir).unwrap();
                fs::write(dir.join("SKILL.md"), "marker").unwrap();
                fs::write(dir.join("notes"), "helper").unwrap();
            }
        }
        engine.reconcile(&[], None, None).unwrap();
        let request = |name: &str| {
            let keys = std::collections::BTreeSet::from([name.to_owned()]);
            let skills = inventory(&roots, Some(&keys)).unwrap();
            Removal::new(roots.to_vec(), skills, &Exclusions::default())
        };
        let (tx, rx) = mpsc::channel();
        let command = Command::Remove(request("skill-0"), tx);
        BODY_CHECKS.set(0);
        CAPTURE_MISSES.set(0);
        assert_eq!(
            simulate(engine, [(0, false, Some(command))].into_iter()),
            [0]
        );
        rx.recv().unwrap().unwrap();
        // 移動前は2か所 × 2ファイル。次の照合で残り396件を読み直さない。
        assert_eq!(BODY_CHECKS.take(), 4);
        assert_eq!(CAPTURE_MISSES.take(), 0);

        crate::engine::remove_paused(&data, &Exclusions::default(), &request("skill-1")).unwrap();
        assert_eq!(BODY_CHECKS.take(), 4);
        assert_eq!(CAPTURE_MISSES.take(), 0);
    }

    #[test]
    fn continuous_notifications_allow_scans() {
        // 手動の再確認、定期スキャン直前の通知、通常の連続通知。
        for (offset, manual, expected) in [(0, true, 3000), (29000, false, 32000), (0, false, 3200)]
        {
            let (_temp, engine, _) = two_files();
            let roots = engine.roots.clone();
            let log = roots[0].join("logs/trace.txt");
            fs::create_dir(log.parent().unwrap()).unwrap();
            assert!(watched_path(&roots, &log, &Exclusions::default()));
            let inputs = (0..=17).map(|i| {
                if i == 0 {
                    return (0, false, None);
                }
                if i == 1 {
                    fs::write(roots[0].join("a/SKILL.md"), "finished").unwrap();
                }
                fs::write(&log, i.to_string()).unwrap();
                (
                    offset + i * 200,
                    true,
                    (manual && i == 5).then_some(Command::Scan),
                )
            });
            assert_eq!(simulate(engine, inputs), [0, expected]);
            assert_eq!(fs::read(roots[1].join("a/SKILL.md")).unwrap(), b"finished");
            assert!(!roots[1].join("logs").exists());
        }
    }

    #[test]
    fn burst_notifications_wait_for_completed_files() {
        // 起動時の確認待ちでも、通常の変更検知でも、書きかけの内容を配らない。
        for startup in [false, true] {
            let (_temp, engine, _) = two_files();
            let roots = engine.roots.clone();
            let marker = roots[0].join("logs/SKILL.md");
            fs::create_dir(marker.parent().unwrap()).unwrap();
            let inputs = [0, 100, 700, 950, 1000, 1900, 1950]
                .into_iter()
                .skip(usize::from(startup))
                .map(|at| {
                    assert_eq!(fs::read(roots[1].join("a/SKILL.md")).unwrap(), b"new");
                    assert!(!roots[1].join("logs").exists());
                    match at {
                        100 | 700 => fs::write(roots[0].join("a/SKILL.md"), "partial").unwrap(),
                        1000 => {
                            fs::write(roots[0].join("a/SKILL.md"), "finished").unwrap();
                            fs::write(&marker, "added").unwrap();
                        }
                        _ => {}
                    }
                    (at, matches!(at, 100 | 700 | 1000), None)
                });
            let scans = simulate(engine, inputs);
            assert_eq!(scans, if startup { vec![1950] } else { vec![0, 1950] });
            assert_eq!(fs::read(roots[1].join("a/SKILL.md")).unwrap(), b"finished");
            assert_eq!(fs::read(roots[1].join("logs/SKILL.md")).unwrap(), b"added");
        }
    }

    #[test]
    fn file_restores_during_change_delay_run_in_request_order() {
        for reverse in [false, true] {
            let (_temp, engine, mut backups) = two_files();
            let roots = engine.roots.clone();
            if reverse {
                backups.reverse();
            }
            with_restores(engine, backups.clone().map(Restore::File), |_, reports| {
                for (i, backup) in backups.iter().enumerate() {
                    let report = next_report(reports);
                    assert!(report.error.is_none(), "{:?}", report.error);
                    assert_eq!(report.changed, 2 * (i + 1));
                    assert_eq!(report.history.last().unwrap().path, backup.path);
                    assert_eq!(
                        report.catalog[&backup.path].value.as_ref(),
                        Some(&backup.blob)
                    );
                    for root in &roots {
                        assert_eq!(fs::read(root.join(&backup.path)).unwrap(), b"old");
                    }
                }
            });
        }
    }

    #[test]
    fn failed_restore_is_reported_even_if_the_next_one_succeeds() {
        let (_temp, engine, mut backups) = two_files();
        let roots = engine.roots.clone();
        backups[0].when += 1;
        with_restores(engine, backups.map(Restore::File), |send, reports| {
            assert!(next_report(reports).error.is_some());
            let done = next_report(reports);
            assert!(done.error.is_some());
            assert_eq!(done.changed, 2);
            for root in &roots {
                assert_eq!(fs::read(root.join("a/SKILL.md")).unwrap(), b"new");
                assert_eq!(fs::read(root.join("b/SKILL.md")).unwrap(), b"old");
            }
            send.send(Command::Scan).unwrap();
            assert!(next_report(reports).error.is_none());
        });
    }

    #[test]
    fn deletion_approval_or_cancellation_only_applies_to_the_first_restore() {
        for approve in [false, true] {
            let (_temp, mut engine, [backup, _]) = two_files();
            let roots = engine.roots.clone();
            engine.conflict_mode = ConflictMode::Always;
            for (root, value) in roots.iter().zip(["short", "long"]) {
                fs::create_dir(root.join("review")).unwrap();
                fs::write(root.join("review/SKILL.md"), value).unwrap();
            }
            for i in 0..10 {
                fs::write(roots[1].join(format!("review/{i}")), "keep until approved").unwrap();
            }
            engine.scanner.invalidate();
            engine.reconcile(&[], None, None).unwrap();
            let event = engine
                .ledger
                .history
                .iter()
                .find_map(|b| b.skill.clone())
                .unwrap();
            let first = Restore::Skill {
                expected: Arc::new(crate::model::skill_files(
                    &engine.ledger.catalog,
                    &event.name,
                )),
                event,
                index: 0,
            };
            with_restores(engine, [first, Restore::File(backup)], |send, reports| {
                let pending = next_report(reports);
                assert!(pending.pending_restore);
                let (token, count) = pending.pending_delete.unwrap();
                assert_eq!(count, 10);
                assert_eq!(fs::read(roots[0].join("a/SKILL.md")).unwrap(), b"new");
                let action = if approve {
                    Command::Approve(token)
                } else {
                    Command::CancelRestore
                };
                send.send(action).unwrap();
                if approve {
                    let approved = next_report(reports);
                    assert!(approved.error.is_none(), "{:?}", approved.error);
                    assert!(approved.pending_delete.is_none());
                }
                let done = next_report(reports);
                assert!(done.error.is_none(), "{:?}", done.error);
                assert!(done.pending_delete.is_none());
                assert!(!done.pending_restore);
                assert_eq!(roots[1].join("review/9").exists(), !approve);
                assert_eq!(done.awaiting_choice, !approve);
                for root in &roots {
                    assert_eq!(fs::read(root.join("a/SKILL.md")).unwrap(), b"old");
                }
            });
        }
    }
}
