use crate::i18n::msg;
use crate::model::exclusions::RuleMatch;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;
use unicode_normalization::UnicodeNormalization;

use crate::model::{Blob, Catalog, Exclusions, Ledger, Tree, skill_key, skill_range, valid_hash};

pub mod management;

pub const MAX_SIZE: u64 = 512 << 20;

#[cfg(test)]
thread_local! {
    pub(crate) static BODY_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static CAPTURE_MISSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn save_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().unwrap())?;
    {
        let mut writer = io::BufWriter::new(&mut file);
        serde_json::to_writer(&mut writer, value)?;
        writer.flush()?;
    }
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

// 隠しディレクトリには .system、.trash や各ツールのキャッシュも含まれる。
// Claude の予約名はスキル名だけに適用し、配下のファイル名には適用しない。
fn reserved(name: &str, top_level: bool) -> bool {
    if name.starts_with('.') {
        return !matches!(name, "." | "..");
    }
    if top_level
        && (name.eq_ignore_ascii_case("synced")
            || name
                .split(':')
                .next()
                .unwrap()
                .eq_ignore_ascii_case("anthropic-skills"))
    {
        return true;
    }
    [
        "node_modules",
        "__pycache__",
        "target",
        "__MACOSX",
        "$RECYCLE.BIN",
        "System Volume Information",
    ]
    .iter()
    .any(|dir| name.eq_ignore_ascii_case(dir))
}

pub fn excluded_path(path: &str) -> bool {
    path.split('/')
        .enumerate()
        .any(|(i, name)| reserved(name, i == 0))
}

pub fn remove_excluded<T>(files: &mut BTreeMap<String, T>) -> bool {
    let before = files.len();
    files.retain(|path, _| !excluded_path(path));
    files.len() != before
}

// ツールの管理領域は手動でも同期先に指定できないようにする。
pub fn check_root(path: &Path) -> Result<()> {
    for dir in path.ancestors() {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let under_skills = dir
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n.eq_ignore_ascii_case("skills"));
        ensure!(
            !(under_skills && reserved(name, true)
                || name.eq_ignore_ascii_case(".system")
                || name.eq_ignore_ascii_case(".trash")
                || name.eq_ignore_ascii_case(".skills-sync-trash")),
            msg("error.reserved").with(dir.display())
        );
    }
    Ok(())
}

fn ignored(name: &str, top_level: bool) -> bool {
    if reserved(name, top_level) || matches!(name, "." | "..") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with('~')
        || matches!(
            lower.as_str(),
            "thumbs.db" | "desktop.ini" | "id_rsa" | "id_ed25519"
        )
        || [
            ".tmp", ".swp", ".bak", ".pyc", ".pem", ".key", ".p12", ".pfx",
        ]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

pub fn watched_path(roots: &[PathBuf], path: &Path, excluded: &Exclusions) -> bool {
    let Some(relative) = roots.iter().find_map(|root| path.strip_prefix(root).ok()) else {
        return true;
    };
    !relative.iter().enumerate().any(|(i, name)| {
        name.to_str()
            .is_some_and(|s| ignored(s, i == 0) || i == 0 && excluded.matches(s))
    })
}

pub fn check_path(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 1024
            && (2..=32).contains(&path.split('/').count())
            && path.nfc().eq(path.chars()),
        msg("error.excluded_path").with(path)
    );
    for (i, name) in path.split('/').enumerate() {
        let base = name
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            base.strip_prefix(prefix)
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        });
        ensure!(
            !name.is_empty()
                && name.len() <= 255
                && !ignored(name, i == 0)
                && !device
                && !name.ends_with(['.', ' '])
                && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                && !name.chars().any(char::is_control),
            msg("error.invalid_name").with(path)
        );
    }
    Ok(())
}

fn linked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn has_marker(path: &Path) -> io::Result<bool> {
    Ok(metadata(&path.join("SKILL.md"))?.is_some_and(|m| m.is_file() && !linked(&m)))
}

// ペアリング前にも実行するため、候補の列挙では同期先を作成せず、
// ファイルの内容も取り込まない。
#[cfg(any(test, target_os = "macos", windows))]
pub fn discover_skills(root: &Path) -> Result<Vec<String>> {
    Ok(skill_directories(root)?
        .into_iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().nfc().collect())
        .collect())
}

fn skill_directories(root: &Path) -> Result<Vec<PathBuf>> {
    directories(root, &[], None)
}

