use crate::i18n::msg;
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

use crate::model::{Blob, Catalog, Exclusions, Ledger, Tree, skill_key, valid_hash};

pub mod management;

pub const MAX_SIZE: u64 = 512 << 20;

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

// Hidden directories include .system, .trash and caches created by tools.
// Claude's reserved names only apply to the skill itself, not its resources.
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

// A managed subtree must not become a sync root through manual selection.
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

// This also runs before pairing. Never create a root or capture file contents
// just to populate the picker.
#[cfg(any(test, target_os = "macos", windows))]
pub fn discover_skills(root: &Path) -> Result<Vec<String>> {
    Ok(skill_directories(root)?
        .into_iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().nfc().collect())
        .collect())
}

fn skill_directories(root: &Path) -> Result<Vec<PathBuf>> {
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
        if ignored(&name, true) {
            continue;
        }
        let path = entry.path();
        if metadata(&path)?.is_some_and(|m| m.is_dir() && !linked(&m)) && has_marker(&path)? {
            names.push(path);
        }
    }
    Ok(names)
}

pub fn marker_name(path: &str) -> Option<&str> {
    let (skill, file) = path.split_once('/')?;
    (file == "SKILL.md").then_some(skill)
}

// An engine has a fixed set of rules. Keep only metadata and matching rule
// indices between passes, never the contents of a skill.
#[derive(Default)]
pub struct BodyCache(BTreeMap<PathBuf, (SystemTime, u64, Option<usize>)>);

impl BodyCache {
    pub fn resolve_rules(
        &mut self,
        roots: &[PathBuf],
        excluded: &mut Exclusions,
        prior: Option<(&Ledger, &Path)>,
    ) -> Result<()> {
        excluded.body_hits = Default::default();
        if !excluded.has_body_rules() {
            return Ok(());
        }
        let mut hits = BTreeMap::new();
        let mut local_skills = BTreeSet::new();
        let mut next = BTreeMap::new();
        for root in roots {
            for dir in skill_directories(root)? {
                let key = skill_key(&dir.file_name().unwrap().to_string_lossy());
                if hits.contains_key(&key) || excluded.name_match(&key).is_some() {
                    continue;
                }
                local_skills.insert(key.clone());
                let path = dir.join("SKILL.md");
                let meta = path.symlink_metadata()?;
                ensure!(
                    !linked(&meta) && meta.is_file(),
                    msg("error.saving").with(path.display())
                );
                let modified = meta.modified()?;
                let hit = match self.0.get(&path) {
                    Some((time, len, hit)) if *time == modified && *len == meta.len() => *hit,
                    _ => {
                        ensure!(meta.len() <= MAX_SIZE, msg("error.file_limit"));
                        excluded
                            .body_match(File::open(&path)?.take(MAX_SIZE + 1))
                            .with_context(|| msg("error.check_root").with(path.display()))?
                    }
                };
                next.insert(path, (modified, meta.len(), hit));
                if let Some(index) = hit {
                    hits.insert(key, index);
                }
            }
        }
        // Switching to empty roots must not install a saved version which
        // would have been excluded if its original folder were still attached.
        if let Some((ledger, objects)) = prior {
            for (path, version) in ledger.catalog.iter().chain(ledger.suspended.iter()) {
                let (Some(name), Some(blob)) = (marker_name(path), &version.value) else {
                    continue;
                };
                let key = skill_key(name);
                if local_skills.contains(&key) || excluded.contains_key(&key) {
                    continue;
                }
                ensure!(valid_hash(&blob.hash), msg("error.invalid_file"));
                if let Some(index) = excluded.body_match(File::open(objects.join(&blob.hash))?)? {
                    hits.insert(key, index);
                }
            }
        }
        self.0 = next;
        excluded.body_hits = hits.into();
        Ok(())
    }
}

