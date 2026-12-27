use super::{Blob, Exclusions, marker_name, msg};
use crate::{
    model::exclusions::Rule,
    storage::{MAX_SIZE, verify_object},
};
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
    sync::{Arc, Mutex},
    time::SystemTime,
};

const CAPACITY: usize = 50_000;

#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    modified: Option<SystemTime>,
    size: u64,
    // ボリューム、ファイル ID、変更時刻。取得できないときは毎回検査する。
    identity: Option<(u64, u128, i128)>,
}

impl Stamp {
    fn read(path: &Path, blob: &Blob) -> Result<Self> {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() == blob.size && blob.size <= MAX_SIZE,
            msg("error.verification")
        );
        let modified = meta.modified().ok();
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            let changed = i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec());
            // 秒単位の時刻しか見えないと、同じ秒内の上書きを検出できない。
            (meta.ino() != 0 && meta.ctime_nsec() != 0).then_some((
                meta.dev(),
                u128::from(meta.ino()),
                changed,
            ))
        };
        #[cfg(windows)]
        let identity = {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            use windows::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            };
            ensure!(
                meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
                msg("error.verification")
            );
            let file = File::options()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .open(path)?;
            windows_identity(&file)
        };
        #[cfg(not(any(unix, windows)))]
        let identity = None;
        Ok(Self {
            modified,
            size: meta.len(),
            identity: modified.and(identity),
        })
    }
}

#[cfg(windows)]
fn windows_identity(file: &File) -> Option<(u64, u128, i128)> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FILE_BASIC_INFO, FILE_ID_INFO, FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx,
        },
    };

    let handle = HANDLE(file.as_raw_handle());
    let mut basic = FILE_BASIC_INFO::default();
    let mut id = FILE_ID_INFO::default();
    // SAFETY: file がハンドルを保持し、各情報クラスに対応する構造体とそのサイズを渡す。
    unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
        .ok()?;
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
        .ok()?;
    }
    let index = u128::from_le_bytes(id.FileId.Identifier);
    (index != 0 && basic.ChangeTime % 10_000_000 != 0).then_some((
        id.VolumeSerialNumber,
        index,
        i128::from(basic.ChangeTime),
    ))
}

#[derive(Clone, Copy)]
struct Entry {
    stamp: Stamp,
    marker: Option<bool>,
    helper: Option<bool>,
}

type Results = Arc<Mutex<BTreeMap<String, Entry>>>;

#[derive(Default)]
struct Generation {
    invisible: bool,
    rules: Vec<Rule>,
    results: Results,
}

// エンジンごとに保持し、配信カタログだけが変わっても検査結果を引き継ぐ。
#[derive(Default)]
pub(crate) struct InspectionCache {
    current: Mutex<Generation>,
    #[cfg(test)]
    scans: std::sync::atomic::AtomicUsize,
}

impl InspectionCache {
    pub(super) fn begin<'a>(&'a self, rules: &'a Exclusions, objects: &'a Path) -> Inspection<'a> {
        let mut current = self.current.lock().unwrap();
        if current.invisible != rules.exclude_invisible || current.rules != rules.rules() {
            *current = Generation {
                invisible: rules.exclude_invisible,
                rules: rules.rules().to_vec(),
                results: Default::default(),
            };
        }
        Inspection {
            rules,
            objects,
            results: current.results.clone(),
            staged: BTreeMap::new(),
            #[cfg(test)]
            scans: &self.scans,
        }
    }
}

pub(super) struct Inspection<'a> {
    rules: &'a Exclusions,
    objects: &'a Path,
    results: Results,
    staged: BTreeMap<String, Entry>,
    #[cfg(test)]
    scans: &'a std::sync::atomic::AtomicUsize,
}