// 通知のキーは正規化済み。ディスクや台帳に残る元の表記も同じ規則で比較する。
pub fn selected_skill(only: Option<&BTreeSet<String>>, path: &str) -> bool {
    only.is_none_or(|keys| {
        let name = path.split('/').next().unwrap();
        if name.is_ascii() && !name.bytes().any(|b| b.is_ascii_uppercase()) {
            keys.contains(name)
        } else {
            keys.contains(&skill_key(name))
        }
    })
}

// SKILL.md が消えている間も同期が追跡するファイルだけは検査する。
fn directories(
    root: &Path,
    previous: &[&Tree],
    only: Option<&BTreeSet<String>>,
) -> Result<Vec<PathBuf>> {
    check_root(root)?;
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    let root = root.canonicalize()?;
    check_root(&root)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if ignored(&name, true) || !selected_skill(only, &name) {
            continue;
        }
        let path = entry.path();
        if metadata(&path)?.is_some_and(|m| m.is_dir() && !linked(&m))
            && (has_marker(&path)?
                || previous.iter().any(|tree| {
                    tree.range(skill_range(&name.nfc().collect::<String>()))
                        .next()
                        .is_some()
                }))
        {
            names.push(path);
        }
    }
    Ok(names)
}

pub fn marker_name(path: &str) -> Option<&str> {
    let (skill, file) = path.split_once('/')?;
    (file == "SKILL.md").then_some(skill)
}

// 本文検査が先頭から末尾まで読んだ場合に限り、取り込みにも同じハッシュを使う。
struct BodyReader {
    file: File,
    hasher: Option<blake3::Hasher>,
    eof: bool,
}

impl Read for BodyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        if let Some(hasher) = &mut self.hasher {
            hasher.update(&buf[..n]);
            self.eof = n == 0 && !buf.is_empty();
        }
        Ok(n)
    }
}

impl io::Seek for BodyReader {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        // 複数回の検査にまたがるバイト列を一つの本文として扱わない。
        self.hasher = None;
        self.file.seek(pos)
    }
}

#[derive(Clone, Copy)]
struct FileCheck {
    modified: SystemTime,
    len: u64,
    hit: Option<RuleMatch>,
    hash: Option<blake3::Hash>,
}

type FileChecks = BTreeMap<PathBuf, FileCheck>;

// 本文は残さず、同じルールで再走査するときだけファイルごとの判定を再利用する。
#[derive(Default)]
pub struct BodyCache(FileChecks);

impl BodyCache {
    fn check_skill(
        &self,
        dir: &Path,
        rules: &Exclusions,
        previous: &[&Tree],
        next: &mut FileChecks,
        local_files: &mut BTreeSet<String>,
        hash_files: bool,
    ) -> Result<Option<RuleMatch>> {
        let name: String = dir.file_name().unwrap().to_string_lossy().nfc().collect();
        let tracked_only = !has_marker(dir)?;
        let mut pending = vec![(dir.to_owned(), name)];
        let mut matched = None;
        while let Some((folder, prefix)) = pending.pop() {
            ensure!(
                !linked(&folder.symlink_metadata()?),
                msg("error.link_changed")
            );
            for entry in fs::read_dir(folder)? {
                let entry = entry?;
                let name: String = entry.file_name().to_string_lossy().nfc().collect();
                if ignored(&name, false) {
                    continue;
                }
                let relative = format!("{prefix}/{name}");
                if !rules.exclude_invisible && marker_name(&relative).is_none() {
                    continue;
                }
                let path = entry.path();
                let meta = path.symlink_metadata()?;
                if linked(&meta) {
                    continue;
                }
                if tracked_only
                    && !previous.iter().any(|tree| {
                        if meta.is_dir() {
                            tree.range(skill_range(&relative)).next().is_some()
                        } else {
                            tree.contains_key(&relative)
                        }
                    })
                {
                    continue;
                }
                if meta.is_dir() {
                    pending.push((path, relative));
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }
                let modified = meta.modified()?;
                let len = meta.len();
                let check = match self.0.get(&path) {
                    Some(check) if check.modified == modified && check.len == len => *check,
                    _ => {
                        ensure!(len <= MAX_SIZE, msg("error.file_limit"));
                        #[cfg(test)]
                        BODY_CHECKS.set(BODY_CHECKS.get() + 1);
                        let mut input = BodyReader {
                            file: File::open(&path)?,
                            hasher: hash_files.then(blake3::Hasher::new),
                            eof: false,
                        };
                        let hit = rules
                            .file_match(&relative, &mut input)
                            .with_context(|| msg("error.check_root").with(path.display()))?;
                        let hash = if let Some(hasher) = input.hasher
                            && input.eof
                            && hit.is_none()
                        {
                            ensure!(
                                hasher.count() == len,
                                msg("error.saving").with(path.display())
                            );
                            Some(hasher.finalize())
                        } else {
                            None
                        };
                        FileCheck {
                            modified,
                            len,
                            hit,
                            hash,
                        }
                    }
                };
                local_files.insert(relative);
                let hit = check.hit;
                next.insert(path, check);
                if hit == Some(RuleMatch::Invisible) {
                    return Ok(hit);
                }
                matched = matched.or(hit);
            }
        }
        Ok(matched)
    }

