mod invisible;

use super::skill_key;
use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, Read},
    sync::Arc,
};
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

    // 一致結果はルール番号を指す。名前ルールの削除で番号がずれることもある。
    #[cfg(any(test, target_os = "macos", windows))]
    pub(crate) fn body_rules(&self) -> impl Iterator<Item = (usize, &Rule)> {
        self.rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.uses_body())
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
        input: impl Read + std::io::Seek,
    ) -> Result<Option<RuleMatch>> {
        if self.exclude_invisible && invisible::in_name(path) {
            return Ok(Some(RuleMatch::Invisible));
        }
        let input = input.take(crate::storage::MAX_SIZE + 1);
        let marker = crate::storage::marker_name(path).is_some();
        if !marker || !self.rules.iter().any(Rule::uses_body) {
            return Ok(
                (self.exclude_invisible && invisible::in_file(input, marker)?)
                    .then_some(RuleMatch::Invisible),
            );
        }
        if !self.exclude_invisible {
            return Ok(self.body_match(input)?.map(RuleMatch::Keyword));
        }
        let mut body = BodyReader::new(input, true);
        let hit = self.search(&mut body)?;
        // 本文の一致が先に確定しても、末尾まで調べて不可視文字を優先する。
        if body.has_invisible()? {
            return Ok(Some(RuleMatch::Invisible));
        }
        Ok(hit.map(RuleMatch::Keyword))
    }

    pub fn body_match(&self, input: impl Read) -> Result<Option<usize>> {
        self.search(&mut BodyReader::new(input, false))
    }

    fn search(&self, body: &mut BodyReader<impl Read>) -> Result<Option<usize>> {
        let Some(longest) = self
            .rules
            .iter()
            .filter(|r| r.uses_body())
            .map(|r| r.needle.len())
            .max()
        else {
            return Ok(None);
        };
        let mut error = None;
        let mut lower = String::new();
        let mut pos = 0;
        let chars = std::iter::from_fn(|| {
            loop {
                if let Some(ch) = lower[pos..].chars().next() {
                    pos += ch.len_utf8();
                    return Some(ch);
                }
                let text = body.next_chunk().map_err(|e| error = Some(e)).ok()??;
                if text.is_ascii() {
                    lower.clear();
                    lower.push_str(&text);
                    lower.make_ascii_lowercase();
                } else {
                    lower = text.to_lowercase();
                }
                pos = 0;
            }
        });
        let find = |text: &str| {
            self.rules
                .iter()
                .position(|r| r.uses_body() && text.contains(&r.needle))
        };
        // 読み込みをまたいで NFC に変換し、後続の結合文字で変わらない文字だけを検索する。
        // 検索窓は読み込みより小さくし、手前で一致したら次の読み込みを待たずに返す。
        let mut window = String::with_capacity(CHUNK / 2 + 3);
        let matched = chars.fuse().nfc().find_map(|ch| {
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

const CHUNK: usize = 32 * 1024;

// キーワード検索と不可視文字検査が同じ UTF-8 の区切りを使う。
struct BodyReader<R> {
    input: R,
    buf: Vec<u8>,
    tail: std::ops::Range<usize>,
    check_invisible: bool,
    first: bool,
    found: bool,
    done: bool,
}

impl<R: Read> BodyReader<R> {
    fn new(input: R, check_invisible: bool) -> Self {
        Self {
            input,
            buf: Vec::new(),
            tail: 0..0,
            check_invisible,
            first: true,
            found: false,
            done: false,
        }
    }

    fn next_chunk(&mut self) -> io::Result<Option<std::borrow::Cow<'_, str>>> {
        if self.done {
            return Ok(None);
        }
        self.buf.resize(CHUNK, 0);
        let kept = self.tail.len();
        self.buf.copy_within(self.tail.clone(), 0);
        let n = self.input.read(&mut self.buf[kept..])?;
        self.done = n == 0;
        let bytes = &self.buf[..kept + n];
        if bytes.is_empty() {
            return Ok(None);
        }
        // 不正なバイトが途中にあっても、末尾の未完成の UTF-8 だけは次に回す。
        let cut = if n > 0
            && let Some(i) = bytes.iter().rposition(|b| !matches!(b, 0x80..=0xbf))
            && str::from_utf8(&bytes[i..]).is_err_and(|e| e.error_len().is_none())
        {
            i
        } else {
            bytes.len()
        };
        self.tail = cut..bytes.len();
        let text = String::from_utf8_lossy(&bytes[..cut]);
        if self.check_invisible {
            let check = if self.first {
                text.strip_prefix('\u{feff}').unwrap_or(&text)
            } else {
                &text
            };
            self.first &= text.is_empty();
            if !check.is_ascii() && invisible::in_name(check) {
                self.found = true;
                self.done = true;
                return Ok(None);
            }
        }
        Ok(Some(text))
    }

    fn has_invisible(&mut self) -> io::Result<bool> {
        while self.next_chunk()?.is_some() {}
        Ok(self.found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Cursor, Seek, SeekFrom};

    const MARKER: &str = "sample/SKILL.md";

    #[derive(Default)]
    struct Counted<'a> {
        input: Cursor<&'a [u8]>,
        bytes: usize,
        seeks: usize,
        max_read: usize,
        fail_at_end: bool,
    }

    impl<'a> Counted<'a> {
        fn new(data: &'a [u8]) -> Self {
            Self {
                input: Cursor::new(data),
                ..Self::default()
            }
        }
    }

    impl Read for Counted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.max_read = self.max_read.max(buf.len());
            let n = self.input.read(buf)?;
            if self.fail_at_end && n == 0 {
                return Err(io::Error::other("read failed"));
            }
            self.bytes += n;
            Ok(n)
        }
    }

    impl Seek for Counted<'_> {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.seeks += 1;
            self.input.seek(pos)
        }
    }

    #[test]
    fn marker_checks_share_one_bounded_read() {
        let data = vec![b'a'; 4 << 20];
        for exclude_invisible in [true, false] {
            for keyword in [true, false] {
                let mut rules = Exclusions {
                    exclude_invisible,
                    ..Default::default()
                };
                if keyword {
                    rules.save_rule(None, Target::Body, "absent").unwrap();
                }
                let mut input = Counted::new(&data);
                assert_eq!(rules.file_match(MARKER, &mut input).unwrap(), None);
                let expected = if exclude_invisible || keyword {
                    data.len()
                } else {
                    0
                };
                assert_eq!(input.bytes, expected);
                assert_eq!(input.seeks, 0);
                assert!(input.max_read <= 32 * 1024);
            }
        }
    }

    #[test]
    fn marker_checks_keep_combining_marks_and_invalid_utf8_across_reads() {
        let mut rules = Exclusions::default();
        rules.save_rule(None, Target::Body, "cafe").unwrap();
        rules.save_rule(None, Target::Body, "café").unwrap();
        let mut bytes = vec![b'x'; CHUNK - 4];
        bytes.extend_from_slice("CAFE\u{301}".as_bytes());
        bytes.push(0xff);
        assert_eq!(
            rules.file_match(MARKER, Cursor::new(&bytes)).unwrap(),
            Some(RuleMatch::Keyword(1))
        );
        bytes.extend_from_slice("\u{200b}".as_bytes());
        assert_eq!(
            rules.file_match(MARKER, Cursor::new(bytes)).unwrap(),
            Some(RuleMatch::Invisible)
        );
    }

    #[test]
    fn invisible_checks_continue_after_a_keyword_and_take_precedence() {
        let mut rules = Exclusions::default();
        rules.save_rule(None, Target::Body, "café").unwrap();
        rules.save_rule(None, Target::Either, "early").unwrap();
        let text = format!("\u{feff}early CAFE\u{301}{}", "a".repeat(65536));
        assert_eq!(
            rules.file_match(MARKER, Cursor::new(&text)).unwrap(),
            Some(RuleMatch::Keyword(0))
        );
        for tail in ["\u{feff}", "\u{200b}", "\u{e0061}"] {
            let mut bytes = text.as_bytes().to_vec();
            bytes.resize(3 * 32768 - 1, b'X');
            bytes.extend_from_slice(tail.as_bytes());
            let mut input = Counted::new(&bytes);
            assert_eq!(
                rules.file_match(MARKER, &mut input).unwrap(),
                Some(RuleMatch::Invisible)
            );
            assert_eq!(input.seeks, 0);
        }
        let mut input = Counted::new(text.as_bytes());
        input.fail_at_end = true;
        assert!(rules.file_match(MARKER, input).is_err());
    }
}
