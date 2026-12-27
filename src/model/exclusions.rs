mod invisible;

use super::skill_key;
use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, sync::Arc};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Either,
    Name,
    Body,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "SavedRule")]
pub struct Rule {
    pub target: Target,
    pub keyword: String,
    #[serde(skip)]
    needle: String,
}

#[derive(Deserialize)]
struct SavedRule {
    target: Target,
    keyword: String,
}

impl TryFrom<SavedRule> for Rule {
    type Error = anyhow::Error;

    fn try_from(rule: SavedRule) -> Result<Self> {
        Self::new(rule.target, &rule.keyword)
    }
}

impl Rule {
    pub fn new(target: Target, keyword: &str) -> Result<Self> {
        let keyword = keyword.trim();
        ensure!(
            !keyword.is_empty() && keyword.len() <= 1024,
            msg("rules.invalid")
        );
        Ok(Self {
            target,
            keyword: keyword.into(),
            needle: skill_key(keyword),
        })
    }

    pub fn matches_name(&self, key: &str) -> bool {
        matches!(self.target, Target::Name | Target::Either) && key.contains(&self.needle)
    }

    fn uses_body(&self) -> bool {
        matches!(self.target, Target::Body | Target::Either)
    }
}

// 元の表記を保存し、比較には同期処理と同じ規則を使う。
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<String>", into = "Vec<String>")]
struct Manual(Arc<BTreeMap<String, String>>);

impl Manual {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<Vec<String>> for Manual {
    fn from(names: Vec<String>) -> Self {
        Self(Arc::new(
            names.into_iter().map(|n| (skill_key(&n), n)).collect(),
        ))
    }
}

impl From<Manual> for Vec<String> {
    fn from(value: Manual) -> Self {
        value.0.values().cloned().collect()
    }
}

// ユーザーのルール番号と組み込みの判定を分け、編集や並べ替えの影響を受けないようにする。
// 台帳に保存するときは番号の代わりにルール自体を保持する。旧台帳の形式も読める。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleMatch<T = usize> {
    Invisible,
    #[serde(untagged)]
    Keyword(T),
}

fn enabled() -> bool {
    true
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Exclusions {
    #[serde(default = "enabled")]
    pub exclude_invisible: bool,
    #[serde(default, rename = "excluded_skills")]
    manual: Manual,
    #[serde(
        default,
        rename = "rule_exceptions",
        skip_serializing_if = "Manual::is_empty"
    )]
    exceptions: Manual,
    #[serde(
        default,
        rename = "exclusion_rules",
        skip_serializing_if = "Vec::is_empty"
    )]
    rules: Vec<Rule>,
    // スキルごとに最初に一致したルールをローカルのコピーから求め直す。
    // 判定結果を個別除外として保存したり、別の端末に送ったりしない。
    #[serde(skip)]
    pub body_hits: Arc<BTreeMap<String, RuleMatch>>,
}

impl Default for Exclusions {
    fn default() -> Self {
        Self {
            manual: Manual::default(),
            exceptions: Manual::default(),
            rules: Vec::new(),
            body_hits: Arc::default(),
            exclude_invisible: enabled(),
        }
    }
}

#[cfg(test)]
impl From<Vec<String>> for Exclusions {
    fn from(names: Vec<String>) -> Self {
        Self {
            manual: names.into(),
            ..Self::default()
        }
    }
}

impl Exclusions {
    pub fn names(&self) -> impl ExactSizeIterator<Item = &String> {
        self.manual.0.values()
    }