    pub fn resolve_rules(
        &mut self,
        roots: &[PathBuf],
        excluded: &mut Exclusions,
        prior: Option<(&Ledger, &Path)>,
    ) -> Result<()> {
        self.resolve_rules_for(roots, excluded, prior, None)
    }

    pub fn resolve_rules_for(
        &mut self,
        roots: &[PathBuf],
        excluded: &mut Exclusions,
        prior: Option<(&Ledger, &Path)>,
        only: Option<&BTreeSet<String>>,
    ) -> Result<()> {
        if let Some(keys) = only {
            if keys.iter().any(|key| excluded.body_hits.contains_key(key)) {
                std::sync::Arc::make_mut(&mut excluded.body_hits)
                    .retain(|key, _| !keys.contains(key));
            }
        } else {
            excluded.body_hits = Default::default();
        }
        if !excluded.has_body_rules() {
            return Ok(());
        }
        let mut hits = BTreeMap::new();
        let mut local_skills = BTreeSet::new();
        let mut local_files = BTreeSet::new();
        let mut next = BTreeMap::new();
        for root in roots {
            let previous: Vec<&Tree> = prior
                .into_iter()
                .flat_map(|(ledger, _)| {
                    [
                        ledger.observed.get(root),
                        ledger.suspended_observed.get(root),
                    ]
                })
                .flatten()
                .map(AsRef::as_ref)
                .collect();
            for dir in directories(root, &previous, only)? {
                let key = skill_key(&dir.file_name().unwrap().to_string_lossy());
                if hits.get(&key) == Some(&RuleMatch::Invisible)
                    || (prior.is_some() && excluded.manually_excludes(&key))
                    || excluded.name_match(&key).is_some()
                {
                    continue;
                }
                local_skills.insert(key.clone());
                if let Some(hit) = self.check_skill(
                    &dir,
                    excluded,
                    &previous,
                    &mut next,
                    &mut local_files,
                    prior.is_some(),
                )? {
                    hits.insert(key, hit);
                }
            }
        }
        // 空の同期先に切り替えた場合も、保存済みの版を復元する前に本文ルールを適用する。
        if let Some((ledger, objects)) = prior {
            // ローカル削除で本文を退避した場合、台帳の旧版は削除時の本文と異なる。
            // 実体が戻ったら再びその本文で判定する。ルール番号は並べ替えで変わり得る。
            for (key, rule) in ledger.removed_by_rule.iter() {
                if only.is_some_and(|keys| !keys.contains(key))
                    || local_skills.contains(key)
                    || excluded.is_exception(key)
                {
                    continue;
                }
                let hit = match rule {
                    RuleMatch::Invisible => {
                        excluded.exclude_invisible.then_some(RuleMatch::Invisible)
                    }
                    RuleMatch::Keyword(rule) => excluded
                        .rules()
                        .iter()
                        .position(|r| r == rule)
                        .map(RuleMatch::Keyword),
                };
                if let Some(hit) = hit {
                    hits.insert(key.clone(), hit);
                }
            }
            for (path, version) in ledger.catalog.iter().chain(ledger.suspended.iter()) {
                let (Some((name, _)), Some(blob)) = (path.split_once('/'), &version.value) else {
                    continue;
                };
                if !selected_skill(only, name) {
                    continue;
                }
                let key = skill_key(name);
                // SKILL.md だけが手元にあり、補助ファイルを台帳から戻す場合も検査する。
                if (!excluded.exclude_invisible && marker_name(path).is_none())
                    || local_files.contains(path)
                    || hits.contains_key(&key)
                    || excluded.contains_key(&key)
                {
                    continue;
                }
                ensure!(valid_hash(&blob.hash), msg("error.invalid_file"));
                if let Some(index) =
                    excluded.file_match(path, File::open(objects.join(&blob.hash))?)?
                {
                    hits.insert(key, index);
                }
            }
        }
        if only.is_some() {
            // 本文検査後の変更検出に使うため、対象スキルの古い検査結果は消す。
            self.0.retain(|path, _| {
                !roots.iter().any(|root| {
                    path.strip_prefix(root)
                        .ok()
                        .and_then(|relative| relative.iter().next())
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| selected_skill(only, name))
                })
            });
            self.0.extend(next);
            if !hits.is_empty() {
                std::sync::Arc::make_mut(&mut excluded.body_hits).extend(hits);
            }
        } else {
            self.0 = next;
            excluded.body_hits = hits.into();
        }
        Ok(())
    }
}

