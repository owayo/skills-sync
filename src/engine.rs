use crate::i18n::msg;
use crate::model::exclusions::RuleMatch;
use anyhow::{Context, Result, ensure};
use std::sync::{Arc, Weak};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::{
    model::{
        Backup, Blob, Catalog, ConflictMode, Exclusions, Ledger, Restore, ReviewReason, Tree,
        Version, random_key, text, valid_hash, validate,
    },
    storage::{
        BodyCache, Scanner, check_root, excluded_path, install, management::Removal, marker_name,
        remove_excluded, save_json, selected_skill,
    },
};

mod conflicts;
mod observations;

pub struct Engine {
    pub data: PathBuf,
    pub objects: PathBuf,
    pub roots: Vec<PathBuf>,
    pub ledger: Ledger,
    validated_catalog: Weak<Catalog>,
    pub scanner: Scanner,
    pub(crate) inspections: Arc<crate::wire::InspectionCache>,
    pub skipped: usize,
    pub conflict_mode: ConflictMode,
    pub pending_delete: Option<(String, usize)>,
}

// 前回と今回の観測はどちらもパス順。両方にあるパスは一度だけ返す。
fn observation_pairs<'a>(
    active: &'a Tree,
    scanned: &'a Tree,
) -> impl Iterator<Item = (&'a String, Option<&'a Blob>, Option<&'a Blob>)> {
    let mut active = active.iter().peekable();
    let mut scanned = scanned.iter().peekable();
    std::iter::from_fn(move || {
        let name = match (active.peek(), scanned.peek()) {
            (Some(&(a, _)), Some(&(b, _))) => a.min(b),
            (Some(&(name, _)), None) | (None, Some(&(name, _))) => name,
            (None, None) => return None,
        };
        let before = active
            .next_if(|(path, _)| *path == name)
            .map(|(_, file)| file);
        let current = scanned
            .next_if(|(path, _)| *path == name)
            .map(|(_, file)| file);
        Some((name, before, current))
    })
}

// Weak は検証済みの割り当てを識別する。所有者が一つでも Arc::make_mut で切り離される。
fn validate_if_changed(validated: &mut Weak<Catalog>, catalog: &Arc<Catalog>) -> Result<bool> {
    let candidate = Arc::downgrade(catalog);
    if validated.ptr_eq(&candidate) {
        return Ok(false);
    }
    validate(catalog)?;
    *validated = candidate;
    Ok(true)
}

#[test]
fn merged_observations_match_the_sorted_union() {
    let files = |names: &[&str], size| -> Tree {
        names
            .iter()
            .map(|&name| {
                (
                    name.into(),
                    Blob {
                        hash: "a".repeat(64),
                        size,
                        executable: false,
                    },
                )
            })
            .collect()
    };
    let active = files(&["a", "c", "e", "g"], 1);
    let current = files(&["b", "c", "d", "g", "h"], 2);
    let empty = Tree::new();
    for (before, after) in [
        (&active, &current),
        (&current, &active),
        (&active, &active),
        (&active, &empty),
        (&empty, &current),
        (&empty, &empty),
    ] {
        let names: BTreeSet<_> = before.keys().chain(after.keys()).collect();
        let expected = names.into_iter().map(|p| (p, before.get(p), after.get(p)));
        assert!(observation_pairs(before, after).eq(expected));
    }
}

#[test]
fn validation_reuses_only_the_same_catalog() -> Result<()> {
    let mut catalog = Arc::new(Catalog::new());
    let mut validated = Weak::new();
    assert!(validate_if_changed(&mut validated, &catalog)?);
    assert!(!validate_if_changed(&mut validated, &catalog)?);
    Arc::make_mut(&mut catalog).insert(
        "a/SKILL.md".into(),
        Version::edit(None, &"a".repeat(64), None, None)?,
    );
    assert!(validate_if_changed(&mut validated, &catalog)?);
    assert!(!validate_if_changed(&mut validated, &catalog)?);
    Arc::make_mut(&mut catalog)
        .get_mut("a/SKILL.md")
        .unwrap()
        .clock
        .clear();
    assert!(validate_if_changed(&mut validated, &catalog).is_err());
    assert!(validate_if_changed(&mut validated, &catalog).is_err());
    Ok(())
}