// Resolve only the explicitly selected roots. Never traverse nested links,
// including a junction created after the directory was scanned.
fn destination(root: &Path, relative: &str) -> Result<PathBuf> {
    check_path(relative)?;
    ensure!(root.canonicalize()? == root, msg("error.changed_root"));
    let mut dest = root.to_path_buf();
    for part in relative.split('/') {
        dest.push(part);
        if let Some(meta) = metadata(&dest)? {
            ensure!(!linked(&meta), msg("error.link_write").with(relative));
        }
    }
    Ok(dest)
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

pub fn seal(file: NamedTempFile, objects: &Path, blob: &Blob, hash: &str) -> Result<()> {
    ensure!(
        file.as_file().metadata()?.len() == blob.size && hash == blob.hash,
        msg("error.verification")
    );
    file.as_file().sync_data()?;
    file.persist(objects.join(&blob.hash))?;
    Ok(())
}

#[derive(Default)]
pub struct Scanner {
    pub activity: std::sync::Arc<crate::activity::Activity>,
    pub excluded: Exclusions,
    pub bodies: BodyCache,
    cache: BTreeMap<PathBuf, (SystemTime, Blob)>,
    line_endings: BTreeMap<Blob, Blob>,
}

#[derive(Default)]
pub struct Scan {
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

    // An intentionally different on-disk encoding survives every scan.
    // Cache successful comparisons by immutable object identity.
    pub fn matches_target(
        &mut self,
        objects: &Path,
        local: Option<&Blob>,
        target: Option<&Blob>,
    ) -> bool {
        if local == target {
            return true;
        }
        let (Some(a), Some(b)) = (local, target) else {
            return false;
        };
        if self.line_endings.get(a) == Some(b) {
            return true;
        }
        if !crate::model::text::equivalent(objects, local, target) {
            return false;
        }
        self.line_endings.insert(a.clone(), b.clone());
        true
    }

    pub fn scan(
        &mut self,
        root: &Path,
        objects: &Path,
        catalog: &Catalog,
        previous: &Tree,
    ) -> Result<Scan> {
        ensure!(root.canonicalize()? == root, msg("error.link_changed"));
        let mut scan = Scan::default();
        let mut pending = vec![(root.to_owned(), String::new())];
        while let Some((dir, prefix)) = pending.pop() {
            for item in fs::read_dir(&dir)? {
                let item = item?;
                let name: String = item
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!(msg("error.filename")))?
                    .nfc()
                    .collect();
                if ignored(&name, prefix.is_empty())
                    || prefix.is_empty() && self.excluded.matches(&name)
                {
                    continue;
                }
                let path = item.path();
                let meta = path.symlink_metadata()?;
                if prefix.is_empty() {
                    if linked(&meta) || !meta.is_dir() {
                        scan.skipped.insert(name.to_lowercase());
                        continue;
                    }
                    let marker = format!("{name}/SKILL.md");
                    if !has_marker(&path)?
                        && !previous.contains_key(&marker)
                        && !previous.keys().any(|p| p.starts_with(&format!("{name}/")))
                    {
                        // On resume the old marker may be gone. Only an empty
                        // directory is safe to repopulate without a marker.
                        if catalog.get(&marker).is_some_and(|v| v.value.is_some())
                            && fs::read_dir(&path)?.next().is_none()
                        {
                            continue;
                        }
                        scan.skipped.insert(name.to_lowercase());
                        continue;
                    }
                    check_path(&marker)?;
                    pending.push((path, name));
                    continue;
                }
                let relative = format!("{prefix}/{name}");
                check_path(&relative)?;
                ensure!(!linked(&meta), msg("error.check_link").with(relative));
                if meta.is_dir() {
                    pending.push((path, relative));
                    continue;
                }
                ensure!(
                    meta.is_file() && meta.len() <= MAX_SIZE,
                    msg("error.unsupported_file").with(relative)
                );
                if let Some(name) = marker_name(&relative)
                    && self.excluded.checks_body(name)
                {
                    // A marker may have appeared or changed since the rule pass.
                    // Retry the scan instead of publishing an unchecked version.
                    let modified = meta.modified()?;
                    ensure!(
                        self.bodies.0.get(&path) == Some(&(modified, meta.len(), None)),
                        msg("error.saving").with(path.display())
                    );
                }
                let previous = catalog.get(&relative).and_then(|v| v.value.as_ref());
                let blob = self.capture(&path, &meta, objects, previous)?;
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
        Ok(scan)
    }

    fn capture(
        &mut self,
        path: &Path,
        meta: &Metadata,
        objects: &Path,
        old: Option<&Blob>,
    ) -> Result<Blob> {
        let modified = meta.modified()?;
        let executable = executable(meta, old);
        if let Some((time, blob)) = self.cache.get(path)
            && *time == modified
            && blob.size == meta.len()
            && blob.executable == executable
            && objects.join(&blob.hash).try_exists()?
        {
            return Ok(blob.clone());
        }
        let hash = digest(File::open(path)?)?;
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
            seal(temp, objects, &blob, &copied)?;
        }
        let after = path.symlink_metadata()?;
        ensure!(
            !linked(&after) && after.len() == meta.len() && after.modified()? == modified,
            msg("error.saving").with(path.display())
        );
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

pub fn install(
    root: &Path,
    objects: &Path,
    relative: &str,
    before: Option<&Blob>,
    after: Option<&Blob>,
) -> Result<()> {
    let path = destination(root, relative)?;
    let parent = path.parent().context(msg("error.no_destination"))?;
    if let Some(blob) = after {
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
        verify(&destination(root, relative)?, before)?;
        if before.is_none() {
            temp.persist_noclobber(path)?;
        } else {
            temp.persist(path)?;
        }
    } else if before.is_some() {
        verify(&path, before)?;
        fs::remove_file(&path)?;
        for dir in parent.ancestors().take_while(|d| *d != root) {
            if fs::remove_dir(dir).is_err() {
                break;
            }
        }
    }
    Ok(())
}