// 台帳のキーは NFC で統一し、実際の名前と違う部分だけを同期先ごとに記録する。
pub struct LocalPaths {
    root: PathBuf,
    spellings: BTreeMap<String, String>,
}

impl LocalPaths {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            spellings: BTreeMap::new(),
        }
    }

    // 走査後に作られたジャンクションを含め、同期先の配下のリンクはたどらない。
    fn destination(&self, relative: &str) -> Result<PathBuf> {
        check_path(relative)?;
        ensure!(
            self.root.canonicalize()? == self.root,
            msg("error.changed_root")
        );
        let mut dest = self.root.clone();
        let mut end = 0;
        for part in relative.split('/') {
            end += part.len();
            let actual = self.spellings.get(&relative[..end]);
            dest.push(actual.map_or(part, String::as_str));
            if let Some(meta) = metadata(&dest)? {
                ensure!(!linked(&meta), msg("error.link_write").with(relative));
            }
            end += 1;
        }
        Ok(dest)
    }
}

#[test]
fn destination_uses_recorded_components_even_on_normalization_insensitive_volumes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut paths = LocalPaths::new(&root);
    paths.spellings.insert("café".into(), "cafe\u{301}".into());
    paths
        .spellings
        .insert("café/résumé".into(), "re\u{301}sume\u{301}".into());
    assert_eq!(
        paths.destination("café/résumé/new.md").unwrap(),
        root.join("cafe\u{301}/re\u{301}sume\u{301}/new.md")
    );
}

#[cfg(unix)]
fn executable(meta: &Metadata, _: Option<&Blob>) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &Metadata, previous: Option<&Blob>) -> bool {
    previous.is_some_and(|v| v.executable)
}

fn digest(reader: impl Read) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    let n = io::copy(&mut reader.take(MAX_SIZE + 1), &mut hasher)?;
    #[cfg(test)]
    capture_tests::DIGEST_BYTES.set(capture_tests::DIGEST_BYTES.get() + n);
    ensure!(n <= MAX_SIZE, msg("error.file_limit"));
    Ok(hasher.finalize().to_hex().to_string())
}

pub fn verify_object(objects: &Path, blob: &Blob) -> Result<()> {
    ensure!(
        crate::model::valid_hash(&blob.hash),
        msg("error.invalid_file")
    );
    let path = objects.join(&blob.hash);
    let meta = path.symlink_metadata()?;
    ensure!(
        !linked(&meta)
            && meta.is_file()
            && meta.len() == blob.size
            && digest(File::open(path)?)? == blob.hash,
        msg("error.verification")
    );
    Ok(())
}

pub fn seal(file: NamedTempFile, objects: &Path, blob: &Blob, hash: &str) -> Result<File> {
    ensure!(
        file.as_file().metadata()?.len() == blob.size && hash == blob.hash,
        msg("error.verification")
    );
    file.as_file().sync_data()?;
    Ok(file.persist(objects.join(&blob.hash))?)
}

#[derive(Default)]
pub struct Scanner {
    pub activity: std::sync::Arc<crate::activity::Activity>,
    pub excluded: Exclusions,
    pub bodies: BodyCache,
    cache: BTreeMap<PathBuf, (SystemTime, Blob)>,
    line_endings: BTreeSet<(Blob, Blob)>,
    skipped_by_root: BTreeMap<PathBuf, BTreeSet<String>>,
}