#[test]
fn receivers_validate_each_catalog_and_local_mutations() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("root");
    let mut engine = Engine::open(&dir.path().join("data"), std::slice::from_ref(&root))?;
    fs::create_dir(root.join("a"))?;
    fs::write(root.join("a/SKILL.md"), "first")?;
    engine.reconcile(&[], None, None)?;
    let mut invalid = engine.ledger.catalog.as_ref().clone();
    invalid.get_mut("a/SKILL.md").unwrap().clock.clear();
    // 既知の時計に含まれて統合時に無視される版でも、受信時の検証は省かない。
    assert!(
        engine
            .reconcile(std::slice::from_ref(&invalid), None, None)
            .is_err()
    );
    engine.ledger.catalog = Arc::new(invalid);
    assert!(engine.reconcile(&[], None, None).is_err());
    Ok(())
}

pub fn canonical_roots(paths: &[PathBuf], create: bool) -> Result<Vec<PathBuf>> {
    let mut roots = Vec::new();
    for path in paths {
        if create {
            fs::create_dir_all(path)?;
        }
        let root = path
            .canonicalize()
            .with_context(|| msg("error.folder_missing").with(path.display()))?;
        ensure!(root.is_dir(), msg("error.not_folder").with(root.display()));
        if roots.contains(&root) {
            continue;
        }
        ensure!(
            !roots
                .iter()
                .any(|other: &PathBuf| root.starts_with(other) || other.starts_with(&root)),
            msg("error.nested")
        );
        roots.push(root);
    }
    ensure!(!roots.is_empty(), msg("error.no_roots"));
    Ok(roots)
}

fn deletion_token(paths: &[&String]) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(paths)?)
        .to_hex()
        .to_string())
}

struct ArchiveWriter {
    file: tempfile::NamedTempFile,
    hash: blake3::Hasher,
}

impl Write for ArchiveWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.file.write(bytes)?;
        self.hash.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn archive_backups(data: &Path, entries: &[Backup]) -> Result<()> {
    let archive = data.join("archive");
    fs::create_dir_all(&archive)?;
    let mut output = ArchiveWriter {
        file: tempfile::NamedTempFile::new_in(&archive)?,
        hash: blake3::Hasher::new(),
    };
    {
        let mut writer = io::BufWriter::new(&mut output);
        serde_json::to_writer(&mut writer, entries)?;
        writer.flush()?;
    }
    output.file.as_file().sync_all()?;
    let id = output.hash.finalize();
    output.file.persist(archive.join(format!("{id}.json")))?;
    Ok(())
}

// 除外を削除と誤認しないよう、比較する両方の記録を同時に外す。
// バックアップは復元候補の一覧から外して保管する。
fn detach_excluded(data: &Path, ledger: &mut Ledger) -> Result<bool> {
    let mut changed = remove_excluded(Arc::make_mut(&mut ledger.catalog));
    changed |= remove_excluded(Arc::make_mut(&mut ledger.suspended));
    for files in ledger
        .observed
        .values_mut()
        .chain(ledger.suspended_observed.values_mut())
    {
        changed |= remove_excluded(Arc::make_mut(files));
    }
    let detached: Vec<_> = ledger
        .history
        .iter()
        .filter(|entry| excluded_path(&entry.path))
        .cloned()
        .collect();
    if !detached.is_empty() {
        archive_backups(data, &detached)?;
        Arc::make_mut(&mut ledger.history).retain(|entry| !excluded_path(&entry.path));
        changed = true;
    }
    Ok(changed)
}

// 除外した版と各同期先の観測は、配信や削除の判定から外して保管する。
fn apply_exclusions(ledger: &mut Ledger, excluded: &Exclusions) -> bool {
    apply_exclusions_for(ledger, excluded, None)
}

