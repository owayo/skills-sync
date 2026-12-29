use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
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

// 初回スキャンでは同じファイルを独立した複数のフォルダで検出し得る。
// 時計だけでは別の端末での編集と区別できない。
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
    // 統合の手掛かりにだけ使い、履歴のファイルは端末間で要求も送信もしない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    // 元ファイルの更新時刻は確認の要否にだけ使い、版の前後関係には使わない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen: bool,
}

// スキル単位で変更をまとめるときは優先度の高い理由を採用する。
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
    // 旧形式の台帳には置き換えられたファイル一つ分の記録しかない。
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
    // ユーザーが版を選ぶまで非公開とする。削除記録と
    // 片方の版にだけあるファイルの時計も含む。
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

// パスの辞書順では '/' の次が '0' なので、同じスキルの全階層を半開区間で取り出せる。
pub fn skill_range(name: &str) -> std::ops::Range<String> {
    format!("{name}/")..format!("{name}0")
}

pub fn skill_times(catalog: &Catalog, name: &str) -> BTreeMap<String, u64> {
    catalog
        .range(skill_range(name))
        .filter_map(|(p, v)| Some((p.clone(), v.modified?)))
        .collect()
}

pub fn skill_files(catalog: &Catalog, name: &str) -> Tree {
    catalog
        .range(skill_range(name))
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
    // この台帳への反映完了を示す観測差分の識別子。旧形式は差分を持たない。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub observation_generation: String,
    pub catalog: Arc<Catalog>,
    #[serde(default)]
    pub suspended: Arc<Catalog>,
    // 除外解除後の最初のスキャンが成功するまで、各同期先で最後に見た版を残す。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub suspended_observed: BTreeMap<PathBuf, Arc<Tree>>,
    // 除外中に追加した同期先で、削除記録のあるスキルをまだ確認していない場合に限る。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub suspended_imports: BTreeMap<PathBuf, BTreeSet<String>>,
    #[serde(default)]
    pub bindings: BTreeMap<PathBuf, PathBuf>,
    pub observed: BTreeMap<PathBuf, Arc<Tree>>,
    pub history: Arc<Vec<Backup>>,
    // この PC だけで削除したスキルは、本文がなくても同じルールの間は除外する。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub removed_by_rule: Arc<BTreeMap<String, exclusions::RuleMatch<exclusions::Rule>>>,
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

// 同じ統合を行う端末で直ちに同じ時計を得るため、分岐の組ごとに
// 共通の識別子を割り当てる。同じ書き手による再編集では
// 識別子を増やさず、既存のカウンターを進める。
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
    pub fn is_import(&self) -> bool {
        self.origin == Origin::Import
    }

    fn review_reason(&self, incoming: &Self, concurrent: bool) -> Option<ReviewReason> {
        if self.clock == incoming.clock {
            return Some(ReviewReason::Divergent);
        }
        // 旧版では統合結果が上書き前の版の後継として配信されることがあった。
        // 時計だけでは意図した編集と判断できない。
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
        // 安全優先でも、実際の編集と削除が競合した場合は編集を残せる。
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
        // 復元時や未確認のコピーについて編集元を推定しない。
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

    // ファイルを丸ごと選ぶ代わりに本文の統合が成功した場合だけ true を返す。
    fn resolve_concurrent(&mut self, other: &Self, combined: Option<Blob>) -> Result<bool> {
        let actor = if combined.is_some() {
            Some(merge_actor(&self.clock, &other.clock)?)
        } else {
            None
        };
        // 時計を合わせる前に採用する版を決める。初回コピー同士の統合は
        // 初回コピーとして扱い、旧版の時計から編集と推定しない。
        let prefer_other = match (&self.value, &other.value) {
            (Some(_), Some(_)) if self.origin != other.origin => {
                self.origin == Origin::Import || other.origin == Origin::Edit
            }
            _ => other.value > self.value,
        };
        self.join_clock(other);
        // 時計の統合は、ユーザーが両方の版を確認して選択したことを意味しない。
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
        // 元の版がない端末は同じ時計を統合しても片方の内容しか残せない。
        // 本文を統合できた版をその結果よりも新しくする。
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
        // 統合元にはこのパスのローカル履歴が必要。相手が送ったハッシュだけで
        // 任意の履歴ファイルを選べないようにする。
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
        digests: &mut text::Digests,
    ) -> Result<()> {
        if let Some(old) = self.catalog.get(path) {
            let divergent = old.clock == incoming.clock && old.value != incoming.value;
            if divergent {
                // 複数の書き手がいる場合、版を丸ごと選ぶ順序によって、
                // 統合後の時計が同じでも異なる内容が残ることがある。
                // 一人の書き手が同じ版番号を再利用することは認めない。
                ensure!(old.clock.len() > 1, msg("error.different_data").with(path));
            } else if covers(&old.clock, &incoming.clock) {
                // 編集元の情報を持たない端末ともカタログのダイジェストを一致させる。
                // 不明な編集元は補完しない。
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
            let same = digests.equivalent(objects, old.value.as_ref(), new_value.as_ref());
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
                    // 自動判定でファイルが残る場合でも、同時に行われた削除を
                    // 選択肢として記録する。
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