pub struct Scan {
    pub paths: LocalPaths,
    pub files: std::sync::Arc<Tree>,
    pub modified: BTreeMap<String, u64>,
    pub skipped: BTreeSet<String>,
}

impl Scanner {
    pub fn prune(&mut self, maximum: usize) {
        if self.cache.len().max(self.line_endings.len()) > maximum.saturating_mul(2).max(256) {
            self.invalidate();
        }
    }

    pub fn invalidate(&mut self) {
        self.cache.clear();
        self.line_endings.clear();
        self.bodies.0.clear();
    }

    pub fn invalidate_path(&mut self, path: &Path) {
        self.cache.remove(path);
        self.bodies.0.remove(path);
    }

    pub fn invalidate_skills(&mut self, roots: &[PathBuf], keys: &BTreeSet<String>) {
        // 表記やコピーの有無が変わった場合も、選択したスキルの古い判定を残さない。
        let keep = |path: &Path| {
            roots
                .iter()
                .find_map(|root| path.strip_prefix(root).ok()?.iter().next())
                .is_some_and(|name| !keys.contains(&skill_key(&name.to_string_lossy())))
        };
        self.cache.retain(|path, _| keep(path));
        self.bodies.0.retain(|path, _| keep(path));
        // 改行の比較はパスに依存しないため、内容が同じなら再利用できる。
    }

    // 改行コードだけが異なるファイルはスキャン後もそのまま残る。
    // 一致を確認した組み合わせを内容ごとに記録し、次回の比較を省く。
    pub fn matches_target(
        &mut self,
        objects: &Path,
        digests: &mut crate::model::text::Digests,
        local: Option<&Blob>,
        target: Option<&Blob>,
    ) -> bool {
        if local == target {
            return true;
        }
        let (Some(a), Some(b)) = (local, target) else {
            return false;
        };
        // 同じ LF 版でもパスごとに異なる改行の版と対応することがある。
        let pair = (a.clone(), b.clone());
        if self.line_endings.contains(&pair) {
            return true;
        }
        if !digests.equivalent(objects, local, target) {
            return false;
        }
        self.line_endings.insert(pair);
        true
    }

    #[cfg(test)]
    pub fn scan(
        &mut self,
        root: &Path,
        objects: &Path,
        catalog: &Catalog,
        previous: &Tree,
    ) -> Result<Scan> {
        self.scan_for(root, objects, catalog, previous, None)
    }