fn apply_exclusions_for(
    ledger: &mut Ledger,
    excluded: &Exclusions,
    only: Option<&BTreeSet<String>>,
) -> bool {
    // 一時停止中の画面には、今回確認したスキル以外の本文判定がそろっていない。
    // 対象外の版や観測は、除外の追加・解除どちらの方向にも動かさない。
    let decision = |path: &str| {
        let Some(keys) = only else {
            return Some(excluded.matches(path));
        };
        let key = crate::model::skill_key(path.split('/').next().unwrap());
        keys.contains(&key).then(|| excluded.contains_key(&key))
    };
    let before = ledger.removed_by_rule.len();
    Arc::make_mut(&mut ledger.removed_by_rule).retain(|key, rule| {
        if only.is_some_and(|keys| !keys.contains(key)) {
            return true;
        }
        excluded.contains_key(key)
            && !excluded.is_exception(key)
            && match rule {
                RuleMatch::Invisible => excluded.exclude_invisible,
                RuleMatch::Keyword(rule) => excluded.rules().contains(rule),
            }
    });
    let cleared = before != ledger.removed_by_rule.len();
    if excluded.is_empty() && ledger.suspended.is_empty() {
        return cleared;
    }
    let catalog = Arc::make_mut(&mut ledger.catalog);
    let suspended = Arc::make_mut(&mut ledger.suspended);
    let before = catalog.len();
    catalog.extend(suspended.extract_if(.., |path, _| decision(path) == Some(false)));
    let restored = catalog.len() != before;
    suspended.extend(catalog.extract_if(.., |path, _| decision(path) == Some(true)));
    let mut changed = cleared || restored || catalog.len() != before;
    for (root, files) in &mut ledger.observed {
        let mut removed = Arc::make_mut(files)
            .extract_if(.., |path, _| decision(path) == Some(true))
            .peekable();
        if removed.peek().is_some() {
            let saved = ledger.suspended_observed.entry(root.clone()).or_default();
            Arc::make_mut(saved).extend(removed);
            changed = true;
        }
    }
    changed
}

pub fn read_ledger(data: &Path) -> Result<Option<Ledger>> {
    let file = data.join("ledger.json");
    if !file.try_exists()? {
        return Ok(None);
    }
    let mut ledger: Ledger =
        serde_json::from_reader(std::io::BufReader::new(fs::File::open(file)?))?;
    ensure!(valid_hash(&ledger.device), msg("error.device_id"));
    observations::apply_observations(data, &mut ledger)?;
    Ok(Some(ledger))
}

fn load_ledger(data: &Path) -> Result<Ledger> {
    Ok(match read_ledger(data)? {
        Some(ledger) => ledger,
        None => Ledger {
            device: random_key()?,
            ..Default::default()
        },
    })
}

// 一時停止中も、確認した削除範囲を再検証してから、移動前にこの PC の台帳を保護する。
fn remove_local(
    data: &Path,
    ledger: &mut Ledger,
    excluded: &mut Exclusions,
    request: &Removal,
) -> Result<()> {
    let keys = request.keys();
    let mut fresh = excluded.clone();
    BodyCache::default().resolve_rules_for(
        &request.roots,
        &mut fresh,
        Some((ledger, &data.join("objects"))),
        Some(&keys),
    )?;
    ensure!(
        request.local_only.is_subset(&keys)
            && request
                .selected
                .iter()
                .all(|skill| request.local_only.contains(&skill.key)
                    == fresh.contains_key(&skill.key)),
        msg("error.reselect")
    );

    let mut next = ledger.clone();
    apply_exclusions_for(&mut next, &fresh, Some(&keys));
    validate(&next.catalog)?;
    for key in &request.local_only {
        if let Some(&hit) = fresh.body_hits.get(key) {
            let rule = match hit {
                RuleMatch::Invisible => RuleMatch::Invisible,
                RuleMatch::Keyword(i) => RuleMatch::Keyword(fresh.rules()[i].clone()),
            };
            Arc::make_mut(&mut next.removed_by_rule).insert(key.clone(), rule);
        }
    }

    let file = data.join("ledger.json");
    // 移動の途中で終了しても他の PC に削除を送らないよう、全件の確認後、
    // 最初の移動の直前に台帳を保存する。移動が失敗したら台帳も元に戻す。
    let mut saved = false;
    let existed = file.try_exists()?;
    let result = request.move_to_trash(|| {
        if next != *ledger {
            observations::save_ledger(&file, &mut next)?;
            saved = true;
        }
        Ok(())
    });
    if let Err(error) = result {
        if saved {
            if existed {
                observations::save_ledger(&file, ledger)?;
            } else {
                fs::remove_file(file)?;
            }
        }
        return Err(error);
    }
    *ledger = next;
    *excluded = fresh;
    Ok(())
}

