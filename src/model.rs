use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_normalization::UnicodeNormalization;

use crate::storage::check_path;

pub type Tree = BTreeMap<String, Blob>;
pub type Catalog = BTreeMap<String, Version>;
type Clock = BTreeMap<String, u64>;

pub fn skill_key(name: &str) -> String {
    name.to_lowercase().nfc().collect()
}

// Keep display spelling in settings, but match the complete first component
// consistently across case-insensitive volumes and macOS Unicode spellings.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<String>", into = "Vec<String>")]
pub struct Exclusions(Arc<BTreeMap<String, String>>);

impl From<Vec<String>> for Exclusions {
    fn from(names: Vec<String>) -> Self {
        Self(Arc::new(
            names.into_iter().map(|n| (skill_key(&n), n)).collect(),
        ))
    }
}

impl From<Exclusions> for Vec<String> {
    fn from(value: Exclusions) -> Self {
        value.names().cloned().collect()
    }
}

impl Exclusions {
    pub fn names(&self) -> impl ExactSizeIterator<Item = &String> {
        self.0.values()
    }

    pub fn matches(&self, path: &str) -> bool {
        !self.0.is_empty() && self.contains_key(&skill_key(path.split('/').next().unwrap()))
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    #[cfg(any(target_os = "macos", windows))]
    pub fn set(&mut self, name: &str, excluded: bool) -> bool {
        let key = skill_key(name);
        if self.contains_key(&key) == excluded {
            return false;
        }
        let names = Arc::make_mut(&mut self.0);
        if excluded {
            names.insert(key, name.to_owned());
        } else {
            names.remove(&key);
        }
        true
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Blob {
    pub hash: String,
    pub size: u64,
    pub executable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub clock: Clock,
    // A missing value is a deletion, retained even after all peers have seen it.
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
            // Reject aliases at every path component, including parent folders.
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
    // Causally newer changes win. For independent edits use a stable ordering
    // (live before deleted), then join both clocks to avoid replaying the loser.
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

    pub fn skills(&self) -> BTreeSet<&str> {
        self.catalog
            .iter()
            .filter(|(_, v)| v.value.is_some())
            .filter_map(|(p, _)| p.strip_suffix("/SKILL.md"))
            .collect()
    }
}