    pub fn scan_for(
        &mut self,
        root: &Path,
        objects: &Path,
        catalog: &Catalog,
        previous: &Tree,
        only: Option<&BTreeSet<String>>,
    ) -> Result<Scan> {
        ensure!(root.canonicalize()? == root, msg("error.link_changed"));
        let mut scan = Scan {
            paths: LocalPaths::new(root),
            files: Default::default(),
            modified: BTreeMap::new(),
            skipped: BTreeSet::new(),
        };
        let mut pending = vec![(root.to_owned(), String::new(), false)];
        while let Some((dir, prefix, tracked_only)) = pending.pop() {
            ensure!(!linked(&dir.symlink_metadata()?), msg("error.link_changed"));
            let mut names = BTreeSet::new();
            for item in fs::read_dir(&dir)? {
                let item = item?;
                let actual = item
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!(msg("error.filename")))?;
                let name: String = actual.nfc().collect();
                if ignored(&name, prefix.is_empty())
                    || prefix.is_empty()
                        && (!selected_skill(only, &name) || self.excluded.matches(&name))
                {
                    continue;
                }
                // 同じキーの別フォルダを一つのツリーとして取り込まない。
                ensure!(
                    names.insert(name.clone()),
                    msg("error.duplicate").with(&name)
                );
                if actual != name {
                    let key = if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}/{name}")
                    };
                    scan.paths.spellings.insert(key, actual);
                }
                let path = item.path();
                let meta = path.symlink_metadata()?;
                if prefix.is_empty() {
                    if linked(&meta) || !meta.is_dir() {
                        scan.skipped.insert(name.to_lowercase());
                        continue;
                    }
                    let marker = format!("{name}/SKILL.md");
                    // SKILL.md が消えても、前回記録した補助ファイルの変更は追跡する。
                    let missing_marker = !has_marker(&path)?;
                    if missing_marker && previous.range(skill_range(&name)).next().is_none() {
                        // 同時編集で SKILL.md が復活しても、空の追跡済みフォルダにだけ書き戻す。
                        if catalog.contains_key(&marker) && fs::read_dir(&path)?.next().is_none() {
                            continue;
                        }
                        scan.skipped.insert(name.to_lowercase());
                        continue;
                    }
                    check_path(&marker)?;
                    pending.push((path, name, missing_marker));
                    continue;
                }
                let relative = format!("{prefix}/{name}");
                // SKILL.md がない間は、別用途で追加されたファイルを取り込まない。
                if tracked_only {
                    let tracked = if meta.is_dir() {
                        previous.range(skill_range(&relative)).next().is_some()
                    } else {
                        previous.contains_key(&relative)
                    };
                    if !tracked {
                        continue;
                    }
                }
                check_path(&relative)?;
                ensure!(!linked(&meta), msg("error.check_link").with(relative));
                if meta.is_dir() {
                    pending.push((path, relative, tracked_only));
                    continue;
                }
                ensure!(
                    meta.is_file() && meta.len() <= MAX_SIZE,
                    msg("error.unsupported_file").with(relative)
                );
                let checked_hash = if (self.excluded.exclude_invisible
                    || marker_name(&relative).is_some())
                    && self
                        .excluded
                        .checks_body(relative.split('/').next().unwrap())
                {
                    // ルール判定後に追加・変更された本文は配信せず、次のスキャンで再判定する。
                    let modified = meta.modified()?;
                    self.bodies
                        .0
                        .get_mut(&path)
                        .filter(|check| {
                            check.modified == modified
                                && check.len == meta.len()
                                && check.hit.is_none()
                        })
                        .with_context(|| msg("error.saving").with(path.display()))?
                        .hash
                        .take()
                } else {
                    None
                };
                let previous = catalog.get(&relative).and_then(|v| v.value.as_ref());
                let blob = self
                    .capture(&path, &meta, objects, previous, checked_hash)
                    .inspect_err(|_| {
                        // 同じ日時・サイズでも検査後の差し替えがあり得る。
                        self.invalidate_path(&path);
                    })?;
                if let Ok(time) = meta.modified()?.duration_since(SystemTime::UNIX_EPOCH) {
                    scan.modified.insert(relative.clone(), time.as_secs());
                }
                ensure!(
                    std::sync::Arc::make_mut(&mut scan.files)
                        .insert(relative.clone(), blob)
                        .is_none(),
                    msg("error.duplicate").with(relative)
                );
            }
        }
        if let Some(keys) = only
            && let Some(previous) = self.skipped_by_root.get(root)
        {
            scan.skipped
                .extend(previous.iter().filter(|key| !keys.contains(*key)).cloned());
        }
        self.skipped_by_root
            .insert(root.to_owned(), scan.skipped.clone());
        Ok(scan)
    }

    fn capture(
        &mut self,
        path: &Path,
        meta: &Metadata,
        objects: &Path,
        old: Option<&Blob>,
        checked_hash: Option<blake3::Hash>,
    ) -> Result<Blob> {
        let modified = meta.modified()?;
        let executable = executable(meta, old);
        if checked_hash.is_none()
            && let Some((time, blob)) = self.cache.get(path)
            && *time == modified
            && blob.size == meta.len()
            && blob.executable == executable
            && objects.join(&blob.hash).try_exists()?
        {
            return Ok(blob.clone());
        }
        let hash = match checked_hash {
            Some(hash) => hash.to_hex().to_string(),
            None => digest(File::open(path)?)?,
        };
        let blob = Blob {
            hash,
            size: meta.len(),
            executable,
        };
        if !objects.join(&blob.hash).try_exists()? {
            let _copy = self.activity.begin();
            let mut temp = NamedTempFile::new_in(objects)?;
            io::copy(&mut File::open(path)?.take(MAX_SIZE + 1), &mut temp)?;
            let copied = digest(temp.reopen()?)?;
            drop(seal(temp, objects, &blob, &copied)?);
        } else if checked_hash.is_some() {
            // 既存のオブジェクトは一時ファイルを作らず、元の本文で変更を検出する。
            ensure!(
                digest(File::open(path)?)? == blob.hash,
                msg("error.saving").with(path.display())
            );
        }
        let after = path.symlink_metadata()?;
        ensure!(
            !linked(&after) && after.len() == meta.len() && after.modified()? == modified,
            msg("error.saving").with(path.display())
        );
        #[cfg(test)]
        CAPTURE_MISSES.set(CAPTURE_MISSES.get() + 1);
        self.cache.insert(path.into(), (modified, blob.clone()));
        Ok(blob)
    }
}

