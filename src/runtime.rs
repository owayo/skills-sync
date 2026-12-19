use crate::i18n::msg;
use anyhow::{Context, Result, ensure};
use notify::{RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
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
    engine::Engine,
    model::{Backup, Catalog, Exclusions, now, valid_hash},
    network::{Network, NetworkIssue},
    storage::{management::Removal, save_json, watched_path},
    wire::Snapshot,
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
            settings.validate_key()?;
        }
        if settings.folders.is_empty() {
            settings.folders = Self::defaults(&self.home);
        }
        Ok(settings)
    }

    pub fn save(&self, settings: &Settings) -> Result<()> {
        settings.validate_key()?;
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
    pub enabled: bool,
    pub manual: Option<Ipv4Addr>,
    #[serde(default)]
    pub folders: Vec<PathBuf>,
    #[serde(flatten)]
    pub excluded_skills: Exclusions,
    #[serde(default)]
    pub hide_excluded_skills: bool,
}

fn start_by_default() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            key: String::new(),
            language: Default::default(),
            auto_start: start_by_default(),
            enabled: false,
            manual: None,
            folders: Vec::new(),
            excluded_skills: Exclusions::default(),
            hide_excluded_skills: false,
        }
    }
}

impl Settings {
    fn validate_key(&self) -> Result<()> {
        // The picker can be saved before a group has been created or joined.
        if self.enabled || !self.key.is_empty() {
            self.secret()?;
        }
        Ok(())
    }