pub fn remove_paused(data: &Path, excluded: &Exclusions, request: &Removal) -> Result<()> {
    remove_local(
        data,
        &mut load_ledger(data)?,
        &mut excluded.clone(),
        request,
    )
}

impl Engine {
    #[cfg(test)]
    pub fn open(data: &Path, paths: &[PathBuf]) -> Result<Self> {
        Self::open_filtered(data, paths, Exclusions::default())
    }

    pub fn open_filtered(data: &Path, paths: &[PathBuf], mut excluded: Exclusions) -> Result<Self> {
        let file = data.join("ledger.json");
        let objects = data.join("objects");
        fs::create_dir_all(&objects)?;
        let mut ledger = load_ledger(data)?;
        let mut bindings = std::collections::BTreeMap::new();
        for path in paths {
            ensure!(path.is_absolute(), msg("error.absolute"));
            check_root(path)?;
            if let Some(previous) = ledger.bindings.get(path) {
                ensure!(
                    path.canonicalize().as_ref().ok() == Some(previous),
                    msg("error.missing_root").with(path.display())
                );
            } else {
                fs::create_dir_all(path)?;
            }
            let root = path.canonicalize()?;
            check_root(&root)?;
            bindings.insert(path.clone(), root);
        }
        let roots = canonical_roots(paths, false)?;
        // 無効な同期先を拒否したときに、前回の記録や履歴を変更しない。
        let base = data.canonicalize()?;
        ensure!(
            roots
                .iter()
                .all(|p| !base.starts_with(p) && !p.starts_with(&base)),
            msg("error.storage_overlap")
        );
        let mut detached = detach_excluded(data, &mut ledger)?;
        let mut scanner = Scanner::default();
        scanner
            .bodies
            .resolve_rules(&roots, &mut excluded, Some((&ledger, &objects)))?;
        detached |= apply_exclusions(&mut ledger, &excluded);
        validate(&ledger.catalog)?;
        // 同期先を外したときは、その同期先の記録だけを消す。
        // ほかの同期先に削除を伝えない。
        if detached || ledger.bindings != bindings {
            ledger.observed.retain(|root, _| roots.contains(root));
            ledger
                .suspended_observed
                .retain(|root, _| roots.contains(root));
            ledger
                .suspended_imports
                .retain(|root, _| roots.contains(root));
            ledger.bindings = bindings;
            observations::save_ledger(&file, &mut ledger)?;
        }
        scanner.excluded = excluded;
        Ok(Self {
            data: data.to_path_buf(),
            objects,
            roots,
            validated_catalog: Arc::downgrade(&ledger.catalog),
            ledger,
            scanner,
            inspections: Arc::default(),
            skipped: 0,
            conflict_mode: ConflictMode::default(),
            pending_delete: None,
        })
    }

    fn commit(&mut self, mut next: Ledger) -> Result<bool> {
        // 古いバックアップを残しつつ、使用中の索引の大きさを制限する。
        let mut files = 0;
        let keep = next
            .history
            .iter()
            .rev()
            .take_while(|entry| {
                files += entry.skill.as_ref().map_or(1, |event| {
                    event.copies.iter().map(|copy| copy.files.len()).sum()
                });
                files <= 100_000
            })
            .count()
            .max(1);
        if next.history.len() > 2048 || keep < next.history.len() {
            let split = next.history.len() - keep.min(1024);
            // 履歴が増えても、未解決の競合は選択できる状態で残す。
            let (mut pending, archive): (Vec<_>, Vec<_>) = next.history[..split]
                .iter()
                .cloned()
                .partition(|entry| entry.skill.as_ref().is_some_and(|s| s.pending.is_some()));
            if !archive.is_empty() {
                archive_backups(&self.data, &archive)?;
                pending.extend_from_slice(&next.history[split..]);
                next.history = Arc::new(pending);
            }
        }
        if self.ledger == next {
            return Ok(false);
        }
        observations::save_ledger(&self.data.join("ledger.json"), &mut next)?;
        self.ledger = next;
        Ok(true)
    }