fn verify(path: &Path, expected: Option<&Blob>) -> Result<()> {
    match (metadata(path)?, expected) {
        (None, None) => Ok(()),
        (Some(m), Some(blob))
            if !linked(&m)
                && m.is_file()
                && executable(&m, Some(blob)) == blob.executable
                && digest(File::open(path)?)? == blob.hash =>
        {
            Ok(())
        }
        _ => bail!(msg("error.concurrent").with(path.display())),
    }
}

fn remove_tracked_file(paths: &LocalPaths, relative: &str, expected: &Blob) -> Result<()> {
    let path = paths.destination(relative)?;
    verify(&path, Some(expected))?;
    fs::remove_file(&path)?;
    for dir in path.ancestors().skip(1).take_while(|d| *d != paths.root) {
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
    Ok(())
}

// フォルダをファイルに置き換える場合だけ、スキャンで除外した項目も含めて調べる。
// 管理外のファイル、リンク、空のサブフォルダがあれば、何も削除せずに止める。
fn replacement_files(
    paths: &LocalPaths,
    relative: &str,
    observed: &Tree,
    catalog: &Catalog,
) -> Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    let mut pending = vec![relative.to_owned()];
    while let Some(dir) = pending.pop() {
        let path = paths.destination(&dir)?;
        let mut entries = fs::read_dir(&path)?.peekable();
        ensure!(
            entries.peek().is_some(),
            msg("error.concurrent").with(path.display())
        );
        for entry in entries {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!(msg("error.filename")))?;
            let child = format!("{dir}/{}", name.nfc().collect::<String>());
            let meta = entry.path().symlink_metadata()?;
            if meta.is_dir()
                && !linked(&meta)
                && observed.range(skill_range(&child)).next().is_some()
            {
                pending.push(child);
                continue;
            }
            let expected = observed
                .get(&child)
                .filter(|_| catalog.get(&child).is_some_and(|v| v.value.is_none()))
                .with_context(|| msg("error.concurrent").with(entry.path().display()))?;
            verify(&entry.path(), Some(expected))?;
            ensure!(
                files.insert(child.clone()),
                msg("error.duplicate").with(child)
            );
        }
    }
    ensure!(
        files.len() == observed.range(skill_range(relative)).count(),
        msg("error.concurrent").with(relative)
    );
    Ok(files)
}

