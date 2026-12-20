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

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictMode {
    Automatic,
    #[default]
    Safe,
    Always,
}

// An initial scan can observe the same file in several independent folders.
// Its clock alone cannot distinguish that from an edit on a second computer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Origin {
    #[default]
    Unknown,
    Import,
    Edit,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub clock: Clock,
    #[serde(default)]
    origin: Origin,
    // 削除は値なしで記録し、全端末への伝播後も記録を保持する。
    pub value: Option<Blob>,
    // Optional hint only. Never request or serve historical objects over the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    // Source filesystem time can trigger review but never orders revisions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen: bool,
}

// Higher priority reasons take precedence when grouping a skill's changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewReason {
    DeleteEdit,
    Concurrent,
    Import,
    Older,
    Shorter,
    FewerFiles,
    Previous,
    UnknownOrigin,
    Divergent,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    pub path: String,
    pub blob: Blob,
    pub when: u64,
    pub conflict: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ReviewReason>,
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modified: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SkillConflict {
    pub id: String,
    pub name: String,
    pub copies: Vec<SkillCopy>,
    pub selected: Option<usize>,
    // Private until a user has selected a copy. Includes tombstones and
    // clocks for files present on just one side of the conflict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Catalog>,
}

impl SkillConflict {
    pub fn copy_index(&self, objects: &Path, files: &Tree) -> Option<usize> {
        self.copies.iter().position(|copy| {
            copy.files.len() == files.len()
                && files
                    .iter()
                    .all(|(path, blob)| text::equivalent(objects, Some(blob), copy.files.get(path)))
        })
    }

    pub fn add(
        &mut self,
        objects: &Path,
        source: Source,
        files: Tree,
        modified: BTreeMap<String, u64>,
    ) {
        if self.copy_index(objects, &files).is_none() {
            self.copies.push(SkillCopy {
                source,
                files,
                modified,
            });
        }
    }
}

pub fn skill_times(catalog: &Catalog, name: &str) -> BTreeMap<String, u64> {
    let prefix = format!("{name}/");
    catalog
        .range(prefix.clone()..)
        .take_while(|(p, _)| p.starts_with(&prefix))
        .filter_map(|(p, v)| Some((p.clone(), v.modified?)))
        .collect()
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
    fn review_reason(&self, incoming: &Self, concurrent: bool) -> Option<ReviewReason> {
        if self.clock == incoming.clock {
            return Some(ReviewReason::Divergent);
        }
        // Old joins could be published as a successor of the version they
        // displaced. A clock alone is not proof of a deliberate edit.
        let unknown = |v: &Self| v.origin == Origin::Unknown && !v.chosen;
        if unknown(incoming) || (concurrent && unknown(self)) {
            return Some(ReviewReason::UnknownOrigin);
        }
        if !concurrent {
            return None;
        }
        if [self.origin, incoming.origin].contains(&Origin::Import) {
            return Some(ReviewReason::Import);
        }
        // A real edit can safely survive a concurrent deletion in Safe mode.
        Some(if self.value.is_some() && incoming.value.is_some() {
            ReviewReason::Concurrent
        } else {
            ReviewReason::DeleteEdit
        })
    }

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
            origin: if parent.is_none() && observed_path.is_some() {
                Origin::Import
            } else {
                Origin::Edit
            },
            value,
            base,
            modified: None,
            chosen: false,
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

    pub fn supersedes(&self, old: &Self) -> bool {
        self.clock != old.clock && covers(&self.clock, &old.clock)
    }

    pub fn join_clock(&mut self, other: &Self) {
        for (id, tick) in &other.clock {
            let entry = self.clock.entry(id.clone()).or_default();
            *entry = (*entry).max(*tick);
        }
    }

    // Return true only when a clean text merge replaced the whole-file choice.
    fn resolve_concurrent(&mut self, other: &Self, combined: Option<Blob>) -> Result<bool> {
        let actor = if combined.is_some() {
            Some(merge_actor(&self.clock, &other.clock)?)
        } else {
            None
        };
        // Choose before joining. Even a join of many imports is still an
        // import. Never turn a legacy clock into evidence of an edit.
        let prefer_other = match (&self.value, &other.value) {
            (Some(_), Some(_)) if self.origin != other.origin => {
                self.origin == Origin::Import || other.origin == Origin::Edit
            }
            _ => other.value > self.value,
        };
        self.join_clock(other);
        // A join is never an explicit user decision about both inputs.
        self.chosen = false;
        if prefer_other {
            self.origin = other.origin;
        }
        if self.value == other.value {
            self.modified = self.modified.max(other.modified);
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
            if combined == other.value {
                self.modified = other.modified;
            } else if combined != self.value {
                self.modified = None;
            }
            self.value = combined;
            self.origin = Origin::Edit;
            self.chosen = false;
            return Ok(true);
        }
        self.base = None;
        if prefer_other {
            self.modified = other.modified;
            self.value = other.value.clone();
        }
        Ok(false)
    }
}

impl Ledger {
    pub fn pending(&self) -> impl Iterator<Item = &SkillConflict> {
        self.history
            .iter()
            .filter_map(|entry| entry.skill.as_deref())
            .filter(|event| event.pending.is_some())
    }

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
                ensure!(old.clock.len() > 1, msg("error.different_data").with(path));
            } else if covers(&old.clock, &incoming.clock) {
                // A client without the optional base field must also reach an
                // identical catalog digest. Never invent a missing ancestry.
                if old.clock == incoming.clock {
                    let clear_base = old.base.is_some() && old.base != incoming.base;
                    let chosen = old.chosen && incoming.chosen;
                    let modified = old.modified.min(incoming.modified);
                    if clear_base
                        || old.modified != modified
                        || old.chosen != chosen
                        || old.origin != incoming.origin
                    {
                        let version = Arc::make_mut(&mut self.catalog).get_mut(path).unwrap();
                        if version.origin != incoming.origin {
                            version.origin = Origin::Unknown;
                        }
                        if clear_base {
                            version.base = None;
                        }
                        version.chosen = chosen;
                        version.modified = modified;
                    }
                }
                return Ok(());
            }
            let concurrent = divergent || !covers(&incoming.clock, &old.clock);
            let new_value = incoming.value.clone();
            let same = text::equivalent(objects, old.value.as_ref(), new_value.as_ref());
            let reason = old.review_reason(&incoming, concurrent);
            let merged = if concurrent {
                let combined = if same || divergent {
                    None
                } else {
                    self.merge_text(path, old, &incoming, objects, excluded)?
                };
                incoming.resolve_concurrent(old, combined)?
            } else {
                false
            };
            if !same {
                for blob in [&old.value, &new_value].into_iter().flatten() {
                    // A concurrent deletion is also a choice, even if the
                    // surviving file won the automatic comparison.
                    if incoming.value.as_ref() != Some(blob)
                        || ((concurrent || reason.is_some())
                            && (old.value.is_none() || new_value.is_none()))
                    {
                        Arc::make_mut(&mut self.history).push(Backup {
                            path: path.into(),
                            blob: blob.clone(),
                            when: now(),
                            conflict: !merged && (concurrent || reason.is_some()),
                            reason: if merged { None } else { reason },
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
