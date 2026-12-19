use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_normalization::UnicodeNormalization;

use crate::storage::check_path;

pub type Tree = BTreeMap<String, Blob>;
pub type Catalog = BTreeMap<String, Version>;
type Clock = BTreeMap<String, u64>;

pub fn skill_key(name: &str) -> String {
    if name.is_ascii() {
        name.to_ascii_lowercase()
    } else {
        name.to_lowercase().nfc().collect()
    }
}

pub mod exclusions;
pub use exclusions::Exclusions;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Blob {
    pub hash: String,
    pub size: u64,
    pub executable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub clock: Clock,
    // 削除は値なしで記録し、全端末への伝播後も記録を保持する。
    pub value: Option<Blob>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    pub path: String,
    pub blob: Blob,
    pub when: u64,
    pub conflict: bool,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    pub device: String,
    pub catalog: Arc<Catalog>,
    #[serde(default)]
    pub suspended: Arc<Catalog>,
    #[serde(default)]
    pub bindings: BTreeMap<PathBuf, PathBuf>,
    pub observed: BTreeMap<PathBuf, Arc<Tree>>,
    pub history: Arc<Vec<Backup>>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn random_key() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(blake3::Hash::from_bytes(bytes).to_hex().to_string())
}

pub fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub fn validate(catalog: &Catalog) -> Result<()> {
    ensure!(catalog.len() <= 50_000, msg("error.files_limit"));
    let mut spellings = BTreeMap::new();
    let mut total = 0;
    for (path, version) in catalog {
        check_path(path)?;
        ensure!(
            !version.clock.is_empty()
                && version.clock.len() <= 256
                && version
                    .clock
                    .iter()
                    .all(|(id, n)| valid_hash(id) && *n > 0 && *n < u64::MAX),
            msg("error.invalid_version")
        );
        if let Some(blob) = &version.value {
            ensure!(
                valid_hash(&blob.hash) && blob.size <= crate::storage::MAX_SIZE,
                msg("error.invalid_file")
            );
            total += blob.size;
            ensure!(total <= 8_u64 << 30, msg("error.size_limit"));
            // 親フォルダも含め、同じパスに異なる表記が混在する場合は拒否する。
            for end in path.match_indices('/').map(|(i, _)| i).chain([path.len()]) {
                let prefix = &path[..end];
                let previous = spellings.entry(prefix.to_lowercase()).or_insert(prefix);
                ensure!(
                    *previous == prefix,
                    msg("error.path_collision").with(format!("{previous} / {prefix}"))
                );
                if end != path.len() {
                    ensure!(
                        !catalog.get(prefix).is_some_and(|v| v.value.is_some()),
                        msg("error.path_overlap").with(prefix)
                    );
                }
            }
            let skill = path.split('/').next().unwrap();
            ensure!(
                catalog.contains_key(&format!("{skill}/SKILL.md")),
                msg("error.outside_skill").with(path)
            );
        }
    }
    Ok(())
}

fn covers(a: &Clock, b: &Clock) -> bool {
    b.iter().all(|(id, n)| a.get(id).is_some_and(|m| m >= n))
}

impl Version {
    pub fn edit(parent: Option<&Self>, actor: &str, value: Option<Blob>) -> Result<Self> {
        let mut clock = parent.map(|p| p.clock.clone()).unwrap_or_default();
        let tick = clock.entry(actor.to_owned()).or_default();
        *tick = tick
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!(msg("error.version_limit")))?;
        Ok(Self { clock, value })
    }
}

impl Ledger {
    // 因果関係があれば新しい変更を採用する。独立した編集では削除より実体を優先し、
    // 両方の時計を統合して採用されなかった変更の再適用を防ぐ。
    pub fn merge(&mut self, path: &str, mut incoming: Version) -> Result<()> {
        if let Some(old) = self.catalog.get(path) {
            if covers(&old.clock, &incoming.clock) {
                ensure!(
                    old.clock != incoming.clock || old.value == incoming.value,
                    msg("error.different_data").with(path)
                );
                return Ok(());
            }
            let concurrent = !covers(&incoming.clock, &old.clock);
            if concurrent {
                for (id, tick) in &old.clock {
                    let entry = incoming.clock.entry(id.clone()).or_default();
                    *entry = (*entry).max(*tick);
                }
            }
            if old.value != incoming.value {
                let losing = if concurrent && old.value > incoming.value {
                    std::mem::replace(&mut incoming.value, old.value.clone())
                } else {
                    old.value.clone()
                };
                if let Some(blob) = losing {
                    Arc::make_mut(&mut self.history).push(Backup {
                        path: path.into(),
                        blob,
                        when: now(),
                        conflict: concurrent,
                    });
                }
            }
        }
        Arc::make_mut(&mut self.catalog).insert(path.into(), incoming);
        Ok(())
    }

    pub fn skill_counts(&self) -> Vec<(String, usize)> {
        let mut counts = BTreeMap::new();
        for (path, version) in self.catalog.iter() {
            if version.value.is_some()
                && let Some((name, relative)) = path.split_once('/')
            {
                let (files, has_marker) = counts.entry(name).or_insert((0, false));
                *files += 1;
                *has_marker |= relative == "SKILL.md";
            }
        }
        counts
            .into_iter()
            .filter(|(_, (_, has_marker))| *has_marker)
            .map(|(name, (files, _))| (name.to_owned(), files))
            .collect()
    }
}