pub fn install(
    paths: &LocalPaths,
    objects: &Path,
    relative: &str,
    observed: &mut Tree,
    catalog: &Catalog,
) -> Result<usize> {
    let after = catalog
        .get(relative)
        .context(msg("error.invalid_file"))?
        .value
        .as_ref();
    let Some(blob) = after else {
        if let Some(before) = observed.get(relative) {
            remove_tracked_file(paths, relative, before)?;
            observed.remove(relative);
            return Ok(1);
        }
        return Ok(0);
    };
    let path = paths.destination(relative)?;
    let parent = path.parent().context(msg("error.no_destination"))?;
    fs::create_dir_all(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    let mut source = File::open(objects.join(&blob.hash))?;
    let n = io::copy(&mut source, &mut temp)?;
    temp.flush()?;
    ensure!(
        n == blob.size && digest(File::open(temp.path())?)? == blob.hash,
        msg("error.corrupt").with(relative)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if blob.executable { 0o700 } else { 0o600 };
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
    }
    temp.as_file().sync_data()?;
    // 新しい内容を検証してから、書き込みを妨げる子ファイルだけを先に削除する。
    let mut changed = 1;
    if !observed.contains_key(relative) && observed.range(skill_range(relative)).next().is_some() {
        let children = replacement_files(paths, relative, observed, catalog)?;
        for child in children {
            remove_tracked_file(paths, &child, &observed[&child])?;
            observed.remove(&child);
            changed += 1;
        }
    } else if !observed.contains_key(relative)
        && metadata(&path)?.is_some_and(|m| m.is_file() && !linked(&m))
    {
        // 大文字と小文字を区別しない保存先では、新しい表記でも旧ファイルが見える。
        // 実際の名前が削除予定の旧名と一致する場合だけ、先にそのファイルを外す。
        let actual = path.canonicalize()?;
        let old: String = actual
            .strip_prefix(&paths.root)?
            .to_str()
            .context(msg("error.filename"))?
            .replace(std::path::MAIN_SEPARATOR, "/")
            .nfc()
            .collect();
        if old.to_lowercase() == relative.to_lowercase()
            && catalog.get(&old).is_some_and(|v| v.value.is_none())
            && let Some(expected) = observed.get(&old)
        {
            remove_tracked_file(paths, &old, expected)?;
            observed.remove(&old);
            changed += 1;
        }
    }
    let before = observed.get(relative);
    verify(&paths.destination(relative)?, before)?;
    if before.is_none() {
        temp.persist_noclobber(path)?;
    } else {
        temp.persist(path)?;
    }
    observed.insert(relative.to_owned(), blob.clone());
    Ok(changed)
}

#[cfg(test)]
pub(crate) fn digest_bytes() -> u64 {
    capture_tests::DIGEST_BYTES.get()
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    // 本文検査とコピーとは別に、digest が読み直したバイト数を記録する。
    thread_local! {
        pub(super) static DIGEST_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    fn inspect(scanner: &mut Scanner, root: &Path, objects: &Path) -> Result<()> {
        scanner.bodies.resolve_rules(
            &[root.to_owned()],
            &mut scanner.excluded,
            Some((&Ledger::default(), objects)),
        )
    }

    #[test]
    fn new_text_only_needs_the_temporary_file_digest() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?.join("root");
        let objects = temp.path().join("objects");
        let skill = root.join("example");
        fs::create_dir_all(&skill)?;
        fs::create_dir(&objects)?;
        fs::write(skill.join("SKILL.md"), "")?;
        let text = skill.join("text");
        const SIZE: u64 = 8 << 20;
        let mut file = File::create(&text)?;
        io::copy(&mut io::repeat(b'a').take(SIZE), &mut file)?;
        drop(file);

        let mut scanner = Scanner::default();
        DIGEST_BYTES.set(0);
        inspect(&mut scanner, &root, &objects)?;
        let first = scanner.scan(&root, &objects, &Catalog::new(), &Tree::new())?;
        assert_eq!(DIGEST_BYTES.get(), SIZE);
        assert!(scanner.activity.take_active());
        let blob = &first.files["example/text"];
        assert_eq!(blob.size, SIZE);
        verify_object(&objects, blob)?;

        fs::copy(text, skill.join("alias"))?;
        inspect(&mut scanner, &root, &objects)?;
        let second = scanner.scan(&root, &objects, &Catalog::new(), &first.files)?;
        assert_eq!(&second.files["example/alias"], blob);
        assert!(!scanner.activity.take_active());

        // NUL で検査を打ち切った場合は、元と一時ファイルの両方を検証する。
        File::create(skill.join("binary"))?.set_len(SIZE)?;
        DIGEST_BYTES.set(0);
        inspect(&mut scanner, &root, &objects)?;
        let third = scanner.scan(&root, &objects, &Catalog::new(), &second.files)?;
        assert_eq!(DIGEST_BYTES.get(), 2 * SIZE);
        verify_object(&objects, &third.files["example/binary"])?;
        Ok(())
    }

    #[test]
    fn reject_same_stamp_edit_after_body_check_even_when_object_exists() -> Result<()> {
        for existing in [false, true] {
            let temp = tempfile::tempdir()?;
            let root = temp.path().canonicalize()?.join("root");
            let objects = temp.path().join("objects");
            let marker = root.join("example/SKILL.md");
            fs::create_dir_all(marker.parent().unwrap())?;
            fs::create_dir(&objects)?;
            fs::write(&marker, "clean")?;
            if existing {
                fs::write(objects.join(digest(&b"clean"[..])?), "clean")?;
            }
            let mut scanner = Scanner::default();
            inspect(&mut scanner, &root, &objects)?;
            let modified = marker.metadata()?.modified()?;
            fs::write(&marker, "a\u{200b}b")?;
            File::options()
                .write(true)
                .open(&marker)?
                .set_modified(modified)?;
            assert!(
                scanner
                    .scan(&root, &objects, &Catalog::new(), &Tree::new())
                    .is_err()
            );
            assert_eq!(fs::read_dir(&objects)?.count(), usize::from(existing));
            inspect(&mut scanner, &root, &objects)?;
            assert!(scanner.excluded.matches("example"));
        }
        Ok(())
    }
}
