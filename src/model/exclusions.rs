use super::skill_key;
use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap, io::Read, sync::Arc};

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

// Persist the original spelling, but compare names just like the sync engine.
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

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Exclusions {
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
    // First matching rule per skill, recomputed from local copies. Never persist
    // a derived match as a manual exclusion or share it with another computer.
    #[serde(skip)]
    pub body_hits: Arc<BTreeMap<String, usize>>,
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
        self.manual.is_empty() && self.rules.is_empty()
    }

    pub fn has_body_rules(&self) -> bool {
        self.rules.iter().any(Rule::uses_body)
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
    pub fn rule_for(&self, key: &str) -> Option<usize> {
        self.name_match(key).or_else(|| {
            self.body_hits
                .get(key)
                .copied()
                .filter(|&i| i < self.rules.len())
        })
    }

    pub fn name_match(&self, key: &str) -> Option<usize> {
        self.rules.iter().position(|rule| rule.matches_name(key))
    }

    // Search the entire document, including long lines. Retain enough input
    // across reads for UTF-8 character boundaries and decomposed spellings.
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
        let overlap = 4 * longest + 8;
        let mut buf = vec![0; 32 * 1024 + overlap];
        let mut kept = 0;
        loop {
            let n = input.read(&mut buf[kept..])?;
            let end = kept + n;
            let bytes = &buf[..end];
            // 末尾の未完成の文字は次の読み込みに回す。途中で代替文字に変換すると、
            // 正しい UTF-8 の本文が代替文字を含むルールに一致してしまう。
            let chunk = match str::from_utf8(bytes) {
                Ok(s) => Cow::Borrowed(s),
                Err(e) if n > 0 && e.error_len().is_none() => {
                    String::from_utf8_lossy(&bytes[..e.valid_up_to()])
                }
                Err(_) => String::from_utf8_lossy(bytes),
            };
            let text = skill_key(&chunk);
            if let Some(i) = self
                .rules
                .iter()
                .position(|r| r.uses_body() && text.contains(&r.needle))
            {
                return Ok(Some(i));
            }
            if n == 0 {
                return Ok(None);
            }
            let start = end.saturating_sub(overlap);
            // 次の検索範囲も文字の先頭から始める。変換済みの文字列は元のバイト位置と対応しない。
            let start = match chunk {
                Cow::Borrowed(s) => s.floor_char_boundary(start),
                Cow::Owned(_) => start,
            };
            kept = end - start;
            buf.copy_within(start..end, 0);
        }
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

    // The editor can allow a match before its new body rule has been scanned.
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
            // Restoring a rule must not leave a permanent manual exclusion.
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