    fn secret(&self) -> Result<[u8; 32]> {
        ensure!(valid_hash(&self.key), msg("error.invalid_key"));
        Ok(*blake3::Hash::from_hex(&self.key)?.as_bytes())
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

#[derive(Default, Clone)]
pub struct Report {
    pub rule_matches: Option<Arc<Exclusions>>,
    pub skills: Arc<Vec<(String, usize)>>,
    pub history: Arc<Vec<Backup>>,
    pub peers: BTreeMap<String, (String, String, u64)>,
    pub folders: usize,
    pub skipped: usize,
    pub checked: u64,
    pub changed: usize,
    pub error: Option<Arc<anyhow::Error>>,
    pub network_error: Option<NetworkIssue>,
    pub pending_delete: Option<(String, usize)>,
}

pub enum Command {
    Remove(Removal, Sender<Result<()>>),
    Configure(Settings),
    Scan,
    Restore(Backup),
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
                }
                match commands.recv() {
                    Ok(Command::Configure(next)) => settings = next,
                    Ok(Command::Remove(request, reply)) => {
                        let result = if settings.enabled {
                            Err(anyhow::anyhow!(msg("error.resolve_sync")))
                        } else if !settings.key.is_empty() && request.roots != settings.folders {
                            Err(anyhow::anyhow!(msg("error.roots_changed")))
                        } else {
                            let _moving = events.begin();
                            request.move_to_trash()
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

    pub fn send(&self, command: Command) -> Result<()> {
        let (sender, _) = self.channel.as_ref().context(msg("error.stopped"))?;
        sender.send(command)?;
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some((sender, thread)) = self.channel.take() {
            drop(sender);
            let _ = thread.join();
        }
    }
}

fn snapshot(engine: &Engine, layout: &Layout) -> Result<Snapshot> {
    Snapshot::from_engine(engine, layout.name.clone())
}

fn run(
    layout: &Layout,
    settings: &Settings,
    commands: &Receiver<Command>,
    output: &Mutex<Option<Report>>,
    activity: &Arc<Activity>,
) -> Result<Settings> {
    let mut engine = Engine::open_filtered(
        &layout.data,
        &settings.folders,
        settings.excluded_skills.clone(),
    )?;
    engine.scanner.activity = activity.clone();
    let mut report = Report {
        folders: engine.roots.len(),
        ..Default::default()
    };
    let (tx, events) = mpsc::sync_channel(1);
    // Event bursts collapse into one pass. Polling remains active when the OS
    // drops notifications or a volume does not support recursive watches.
    let roots = engine.roots.clone();
    let mut excluded = settings.excluded_skills.clone();
    // A marker edit can make a previously excluded skill eligible again.
    excluded.body_hits = Default::default();
    let _watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // A rename can move a skill into or out of a managed directory.
        let changed = match event {
            Err(_) => true,
            Ok(event) if event.need_rescan() => true,
            Ok(event) => {
                !event.kind.is_access()
                    && (event.paths.is_empty()
                        || event
                            .paths
                            .iter()
                            .any(|p| watched_path(&roots, p, &excluded)))
            }
        };
        if changed {
            let _ = tx.try_send(());
        }
    })
    .and_then(|mut watcher| {
        for root in &engine.roots {
            watcher.watch(root, RecursiveMode::Recursive)?;
        }
        Ok(watcher)
    })
    .ok();
    let mut network: Option<Network> = None;
    let mut pending: BTreeMap<String, Catalog> = BTreeMap::new();
    let mut due = Instant::now();
    let mut stable = due;
    let mut full = due + Duration::from_secs(300);
    let mut restore = None;
    let mut approval = None;
    loop {
        match commands.recv_timeout(Duration::from_millis(100)) {
            Ok(Command::Configure(next)) => return Ok(next),
            Ok(cmd) => {
                match cmd {
                    Command::Remove(request, reply) => {
                        let _moving = activity.begin();
                        let result = engine.remove_skills(&request).map(|token| {
                            approval = Some(token);
                            engine.scanner.invalidate();
                        });
                        let _ = reply.send(result);
                    }
                    Command::Restore(backup) => restore = Some(backup),
                    Command::Approve(token) => approval = Some(token),
                    Command::Scan => engine.scanner.invalidate(),
                    Command::Configure(_) => unreachable!(),
                }
                due = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(Settings::default()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if events.try_recv().is_ok() {
            stable = Instant::now() + Duration::from_millis(950);
            due = stable;
        }
        if let Some(net) = &mut network {
            let old = report.network_error.clone();
            let updates = net.poll(settings.manual, &mut report.network_error);
            if !updates.is_empty() {
                report.network_error = None;
                report
                    .peers
                    .retain(|_, (_, _, seen)| now().saturating_sub(*seen) < 3600);
                for (addr, update) in updates {
                    let id = update.hello.id;
                    report.peers.insert(
                        id.clone(),
                        (update.hello.name, addr.ip().to_string(), now()),
                    );
                    if let Some(catalog) = update.remote
                        && (pending.len() < 4 || pending.contains_key(&id))
                    {
                        pending.insert(id, catalog);
                        due = Instant::now();
                    }
                }
                *output.lock().unwrap() = Some(report.clone());
            } else if old != report.network_error {
                *output.lock().unwrap() = Some(report.clone());
            }
        }
        if Instant::now() < due.max(stable) {
            continue;
        }
        if Instant::now() >= full {
            engine.scanner.invalidate();
            full = Instant::now() + Duration::from_secs(300);
        }
        let result = engine.reconcile(
            pending.values(),
            restore.as_ref(),
            approval.take().as_deref(),
        );
        report.pending_delete = engine.pending_delete.clone();
        match result {
            Ok(changed) => {
                pending.clear();
                restore = None;
                report.error = None;
                report.changed += changed;
                report.checked = now();
                report.skipped = engine.skipped;
                report.history = engine.ledger.history.clone();
                if network.as_ref().is_none_or(|net| {
                    !Arc::ptr_eq(&net.shared.catalog, &engine.ledger.catalog)
                        || net.shared.excluded.body_hits != engine.scanner.excluded.body_hits
                }) {
                    let mut counts: BTreeMap<&str, usize> =
                        engine.ledger.skills().into_iter().map(|n| (n, 0)).collect();
                    for (name, v) in engine.ledger.catalog.iter() {
                        if v.value.is_some()
                            && let Some(count) = counts.get_mut(name.split('/').next().unwrap())
                        {
                            *count += 1;
                        }
                    }
                    report.skills = Arc::new(
                        counts
                            .into_iter()
                            .map(|(n, count)| (n.into(), count))
                            .collect(),
                    );
                    let published = snapshot(&engine, layout)?;
                    if published.excluded.has_body_rules() {
                        report.rule_matches = Some(Arc::new(published.excluded.clone()));
                    }
                    if let Some(net) = &mut network {
                        net.publish(published);
                    } else {
                        network = Some(Network::bind(
                            settings.secret()?,
                            published,
                            activity.clone(),
                        )?);
                    }
                }
            }
            Err(e) => {
                report.error = Some(Arc::new(e));
                restore = None;
            }
        }
        *output.lock().unwrap() = Some(report.clone());
        due = Instant::now() + Duration::from_secs(30);
    }
}
