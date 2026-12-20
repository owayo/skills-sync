use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_normalization::UnicodeNormalization;

use crate::storage::check_path;

pub type Tree = BTreeMap<String, Blob>;
pub type Catalog = BTreeMap<String, Version>;
type Clock = BTreeMap<String, u64>;
const MAX_ACTORS: usize = 256;

pub fn skill_key(name: &str) -> String {
    if name.is_ascii() {
        name.to_ascii_lowercase()
    } else {
        name.to_lowercase().nfc().collect()
    }
}

pub mod exclusions;
pub mod text;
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
    // Optional hint only. Never request or serve historical objects over the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    pub path: String,
    pub blob: Blob,
    pub when: u64,
    pub conflict: bool,
    #[serde(default)]
    pub merged: bool,
    // Older ledgers have only the single displaced file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<Arc<SkillConflict>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Folder(PathBuf),
    Computer(String),
    Synced,
    BeforeChoice,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SkillCopy {
    pub source: Source,
    pub files: Tree,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SkillConflict {
    pub id: String,
    pub name: String,
    pub copies: Vec<SkillCopy>,
    pub selected: Option<usize>,
}

impl SkillConflict {
    pub fn add(&mut self, source: Source, files: Tree) {
        if !self.copies.iter().any(|copy| copy.files == files) {
            self.copies.push(SkillCopy { source, files });
        }
    }
}

pub fn skill_files(catalog: &Catalog, name: &str) -> Tree {
    let prefix = format!("{name}/");
    catalog
        .range(prefix.clone()..)
        .take_while(|(path, _)| path.starts_with(&prefix))
        .filter_map(|(path, v)| Some((path.clone(), v.value.clone()?)))
        .collect()
}

#[derive(Clone)]
pub enum Restore {
    File(Backup),
    Skill {
        event: Arc<SkillConflict>,
        index: usize,
        expected: Arc<Tree>,
    },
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
            version.base.as_deref().is_none_or(valid_hash)
                && !version.clock.is_empty()
                && version.clock.len() <= MAX_ACTORS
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

// The peers doing the same merge must produce the same clock immediately.
// Give each pair of branches a shared actor. Repeated edits by the same
// writers advance its counter instead of adding an actor per file revision.
fn merge_actor(a: &Clock, b: &Clock) -> Result<String> {
    fn ahead<'a>(a: &'a Clock, b: &Clock) -> Vec<&'a str> {
        a.iter()
            .filter(|(id, tick)| b.get(*id).is_none_or(|other| other < *tick))
            .map(|(id, _)| id.as_str())
            .collect()
    }
    let mut branches = [ahead(a, b), ahead(b, a)];
    branches.sort();
    let id = serde_json::to_vec(&("text-merge-v1", branches))?;
    Ok(blake3::hash(&id).to_hex().to_string())
}

impl Version {
    pub fn edit(
        parent: Option<&Self>,
        actor: &str,
        value: Option<Blob>,
        observed_path: Option<&str>,
    ) -> Result<Self> {
        // Never infer an editing base for a restore or an unobserved copy.
        let base = observed_path
            .filter(|p| text::eligible(p))
            .and_then(|_| parent?.value.as_ref())
            .filter(|before| !before.executable && value.as_ref().is_some_and(|b| !b.executable))
            .map(|before| before.hash.clone());
        let mut version = Self {
            clock: parent.map(|p| p.clock.clone()).unwrap_or_default(),
            value,
            base,
        };
        version.advance(actor.to_owned())?;
        Ok(version)
    }