    #[cfg(any(test, target_os = "macos", windows))]
    pub fn exceptions(&self) -> impl ExactSizeIterator<Item = &String> {
        self.exceptions.0.values()
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn is_empty(&self) -> bool {
        self.manual.is_empty() && self.rule_count() == 0
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len() + usize::from(self.exclude_invisible)
    }

    pub fn has_body_rules(&self) -> bool {
        self.exclude_invisible || self.rules.iter().any(Rule::uses_body)
    }

    pub fn matches(&self, path: &str) -> bool {
        !self.is_empty() && self.contains_key(&skill_key(path.split('/').next().unwrap()))
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.manually_excludes(key) || (!self.is_exception(key) && self.rule_for(key).is_some())
    }

    pub fn manually_excludes(&self, key: &str) -> bool {
        self.manual.0.contains_key(key)
    }

    pub fn is_exception(&self, key: &str) -> bool {
        self.exceptions.0.contains_key(key)
    }

    pub fn checks_body(&self, name: &str) -> bool {
        self.has_body_rules()
            && (self.exceptions.is_empty() || !self.is_exception(&skill_key(name)))
    }

    // 例外で同期しているスキルでも、一致したルールを表示・編集できるようにする。
    pub fn rule_for(&self, key: &str) -> Option<RuleMatch> {
        let body = self.body_hits.get(key).copied();
        if self.exclude_invisible && (invisible::in_name(key) || body == Some(RuleMatch::Invisible))
        {
            return Some(RuleMatch::Invisible);
        }
        self.name_match(key).map(RuleMatch::Keyword).or(match body {
            Some(RuleMatch::Keyword(i)) if i < self.rules.len() => body,
            _ => None,
        })
    }

    pub fn name_match(&self, key: &str) -> Option<usize> {
        self.rules.iter().position(|rule| rule.matches_name(key))
    }

    pub(crate) fn invisible_path(&self, path: &str) -> bool {
        self.exclude_invisible && invisible::in_name(path)
    }

    pub fn file_match(
        &self,
        path: &str,
        mut input: impl Read + std::io::Seek,
    ) -> Result<Option<RuleMatch>> {
        let marker = crate::storage::marker_name(path).is_some();
        if self.exclude_invisible {
            if invisible::in_name(path)
                || invisible::in_file((&mut input).take(crate::storage::MAX_SIZE + 1), marker)?
            {
                return Ok(Some(RuleMatch::Invisible));
            }
            if !marker || !self.rules.iter().any(Rule::uses_body) {
                return Ok(None);
            }
            input.rewind()?;
        }
        if !marker {
            return Ok(None);
        }
        Ok(self
            .body_match(input.take(crate::storage::MAX_SIZE + 1))?
            .map(RuleMatch::Keyword))
    }

    pub fn body_match(&self, mut input: impl Read) -> Result<Option<usize>> {
        let Some(longest) = self
            .rules
            .iter()
            .filter(|r| r.uses_body())
            .map(|r| r.needle.len())
            .max()
        else {
            return Ok(None);
        };
        const CHUNK: usize = 32 * 1024;
        let mut buf = vec![0; CHUNK];
        let mut kept = 0;
        let mut error = None;
        let chunks = std::iter::from_fn(|| {
            let n = input
                .read(&mut buf[kept..])
                .map_err(|e| error = Some(e))
                .ok()?;
            let end = kept + n;
            if end == 0 {
                return None;
            }
            // 不正なバイトが途中にあっても、末尾の未完成の UTF-8 だけは次に回す。
            let bytes = &buf[..end];
            let cut = if n > 0
                && let Some(i) = bytes.iter().rposition(|b| !matches!(b, 0x80..=0xbf))
                && str::from_utf8(&bytes[i..]).is_err_and(|e| e.error_len().is_none())
            {
                i
            } else {
                end
            };
            let chars = String::from_utf8_lossy(&bytes[..cut])
                .to_lowercase()
                .chars()
                .collect::<Vec<_>>();
            kept = end - cut;
            buf.copy_within(cut..end, 0);
            Some(chars)
        });
        let find = |text: &str| {
            self.rules
                .iter()
                .position(|r| r.uses_body() && text.contains(&r.needle))
        };
        // 読み込みをまたいで NFC に変換し、後続の結合文字で変わらない文字だけを検索する。
        // 検索窓は読み込みより小さくし、手前で一致したら次の読み込みを待たずに返す。
        let mut window = String::with_capacity(CHUNK / 2 + 3);
        let matched = chunks.flatten().nfc().find_map(|ch| {
            window.push(ch);
            if window.len() < CHUNK / 2 {
                return None;
            }
            let hit = find(&window);
            let start = window.floor_char_boundary(window.len().saturating_sub(longest - 1));
            window.drain(..start);
            hit
        });
        if let Some(e) = error {
            return Err(e.into());
        }
        Ok(matched.or_else(|| find(&window)))
    }

    #[cfg(any(test, target_os = "macos", windows))]
    pub fn save_rule(&mut self, index: Option<usize>, target: Target, keyword: &str) -> Result<()> {
        let new = Rule::new(target, keyword)?;
        ensure!(
            !self
                .rules
                .iter()
                .enumerate()
                .any(|(i, r)| { Some(i) != index && r.target == target && r.needle == new.needle }),
            msg("rules.duplicate")
        );
        if let Some(i) = index {
            self.rules[i] = new;
            self.body_hits = Arc::default();
        } else {
            self.rules.push(new);
        }
        Ok(())
    }

    #[cfg(any(test, target_os = "macos", windows))]
    pub fn remove_rule(&mut self, index: usize) {
        self.rules.remove(index);
        self.body_hits = Arc::default();
    }

    #[cfg(any(test, target_os = "macos", windows))]
    pub fn remove_exception(&mut self, key: &str) -> bool {
        Arc::make_mut(&mut self.exceptions.0).remove(key).is_some()
    }

    // 編集画面では、新しい本文ルールを走査する前にも例外を設定できる。
    #[cfg(any(test, target_os = "macos", windows))]
    pub fn allow_exception(&mut self, name: &str) {
        let key = skill_key(name);
        Arc::make_mut(&mut self.manual.0).remove(&key);
        Arc::make_mut(&mut self.exceptions.0).insert(key, name.to_owned());
    }

    #[cfg(any(test, target_os = "macos", windows))]
    pub fn set(&mut self, name: &str, excluded: bool) -> bool {
        let key = skill_key(name);
        if self.contains_key(&key) == excluded {
            return false;
        }
        let matched = self.rule_for(&key).is_some();
        if excluded {
            self.remove_exception(&key);
            // ルールによる除外に戻すときは、個別除外を残さない。
            if !matched {
                Arc::make_mut(&mut self.manual.0).insert(key, name.to_owned());
            }
        } else if matched {
            self.allow_exception(name);
        } else {
            Arc::make_mut(&mut self.manual.0).remove(&key);
        }
        true
    }
}
