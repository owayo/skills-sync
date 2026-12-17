use super::skill_key;
use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, sync::Arc};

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

// Keep the original settings array and spelling for manually excluded skills.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<String>", into = "Vec<String>")]
struct Manual(Arc<BTreeMap<String, String>>);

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

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn is_empty(&self) -> bool {
        self.manual.0.is_empty() && self.rules.is_empty()
    }

    pub fn has_body_rules(&self) -> bool {
        self.rules.iter().any(Rule::uses_body)
    }

    pub fn matches(&self, path: &str) -> bool {
        !self.is_empty() && self.contains_key(&skill_key(path.split('/').next().unwrap()))
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.manual.0.contains_key(key) || self.rule_for(key).is_some()
    }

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
            if n == 0 {
                return Ok(None);
            }
            let end = kept + n;
            let text = skill_key(&String::from_utf8_lossy(&buf[..end]));
            if let Some(i) = self
                .rules
                .iter()
                .position(|r| r.uses_body() && text.contains(&r.needle))
            {
                return Ok(Some(i));
            }
            kept = end.min(overlap);
            buf.copy_within(end - kept..end, 0);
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

    #[cfg(any(target_os = "macos", windows))]
    pub fn set(&mut self, name: &str, excluded: bool) -> bool {
        let key = skill_key(name);
        if self.rule_for(&key).is_some() || self.manual.0.contains_key(&key) == excluded {
            return false;
        }
        let names = Arc::make_mut(&mut self.manual.0);
        if excluded {
            names.insert(key, name.to_owned());
        } else {
            names.remove(&key);
        }
        true
    }
}