    fn advance(&mut self, actor: String) -> Result<()> {
        let tick = self.clock.entry(actor).or_default();
        *tick = tick
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!(msg("error.version_limit")))?;
        Ok(())
    }

    // Return true only when a clean text merge replaced the whole-file choice.
    fn resolve_concurrent(&mut self, other: &Self, combined: Option<Blob>) -> Result<bool> {
        let actor = if combined.is_some() {
            Some(merge_actor(&self.clock, &other.clock)?)
        } else {
            None
        };
        for (id, tick) in &other.clock {
            let entry = self.clock.entry(id.clone()).or_default();
            *entry = (*entry).max(*tick);
        }
        if self.value == other.value {
            if self.base != other.base {
                self.base = None;
            }
            return Ok(false);
        }
        // A peer without the base may join the same clocks but keep just
        // one input. The merged content must supersede that join.
        if let Some(actor) = actor
            && (self.clock.len() < MAX_ACTORS || self.clock.contains_key(&actor))
        {
            self.advance(actor)?;
            self.value = combined;
            return Ok(true);
        }
        self.base = None;
        if other.value > self.value {
            self.value = other.value.clone();
        }
        Ok(false)
    }
}

impl Ledger {
    fn merge_text(
        &self,
        path: &str,
        left: &Version,
        right: &Version,
        objects: &Path,
        excluded: &Exclusions,
    ) -> Result<Option<Blob>> {
        if left.value == right.value || left.base != right.base {
            return Ok(None);
        }
        let (Some(base), Some(a), Some(b)) = (&left.base, &left.value, &right.value) else {
            return Ok(None);
        };
        // Require a local record for this path. A peer-supplied hash alone
        // cannot select an arbitrary historical object as the merge base.
        let Some(original) = self
            .history
            .iter()
            .rev()
            .find(|entry| entry.path == path && entry.blob.hash == *base)
        else {
            return Ok(None);
        };
        text::combine(objects, path, &original.blob, a, b, excluded)
    }

    // 因果関係があれば新しい変更を採用する。独立した編集では削除より実体を優先し、
    // 両方の時計を統合して採用されなかった変更の再適用を防ぐ。
    pub fn merge(
        &mut self,
        path: &str,
        mut incoming: Version,
        objects: &Path,
        excluded: &Exclusions,
    ) -> Result<()> {
        if let Some(old) = self.catalog.get(path) {
            let divergent = old.clock == incoming.clock && old.value != incoming.value;
            if divergent {
                // Whole-file joins from several writers can reach the same
                // clock in different orders with different surviving files.
                // A single writer cannot legitimately reuse a revision.
                ensure!(
                    old.clock.len() > 1
                        && old.base.is_none()
                        && incoming.base.is_none()
                        && old.value.is_some()
                        && incoming.value.is_some(),
                    msg("error.different_data").with(path)
                );
            } else if covers(&old.clock, &incoming.clock) {
                // A client without the optional base field must also reach an
                // identical catalog digest. Never invent a missing ancestry.
                if old.clock == incoming.clock && old.base.is_some() && old.base != incoming.base {
                    Arc::make_mut(&mut self.catalog).get_mut(path).unwrap().base = None;
                }
                return Ok(());
            }
            let concurrent = divergent || !covers(&incoming.clock, &old.clock);
            let new_value = incoming.value.clone();
            let merged = if concurrent {
                let combined = self.merge_text(path, old, &incoming, objects, excluded)?;
                incoming.resolve_concurrent(old, combined)?
            } else {
                false
            };
            if divergent {
                // Both peers publish the same repair as a successor, so a
                // stale copy of either join cannot reopen the conflict.
                incoming.advance(blake3::hash(b"repair-join-v1").to_hex().to_string())?;
            }
            if old.value != new_value {
                for blob in [&old.value, &new_value].into_iter().flatten() {
                    // A concurrent deletion is also a choice, even if the
                    // surviving file won the automatic comparison.
                    if incoming.value.as_ref() != Some(blob)
                        || (concurrent && (old.value.is_none() || new_value.is_none()))
                    {
                        Arc::make_mut(&mut self.history).push(Backup {
                            path: path.into(),
                            blob: blob.clone(),
                            when: now(),
                            conflict: concurrent && !merged,
                            merged,
                            skill: None,
                        });
                    }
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