    // 承認の対象は選択したスキルに現存するファイルだけ。
    // 次のスキャンで見つかったほかの削除には通常の件数確認を適用する。
    pub fn remove_skills(&mut self, request: &Removal) -> Result<String> {
        ensure!(self.pending_delete.is_none(), msg("error.pending"));
        ensure!(
            canonical_roots(&request.roots, false)? == self.roots,
            msg("error.roots_changed")
        );
        let mut keys = request.keys();
        // 再検証で変更が見つかり移動を中止した場合も、次回は対象の本文を読み直す。
        self.scanner.invalidate_skills(&self.roots, &keys);
        keys.retain(|key| !request.local_only.contains(key));
        let approved: Vec<_> = self
            .ledger
            .catalog
            .iter()
            .filter_map(|(path, version)| {
                let name = path.split_once('/')?.0;
                (version.value.is_some() && keys.contains(&crate::model::skill_key(name)))
                    .then_some(path)
            })
            .collect();
        let token = deletion_token(&approved)?;
        remove_local(
            &self.data,
            &mut self.ledger,
            &mut self.scanner.excluded,
            request,
        )?;
        Ok(token)
    }

    #[cfg(test)]
    pub fn reconcile<'a>(
        &mut self,
        remote: impl IntoIterator<Item = &'a Catalog>,
        restore: Option<&Backup>,
        approval: Option<&str>,
    ) -> Result<usize> {
        self.reconcile_sources(
            remote.into_iter().map(|c| ("", c, ConflictMode::Automatic)),
            restore.cloned().map(Restore::File).as_ref(),
            approval,
        )
    }

    // 各同期先をそれぞれの前回の記録と比較する。新しい空の同期先は
    // 削除を発生させない。競合の解決に端末の現在時刻は使わない。
    pub fn reconcile_sources<'a>(
        &mut self,
        remote: impl IntoIterator<Item = (&'a str, &'a Catalog, ConflictMode)>,
        restore: Option<&Restore>,
        approval: Option<&str>,
    ) -> Result<usize> {
        self.reconcile_scoped(remote, restore, approval, None)
    }

    pub fn reconcile_changed(&mut self, keys: &BTreeSet<String>) -> Result<usize> {
        // 競合の候補更新や削除承認は、前回の状態と全コピーを一緒に確認する。
        let full = keys.is_empty()
            || self.pending_delete.is_some()
            || self.ledger.pending().next().is_some()
            || self
                .roots
                .iter()
                .any(|root| !self.ledger.observed.contains_key(root));
        self.reconcile_scoped([], None, None, (!full).then_some(keys))
    }

    fn reconcile_scoped<'a>(
        &mut self,
        remote: impl IntoIterator<Item = (&'a str, &'a Catalog, ConflictMode)>,
        restore: Option<&Restore>,
        approval: Option<&str>,
        only: Option<&BTreeSet<String>>,
    ) -> Result<usize> {
        self.pending_delete = None;
        if restore.is_some() {
            self.scanner.invalidate();
        }
        if self.scanner.excluded.has_body_rules() {
            // 一つのフォルダでの一致がほかのコピーにも適用されるため、
            // 前回の版と比較する前にすべての同期先を調べる。
            let mut excluded = self.scanner.excluded.clone();
            self.scanner.bodies.resolve_rules_for(
                &self.roots,
                &mut excluded,
                Some((&self.ledger, &self.objects)),
                only,
            )?;
            if excluded.body_hits != self.scanner.excluded.body_hits {
                let mut updated = self.ledger.clone();
                apply_exclusions(&mut updated, &excluded);
                validate_if_changed(&mut self.validated_catalog, &updated.catalog)?;
                self.commit(updated)?;
                self.scanner.excluded = excluded;
            }
        }
        let mut next = self.ledger.clone();
        let held: BTreeSet<_> = self.ledger.pending().map(|s| s.name.as_str()).collect();
        let mut scans = Vec::new();
        let mut digests = text::Digests::default();
        self.skipped = 0;
        for root in &self.roots {
            let observed = self.ledger.observed.get(root);
            let attached = observed.is_none();
            let deferred = self.ledger.suspended_imports.get(root);
            if attached && !next.suspended.is_empty() {
                // 削除済みのパスには観測を残すファイルがないため、初回確認を持ち越す。
                let skills = next.suspended_imports.entry(root.clone()).or_default();
                for (path, version) in next.suspended.iter() {
                    if version.value.is_none() {
                        skills.insert(path.split('/').next().unwrap().to_owned());
                    }
                }
            }
            // 通知の対象外のファイルを、今回の走査で消えたものとして扱わない。
            let active = match (only, observed) {
                (Some(_), Some(files)) => Arc::new(
                    files
                        .iter()
                        .filter(|(path, _)| selected_skill(only, path))
                        .map(|(path, blob)| (path.clone(), blob.clone()))
                        .collect(),
                ),
                _ => observed.cloned().unwrap_or_default(),
            };
            let mut old = active.clone();
            if let Some(saved) = next.suspended_observed.get_mut(root)
                && saved
                    .keys()
                    .any(|path| selected_skill(only, path) && !self.scanner.excluded.matches(path))
            {
                Arc::make_mut(&mut old).extend(Arc::make_mut(saved).extract_if(.., |path, _| {
                    selected_skill(only, path) && !self.scanner.excluded.matches(path)
                }));
            }
            let scan = self
                .scanner
                .scan_for(root, &self.objects, &self.ledger.catalog, &old, only)
                .with_context(|| msg("error.check_root").with(root.display()))?;
            let actor =
                blake3::hash(format!("{}:{}", self.ledger.device, root.display()).as_bytes())
                    .to_hex()
                    .to_string();
            // 除外前の観測は現存するファイルの比較にだけ使い、不在を削除にしない。
            let restored = !Arc::ptr_eq(&old, &active);
            for (name, before, current) in observation_pairs(&active, &scan.files) {
                let skill = name.split('/').next().unwrap();
                ensure!(
                    scan.skipped.is_empty() || !scan.skipped.contains(&skill.to_lowercase()),
                    msg("error.skill_link").with(name)
                );
                let before = if restored { old.get(name) } else { before };
                if current == before || held.contains(skill) {
                    continue;
                }
                let parent = self.ledger.catalog.get(name);
                let synced = parent.and_then(|p| p.value.as_ref());
                if self
                    .scanner
                    .matches_target(&self.objects, &mut digests, current, synced)
                {
                    continue;
                }
                // 除外中に追加した同期先では、ほかのスキルだけに観測がある。
                // 削除後の再作成は、新しい同期先で初めて見た場合だけ初回コピーとする。
                if before.is_none()
                    && let (Some(previous), Some(blob)) = (parent, current)
                    && (attached
                        || deferred.is_some_and(|skills| skills.contains(skill))
                        || previous.value.is_some())
                {
                    if previous.value.is_some() && !previous.is_import() {
                        // 編集済みの版が優先されるときは初回コピーの時計を配信しない。
                        Arc::make_mut(&mut next.history).push(Backup {
                            path: name.clone(),
                            blob: blob.clone(),
                            when: crate::model::now(),
                            conflict: true,
                            reason: Some(ReviewReason::Import),
                            merged: false,
                            skill: None,
                        });
                    } else {
                        // 外した同期先を再追加しても、以前の版番号を再利用しない。
                        let writer = if previous.clock.contains_key(&actor) {
                            random_key()?
                        } else {
                            actor.clone()
                        };
                        let mut import =
                            Version::edit(None, &writer, Some(blob.clone()), Some(name))?;
                        import.modified = scan.modified.get(name).copied();
                        next.merge(
                            name,
                            import,
                            &self.objects,
                            &self.scanner.excluded,
                            &mut digests,
                        )?;
                    }
                    continue;
                }
                let based_on_synced = digests
                    .equivalent(&self.objects, before, synced)
                    .then_some(name.as_str());
                let mut edit = Version::edit(parent, &actor, current.cloned(), based_on_synced)?;
                if before.is_some() && based_on_synced.is_none() {
                    // 書き込みの中断後は、台帳だけが先の版に進んでいることがある。
                    // この同期先が見ていない変更は引き継がず、並行した編集として扱う。
                    edit.clock.retain(|writer, _| writer == &actor);
                }
                edit.modified = scan.modified.get(name).copied();
                next.merge(
                    name,
                    edit,
                    &self.objects,
                    &self.scanner.excluded,
                    &mut digests,
                )?;
            }
            self.skipped += scan.skipped.len();
            if only.is_none() {
                next.observed.insert(root.clone(), scan.files.clone());
            } else if active != scan.files {
                let files = Arc::make_mut(next.observed.get_mut(root).unwrap());
                for path in active.keys() {
                    files.remove(path);
                }
                files.extend(
                    scan.files
                        .iter()
                        .map(|(path, blob)| (path.clone(), blob.clone())),
                );
            }
            scans.push(scan);
        }
        next.suspended_observed.retain(|_, files| !files.is_empty());
        next.suspended_imports.retain(|_, skills| {
            skills.retain(|skill| {
                !selected_skill(only, skill) || self.scanner.excluded.matches(skill)
            });
            !skills.is_empty()
        });
        self.scanner
            .prune(next.observed.values().map(|files| files.len()).sum());
        let remote: Vec<_> = remote.into_iter().collect();
        for &(_, incoming, _) in &remote {
            validate(incoming)?;
            for (path, version) in incoming {
                if !self.scanner.excluded.matches(path)
                    && !held.contains(path.split('/').next().unwrap())
                {
                    next.merge(
                        path,
                        version.clone(),
                        &self.objects,
                        &self.scanner.excluded,
                        &mut digests,
                    )?;
                }
            }
        }
        self.refresh_pending(&mut next, &scans, &remote)?;
        self.group_conflicts(&mut next, &scans, &remote, &mut digests)?;
        if let Some(request) = restore {
            self.restore(&mut next, request)?;
        }
        validate_if_changed(&mut self.validated_catalog, &next.catalog)?;
        let catalog_changed = !Arc::ptr_eq(&self.ledger.catalog, &next.catalog);
        let mut removed = Vec::new();
        if catalog_changed {
            removed.extend(self.ledger.catalog.iter().filter_map(|(p, v)| {
                (v.value.is_some() && next.catalog[p].value.is_none()).then_some(p)
            }));
        }
        // 初回同期の保留中は、ローカルのファイルがカタログに未登録でも
        // 一括削除の件数に含める。
        if !held.is_empty() {
            for scan in &scans {
                removed.extend(scan.files.keys().filter(|path| {
                    held.contains(path.split('/').next().unwrap())
                        && next
                            .catalog
                            .get(*path)
                            .is_some_and(|v| v.value.is_none() && v.chosen)
                }));
            }
            removed.sort_unstable();
            removed.dedup();
        }
        if removed.len() >= 10
            && removed.len() * 5
                > self
                    .ledger
                    .catalog
                    .values()
                    .filter(|v| v.value.is_some())
                    .count()
        {
            let token = deletion_token(&removed)?;
            if approval != Some(&token) {
                self.pending_delete = Some((token, removed.len()));
                anyhow::bail!(msg("error.mass_delete"));
            }
        }
        // 反映予定のカタログと書き込み前の状態を一緒に記録する。
        // 書き込みの途中で停止しても次のスキャンで復旧できる。
        let mut operation = catalog_changed.then(|| self.scanner.activity.begin());
        // 保存しなかった世代には前回の差分が残り得る。追記せず台帳全体で確定する。
        let mut applied = self
            .commit(next)?
            .then(|| observations::Applied::new(&self.ledger));
        let mut finished = self.ledger.clone();
        let waiting: BTreeSet<_> = self.ledger.pending().map(|s| s.name.as_str()).collect();
        let mut changed = 0;
        for (root, scan) in self.roots.iter().zip(scans) {
            let observed = finished.observed.get_mut(root).unwrap();
            // 新規作成中に中断しても、補助ファイルだけの管理外フォルダを残さない。
            // 先に書いたマーカーは通常の巡回時に反映済みと判定される。
            let targets = self
                .ledger
                .catalog
                .iter()
                .filter(|(path, _)| selected_skill(only, path));
            let new_markers = targets.clone().filter(|(name, version)| {
                version.value.is_some()
                    && marker_name(name).is_some()
                    && !scan.files.contains_key(*name)
            });
            for (name, version) in new_markers.chain(targets) {
                let skill = name.split('/').next().unwrap();
                if waiting.contains(skill)
                    || (!scan.skipped.is_empty() && scan.skipped.contains(&skill.to_lowercase()))
                {
                    continue;
                }
                // 親フォルダの置き換えで削除済みの子ファイルを再度処理しない。
                let current = observed.get(name);
                let target = version.value.as_ref();
                if self
                    .scanner
                    .matches_target(&self.objects, &mut digests, current, target)
                {
                    continue;
                }
                operation.get_or_insert_with(|| self.scanner.activity.begin());
                let count = install(
                    &scan.paths,
                    &self.objects,
                    name,
                    Arc::make_mut(observed),
                    &self.ledger.catalog,
                )
                .with_context(|| msg("error.write_pending").with(name))?;
                changed += count;
                // 親の置換に伴う子の削除や大文字小文字の変更も、全体保存なら漏れない。
                if let Some(record) = &mut applied
                    && (count != 1 || !record.record_install(root, name))
                {
                    applied = None;
                }
            }
        }
        if changed > 0 {
            if let Some(record) = applied {
                record.save(&self.data)?;
                self.ledger = finished;
            } else {
                self.commit(finished)?;
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod archive_tests {
    use super::*;
    use crate::model::{Blob, SkillConflict, SkillCopy, Source};

    #[test]
    fn archive_retry_preserves_history_and_pending_conflicts() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("data");
        let mut engine = Engine::open(&data, &[temp.path().join("root")])?;
        let mut history: Vec<_> = (0..2049)
            .map(|when| Backup {
                path: format!("skill-{when}/SKILL.md"),
                blob: Blob {
                    hash: "a".repeat(64),
                    size: 1,
                    executable: false,
                },
                when,
                conflict: false,
                reason: None,
                merged: false,
                skill: None,
            })
            .collect();
        let first = &mut history[0];
        first.conflict = true;
        first.skill = Some(Arc::new(SkillConflict {
            id: "b".repeat(64),
            name: "skill-0".into(),
            copies: vec![SkillCopy {
                source: Source::Synced,
                files: [(first.path.clone(), first.blob.clone())].into(),
                modified: Default::default(),
            }],
            selected: None,
            pending: Some(Catalog::new()),
        }));

        let mut next = engine.ledger.clone();
        next.history = Arc::new(history[..2048].to_vec());
        engine.commit(next.clone())?;
        let previous = engine.ledger.clone();
        next.history = Arc::new(history);

        // 従来の JSON とファイル名を求め、永続化する段階で失敗させる。
        let archive = data.join("archive");
        let expected = serde_json::to_vec(&next.history[1..1025])?;
        let path = archive.join(format!("{}.json", blake3::hash(&expected)));
        fs::create_dir_all(&path)?;
        assert!(engine.commit(next.clone()).is_err());
        assert!(engine.ledger == previous);
        assert!(read_ledger(&data)? == Some(previous));
        assert_eq!(fs::read_dir(&archive)?.count(), 1);

        fs::rename(&path, data.join("blocked"))?;
        engine.commit(next.clone())?;
        engine.commit(next.clone())?;
        assert_eq!(fs::read_dir(&archive)?.count(), 1);
        assert_eq!(fs::read(path)?, expected);
        let saved = read_ledger(&data)?.unwrap();
        assert!(saved == engine.ledger);
        assert_eq!(saved.history[0], next.history[0]);
        assert_eq!(saved.history[1..], next.history[1025..]);
        Ok(())
    }
}