impl Inspection<'_> {
    fn remember(&self, blob: &Blob, entry: Entry) {
        if entry.stamp.identity.is_none() {
            return;
        }
        let mut results = self.results.lock().unwrap();
        if results.len() >= CAPACITY && !results.contains_key(&blob.hash) {
            results.pop_first();
        }
        results.insert(blob.hash.clone(), entry);
    }

    pub(super) fn blocked(&mut self, dir: &Path, path: &str, blob: &Blob) -> Result<bool> {
        // 同じ内容でもファイル名や役割によって判定が変わる。
        if self.rules.invisible_path(path) {
            return Ok(true);
        }
        let file = dir.join(&blob.hash);
        let stamp = Stamp::read(&file, blob)?;
        let existing = dir == self.objects;
        let previous = if existing {
            self.results.lock().unwrap().get(&blob.hash).copied()
        } else {
            self.staged.get(&blob.hash).copied()
        };
        let mut entry = previous
            .filter(|old| stamp.identity.is_some() && old.stamp == stamp)
            .unwrap_or(Entry {
                stamp,
                marker: None,
                helper: None,
            });
        let result = if marker_name(path).is_some() {
            &mut entry.marker
        } else {
            &mut entry.helper
        };
        if let Some(hit) = *result {
            return Ok(hit);
        }
        // 通信中に同じオブジェクトを検査していても、ファイル I/O 中はロックしない。
        #[cfg(test)]
        self.scans
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        verify_object(dir, blob)?;
        let hit = self.rules.file_match(path, File::open(&file)?)?.is_some();
        ensure!(
            stamp == Stamp::read(&file, blob)?,
            msg("error.verification")
        );
        *result = Some(hit);
        if existing {
            self.remember(blob, entry);
        } else {
            self.staged.insert(blob.hash.clone(), entry);
        }
        Ok(hit)
    }

    pub(super) fn install(&mut self, dir: &Path, blob: &Blob) -> Result<()> {
        let file = dir.join(&blob.hash);
        let target = self.objects.join(&blob.hash);
        let checked = self.staged.remove(&blob.hash);
        if let Some(entry) = checked {
            ensure!(
                Stamp::read(&file, blob)? == entry.stamp,
                msg("error.verification")
            );
        }
        // 本文検査の対象外だったときや同一性が不明なときも、移動前に内容を確認する。
        if checked.is_none_or(|entry| entry.stamp.identity.is_none()) {
            verify_object(dir, blob)?;
        }
        fs::rename(file, &target)?;
        if let Some(mut entry) = checked {
            // 移動で変更時刻が変わる。ファイル ID と更新時刻は変わらない。
            let stamp = Stamp::read(&target, blob)?;
            if let (Some((dev, id, _)), Some((new_dev, new_id, _))) =
                (entry.stamp.identity, stamp.identity)
                && (dev, id, entry.stamp.modified) == (new_dev, new_id, stamp.modified)
            {
                entry.stamp = stamp;
                self.remember(blob, entry);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::exclusions::Target;
    use std::sync::atomic::Ordering;

    const MARKER: &str = "sample/SKILL.md";

    fn store(dir: &Path, text: &str) -> Blob {
        let blob = Blob {
            hash: blake3::hash(text.as_bytes()).to_hex().to_string(),
            size: text.len() as u64,
            executable: false,
        };
        fs::write(dir.join(&blob.hash), text).unwrap();
        blob
    }

    #[test]
    fn reuse_only_verified_bodies_in_the_same_role_and_rules() -> Result<()> {
        let root = tempfile::tempdir()?;
        let objects = root.path();
        let cache = InspectionCache::default();
        let mut rules = Exclusions::default();
        let helper = store(objects, "unchanged");
        let marker = store(objects, "original");
        let staged = tempfile::tempdir_in(objects)?;
        let next = store(staged.path(), "modified");
        {
            let mut check = cache.begin(&rules, objects);
            assert!(!check.blocked(objects, MARKER, &marker)?);
            assert!(!check.blocked(objects, "sample/help", &helper)?);
        }
        let mut check = cache.begin(&rules, objects);
        assert!(!check.blocked(staged.path(), MARKER, &next)?);
        check.install(staged.path(), &next)?;
        assert!(!check.blocked(objects, "other/help", &helper)?);
        assert!(!check.blocked(objects, MARKER, &next)?);
        assert!(check.blocked(objects, "other/help\u{200b}", &helper)?);
        let cold = cache.scans.load(Ordering::Relaxed);
        if Stamp::read(&objects.join(&helper.hash), &helper)?
            .identity
            .is_some()
            && Stamp::read(&objects.join(&next.hash), &next)?
                .identity
                .is_some()
        {
            assert_eq!(cold, 3);
        }

        rules.save_rule(None, Target::Body, "unchanged")?;
        let mut check = cache.begin(&rules, objects);
        assert!(!check.blocked(objects, "sample/help", &helper)?);
        assert!(check.blocked(objects, MARKER, &helper)?);
        rules.remove_rule(0);
        assert!(
            !cache
                .begin(&rules, objects)
                .blocked(objects, MARKER, &helper)?
        );
        assert_eq!(cache.scans.load(Ordering::Relaxed), cold + 3);
        let other = InspectionCache::default();
        assert!(
            !other
                .begin(&rules, objects)
                .blocked(objects, MARKER, &helper)?
        );
        assert_eq!(other.scans.load(Ordering::Relaxed), 1);
        Ok(())
    }

    #[test]
    fn damaged_or_replaced_objects_never_reuse_a_clean_check() -> Result<()> {
        let root = tempfile::tempdir()?;
        let objects = root.path();
        let staged = tempfile::tempdir_in(objects)?;
        let rules = Exclusions::default();
        let cache = InspectionCache::default();
        let mut check = cache.begin(&rules, objects);
        let blob = store(objects, "clean");
        assert!(!check.blocked(objects, MARKER, &blob)?);
        let file = objects.join(&blob.hash);
        let modified = file.metadata()?.modified()?;
        fs::rename(&file, objects.join("previous"))?;
        assert!(check.blocked(objects, MARKER, &blob).is_err());
        fs::write(&file, "x\u{200b}x")?;
        File::options()
            .write(true)
            .open(&file)?
            .set_modified(modified)?;
        assert!(check.blocked(objects, MARKER, &blob).is_err());

        let blob = store(staged.path(), "new file");
        assert!(!check.blocked(staged.path(), MARKER, &blob)?);
        fs::write(staged.path().join(&blob.hash), "bad")?;
        assert!(check.install(staged.path(), &blob).is_err());
        assert!(!objects.join(&blob.hash).exists());
        Ok(())
    }
}
