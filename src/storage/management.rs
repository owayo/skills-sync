use super::{has_marker, ignored, linked, skill_directories};
use crate::i18n::msg;
use crate::model::{random_key, skill_key};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub display: PathBuf,
    pub path: PathBuf,
    pub modified: SystemTime,
    pub files: usize,
    stamp: blake3::Hash,
}

#[cfg(any(test, target_os = "macos", windows))]
impl Location {
    pub const PREVIEW_LIMIT: usize = 256 * 1024;

    pub fn open_skill_file(&self) -> Result<fs::File> {
        // 一覧取得後の同期、コピーの削除、同期先の変更を考慮して開く直前に再確認する。
        safe_directory(&self.path)?;
        ensure!(
            self.display.canonicalize()? == self.path && has_marker(&self.path)?,
            msg("error.refresh_location")
        );
        Ok(fs::File::open(self.path.join("SKILL.md"))?)
    }

    pub fn read_skill_preview(&self) -> Result<(String, bool)> {
        use std::io::Read;

        let file = self.open_skill_file()?;
        let mut bytes = Vec::new();
        file.take(Self::PREVIEW_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        let truncated = bytes.len() > Self::PREVIEW_LIMIT;
        bytes.truncate(Self::PREVIEW_LIMIT);
        if truncated
            && let Err(e) = str::from_utf8(&bytes)
            && e.error_len().is_none()
        {
            bytes.truncate(e.valid_up_to());
        }
        ensure!(!bytes.contains(&0), msg("error.binary"));
        let text = String::from_utf8(bytes).context(msg("error.encoding"))?;
        Ok((text, truncated))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub key: String,
    pub locations: Vec<Location>,
}

// ファイル一覧を二重に持たず、コピーごとにメタデータのハッシュを保持する。
// ディレクトリの更新時刻は項目の増減の検出だけに使い、最終編集時刻には含めない。
fn inspect(root: &Path, path: PathBuf) -> Result<Location> {
    let mut stamp = blake3::Hasher::new();
    let mut modified = None;
    let mut files = 0;
    let mut dirs = vec![path.clone()];
    while let Some(dir) = dirs.pop() {
        let directory = dir.symlink_metadata()?;
        ensure!(
            directory.is_dir() && !linked(&directory),
            msg("error.folder_changed")
        );
        stamp.update(format!("{:?}", directory.modified()?).as_bytes());
        let mut entries = fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_unstable_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name();
            if ignored(&name.to_string_lossy(), false) {
                continue;
            }
            let meta = entry.path().symlink_metadata()?;
            if linked(&meta) {
                continue;
            }
            let time = meta.modified()?;
            stamp.update(
                format!(
                    "{:?}:{:?}:{};",
                    entry.path().strip_prefix(&path)?,
                    time,
                    meta.len()
                )
                .as_bytes(),
            );
            if meta.is_dir() {
                dirs.push(entry.path());
            } else if meta.is_file() {
                modified = Some(time.max(modified.unwrap_or(time)));
                files += 1;
            }
        }
    }
    Ok(Location {
        display: root.join(path.file_name().unwrap()),
        path,
        modified: modified.context(msg("error.no_files"))?,
        files,
        stamp: stamp.finalize(),
    })
}

pub fn inventory(roots: &[PathBuf], only: Option<&BTreeSet<String>>) -> Result<Vec<Skill>> {
    let mut seen = BTreeSet::new();
    let mut skills = BTreeMap::new();
    for root in roots {
        ensure!(root.is_absolute(), msg("error.absolute"));
        if !root.try_exists()? || !seen.insert(root.canonicalize()?) {
            continue;
        }
        let mut paths = skill_directories(root)
            .with_context(|| msg("error.unreadable").with(root.display()))?;
        paths.sort();
        for path in paths {
            let name: String = path.file_name().unwrap().to_string_lossy().nfc().collect();
            let key = skill_key(&name);
            if only.is_some_and(|wanted| !wanted.contains(&key)) {
                continue;
            }
            let location = inspect(root, path).with_context(|| msg("error.inspect").with(&name))?;
            let skill = skills.entry(key.clone()).or_insert_with(|| Skill {
                name,
                key,
                locations: Vec::new(),
            });
            skill.locations.push(location);
        }
    }
    Ok(skills.into_values().collect())
}

pub struct Removal {
    pub roots: Vec<PathBuf>,
    pub selected: Vec<Skill>,
    pub local_only: BTreeSet<String>,
}

impl Removal {
    #[cfg(any(test, target_os = "macos", windows))]
    pub fn new(
        roots: Vec<PathBuf>,
        selected: Vec<Skill>,
        excluded: &crate::model::Exclusions,
    ) -> Self {
        let local_only = selected
            .iter()
            .filter(|s| excluded.contains_key(&s.key))
            .map(|s| s.key.clone())
            .collect();
        Self {
            roots,
            selected,
            local_only,
        }
    }

    pub fn keys(&self) -> BTreeSet<String> {
        self.selected.iter().map(|s| s.key.clone()).collect()
    }

    // 画面から受け取ったパスは使わず、再取得したパスだけを移動する。
    // 移動を始める前に選択した全件を検証する。
    pub fn move_to_trash(&self, before_move: impl FnOnce() -> Result<()>) -> Result<()> {
        ensure!(!self.selected.is_empty(), msg("error.select_skill"));
        let current = inventory(&self.roots, Some(&self.keys()))?;
        ensure!(current == self.selected, msg("error.reselect"));
        let batch = random_key()?;
        let mut destinations = BTreeMap::new();
        let mut moves = Vec::new();
        for location in current.iter().flat_map(|s| &s.locations) {
            let path = &location.path;
            let root = path.parent().context(msg("error.invalid_location"))?;
            if !destinations.contains_key(root) {
                let trash = root.join(".skills-sync-trash");
                if !trash.try_exists()? {
                    fs::create_dir(&trash)?;
                }
                safe_directory(&trash)?;
                let folder = trash.join(&batch);
                fs::create_dir(&folder)?;
                destinations.insert(root, folder);
            }
            let dest = destinations[root].join(path.file_name().unwrap());
            moves.push((path, dest));
        }
        before_move()?;
        for (index, (path, dest)) in moves.iter().enumerate() {
            let result = (|| -> Result<()> {
                safe_directory(path)?;
                safe_directory(dest.parent().unwrap())?;
                ensure!(
                    has_marker(path)? && !dest.try_exists()?,
                    msg("error.location_changed")
                );
                fs::rename(path, dest)?;
                Ok(())
            })();
            if let Err(error) = result {
                let mut failed = Vec::new();
                for (from, to) in moves[..index].iter().rev() {
                    if !matches!(from.try_exists(), Ok(false))
                        || safe_directory(from.parent().unwrap()).is_err()
                        || safe_directory(to.parent().unwrap()).is_err()
                        || fs::rename(to, from).is_err()
                    {
                        failed.push(to.display().to_string());
                    }
                }
                ensure!(
                    failed.is_empty(),
                    msg("error.undo_delete").with(failed.join(", "))
                );
                return Err(error).with_context(|| msg("error.delete").with(path.display()));
            }
        }
        Ok(())
    }
}

fn safe_directory(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_dir() && !linked(&meta) && path.canonicalize()? == path,
        msg("error.unsafe_folder").with(path.display())
    );
    Ok(())
}
