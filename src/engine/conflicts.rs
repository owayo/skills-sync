use super::*;
use crate::{
    model::{Blob, SkillConflict, Source, Tree, skill_files, skill_range, skill_times},
    storage::{Scan, check_path, marker_name, verify_object},
};
use std::collections::BTreeMap;

type Peer<'a> = (&'a str, &'a Catalog, ConflictMode);

fn effective_mode(local: ConflictMode, name: &str, remote: &[Peer<'_>]) -> ConflictMode {
    let marker = format!("{name}/SKILL.md");
    remote
        .iter()
        .filter(|(_, catalog, _)| catalog.contains_key(&marker))
        .fold(local, |mode, (_, _, requested)| mode.max(*requested))
}

fn file_count(catalog: &Catalog, name: &str) -> usize {
    catalog
        .range(skill_range(name))
        .filter(|(_, version)| version.value.is_some())
        .count()
}

impl Engine {
    fn folder_copy(&self, event: &mut SkillConflict, root: &Path, scan: &Scan) {
        let files: Tree = scan
            .files
            .range(skill_range(&event.name))
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect();
        let modified = files
            .iter()
            .filter_map(|(path, blob)| {
                let time = match self.ledger.catalog.get(path) {
                    Some(v) if v.value.as_ref() == Some(blob) => v.modified,
                    _ => scan.modified.get(path).copied(),
                };
                Some((path.clone(), time?))
            })
            .collect();
        event.add(
            &self.objects,
            Source::Folder(root.to_owned()),
            files,
            modified,
        );
    }

    fn catalog_copy(&self, event: &mut SkillConflict, source: Source, catalog: &Catalog) {
        event.add(
            &self.objects,
            source,
            skill_files(catalog, &event.name),
            skill_times(catalog, &event.name),
        );
    }

    // 古いフォルダの上書きコピーは、履歴上は通常の編集でも内容が巻き戻る。
    // 書き込みや他端末への配信の前に、反映予定の内容を
    // 前回確定した版と比較する。
    fn overwrite_risk(
        &self,
        path: &str,
        after: &Version,
        digests: &mut text::Digests,
    ) -> Option<ReviewReason> {
        let before = self.ledger.catalog.get(path)?;
        let (old, new) = (before.value.as_ref()?, after.value.as_ref()?);
        let mut matches = digests.equivalent_to(&self.objects, new);
        if matches(old) {
            return None;
        }
        if before
            .modified
            .zip(after.modified)
            .is_some_and(|(a, b)| a.saturating_sub(b) >= 86_400)
        {
            return Some(ReviewReason::Older);
        }
        if marker_name(path).is_some() && old.size >= 256 && new.size <= old.size / 2 {
            return Some(ReviewReason::Shorter);
        }
        self.ledger
            .history
            .iter()
            .rev()
            .any(|entry| {
                (entry.path == path && matches(&entry.blob))
                    || entry.skill.as_ref().is_some_and(|event| {
                        event
                            .copies
                            .iter()
                            .any(|copy| copy.files.get(path).is_some_and(&mut matches))
                    })
            })
            .then_some(ReviewReason::Previous)
    }

    // 同一時刻の編集も区別できるよう、今回の同期で追加された競合だけをまとめる。
    pub(super) fn group_conflicts(
        &self,
        next: &mut Ledger,
        scans: &[Scan],
        remote: &[Peer<'_>],
        digests: &mut text::Digests,
    ) -> Result<()> {
        let start = self.ledger.history.len();
        if next.history.len() == start {
            return Ok(());
        }
        let history = Arc::make_mut(&mut next.history);
        let mut groups: BTreeMap<String, Backup> = BTreeMap::new();
        let mut checked_counts = BTreeSet::new();
        for mut entry in history.split_off(start) {
            let (name, _) = entry
                .path
                .split_once('/')
                .context(msg("error.invalid_file"))?;
            let after = &next.catalog[&entry.path];
            if !entry.conflict
                && !after.chosen
                && effective_mode(self.conflict_mode, name, remote) >= ConflictMode::Safe
            {
                entry.reason = self.overwrite_risk(&entry.path, after, digests);
                if after.value.is_none() && checked_counts.insert(name.to_owned()) {
                    let before = file_count(&self.ledger.catalog, name);
                    let remaining = file_count(&next.catalog, name);
                    // スキル全体の削除は退避と一括削除の確認で扱う。
                    if remaining > 0 && remaining <= before / 2 && before - remaining >= 2 {
                        entry.reason = Some(ReviewReason::FewerFiles);
                    }
                }
                entry.conflict = entry.reason.is_some();
            }
            if entry.conflict {
                if groups
                    .get(name)
                    .is_none_or(|saved| saved.reason < entry.reason)
                {
                    groups.insert(name.to_owned(), entry);
                }
            } else {
                history.push(entry);
            }
        }
        for (name, mut entry) in groups {
            let marker = format!("{name}/SKILL.md");
            let mut event = SkillConflict {
                id: random_key()?,
                name,
                copies: Vec::new(),
                selected: None,
                pending: None,
            };
            // ファイルごとの統合結果から元の版は復元できないため、反映前に各版を丸ごと保存する。
            for (root, scan) in self.roots.iter().zip(scans) {
                // SKILL.md の削除後も追跡する補助ファイルと、今回消えたコピーを含める。
                let range = skill_range(&event.name);
                let observed = self.ledger.observed.get(root);
                if scan.files.range(range.clone()).next().is_none()
                    && !observed.is_some_and(|old| old.range(range).next().is_some())
                {
                    continue;
                }
                self.folder_copy(&mut event, root, scan);
            }
            let mode = effective_mode(self.conflict_mode, &event.name, remote);
            let confirm = match entry.reason {
                Some(ReviewReason::UnknownOrigin | ReviewReason::Divergent) => true,
                Some(ReviewReason::DeleteEdit) | None => mode == ConflictMode::Always,
                Some(_) => mode >= ConflictMode::Safe,
            };
            for &(computer, catalog, _) in remote {
                if catalog.contains_key(&marker) {
                    self.catalog_copy(&mut event, Source::Computer(computer.to_owned()), catalog);
                }
            }
            // 同期先をすべて入れ替えると、比較できるのが前回の同期内容だけになる場合がある。
            if (confirm || event.copies.len() < 2) && self.ledger.catalog.contains_key(&marker) {
                self.catalog_copy(&mut event, Source::Synced, &self.ledger.catalog);
            }
            if confirm {
                // 選択が済むまで統合結果の時計を非公開で保持し、比較用に前回の同期内容を戻す。
                let catalog = Arc::make_mut(&mut next.catalog);
                let pending = catalog
                    .extract_if(skill_range(&event.name), |_, _| true)
                    .collect();
                catalog.extend(
                    self.ledger
                        .catalog
                        .range(skill_range(&event.name))
                        .map(|(p, v)| (p.clone(), v.clone())),
                );
                event.pending = Some(pending);
            }
            entry.skill = Some(Arc::new(event));
            history.push(entry);
        }
        Ok(())
    }

    // 再スキャンや再起動後も同じ競合に変更を取り込み、古いプレビューからの上書きを防ぐ。
    pub(super) fn refresh_pending(
        &self,
        next: &mut Ledger,
        scans: &[Scan],
        remote: &[Peer<'_>],
    ) -> Result<()> {
        for (pos, entry) in self.ledger.history.iter().enumerate() {
            let Some(original) = entry.skill.as_ref().filter(|s| s.pending.is_some()) else {
                continue;
            };
            let marker = format!("{}/SKILL.md", original.name);
            if self.scanner.excluded.matches(&marker) {
                continue;
            }
            let mut event = original.clone();
            for (root, scan) in self.roots.iter().zip(scans) {
                let previous = self.ledger.observed.get(root);
                let old = previous.map(|t| t.as_ref());
                let paths: BTreeSet<_> = std::iter::once(scan.files.as_ref())
                    .chain(old)
                    .flat_map(|tree| tree.range(skill_range(&original.name)))
                    .map(|(path, _)| path)
                    .collect();
                let mut changed = false;
                for path in paths {
                    let current = scan.files.get(path);
                    let before = old
                        .and_then(|t| t.get(path))
                        .or_else(|| self.ledger.suspended_observed.get(root)?.get(path));
                    if text::equivalent(&self.objects, before, current) {
                        continue;
                    }
                    let held = Arc::make_mut(&mut event).pending.as_mut().unwrap();
                    let edit = Version::edit(held.get(path), &next.device, current.cloned(), None)?;
                    held.insert(path.clone(), edit);
                    changed = true;
                }
                if changed {
                    self.folder_copy(Arc::make_mut(&mut event), root, scan);
                }
            }
            let mut decision = None;
            for &(computer, catalog, _) in remote {
                if !catalog.contains_key(&marker) {
                    continue;
                }
                let held = event.pending.as_ref().unwrap();
                let incoming = || catalog.range(skill_range(&original.name));
                if incoming().all(|(path, v)| {
                    held.get(path)
                        .is_some_and(|p| p.clock == v.clock || p.supersedes(v))
                }) {
                    continue;
                }
                if !held.is_empty()
                    && held.iter().all(|(path, p)| {
                        catalog
                            .get(path)
                            .is_some_and(|v| v.chosen && v.supersedes(p))
                    })
                {
                    decision = Some(catalog);
                }
                let saved = Arc::make_mut(&mut event);
                self.catalog_copy(saved, Source::Computer(computer.to_owned()), catalog);
                for (path, v) in incoming() {
                    saved
                        .pending
                        .as_mut()
                        .unwrap()
                        .entry(path.clone())
                        .and_modify(|p| p.join_clock(v))
                        .or_insert_with(|| v.clone());
                }
            }
            // 別の PC での選択は、削除を含むすべての候補より後の明示的な決定だけを受け入れる。
            let held = event.pending.as_ref().unwrap();
            if let Some(catalog) = decision.filter(|catalog| {
                held.iter().all(|(path, p)| {
                    catalog
                        .get(path)
                        .is_some_and(|v| v.chosen && v.clock == p.clock)
                })
            }) {
                let files = skill_files(catalog, &event.name);
                let saved = Arc::make_mut(&mut event);
                saved.selected = saved.copy_index(&self.objects, &files);
                for path in saved.pending.take().unwrap().into_keys() {
                    Arc::make_mut(&mut next.catalog).insert(path.clone(), catalog[&path].clone());
                }
            }
            if !Arc::ptr_eq(original, &event) {
                Arc::make_mut(&mut next.history)[pos].skill = Some(event);
            }
        }
        Ok(())
    }

    fn check_saved_file(&self, path: &str, blob: &Blob) -> Result<()> {
        check_path(path)?;
        let excluded = &self.scanner.excluded;
        ensure!(!excluded.matches(path), msg("error.excluded_restore"));
        verify_object(&self.objects, blob)?;
        if let Some((name, _)) = path.split_once('/')
            && (marker_name(path).is_some() || excluded.exclude_invisible)
            && excluded.checks_body(name)
        {
            let file = fs::File::open(self.objects.join(&blob.hash))?;
            ensure!(
                excluded.file_match(path, file)?.is_none(),
                msg("error.excluded_restore")
            );
        }
        Ok(())
    }

    pub(super) fn restore(&self, next: &mut Ledger, request: &Restore) -> Result<()> {
        let excluded = &self.scanner.excluded;
        let (event, index, expected) = match request {
            Restore::Skill {
                event,
                index,
                expected,
            } => (event, *index, expected),
            Restore::File(backup) => {
                ensure!(
                    backup.skill.is_none() && self.ledger.history.contains(backup),
                    msg("error.no_history")
                );
                ensure!(
                    !next
                        .pending()
                        .any(|s| backup.path.split('/').next() == Some(&s.name)),
                    msg("error.skill_changed")
                );
                self.check_saved_file(&backup.path, &backup.blob)?;
                let mut edit = Version::edit(
                    next.catalog.get(&backup.path),
                    &next.device,
                    Some(backup.blob.clone()),
                    None,
                )?;
                edit.chosen = true;
                return next.merge(
                    &backup.path,
                    edit,
                    &self.objects,
                    excluded,
                    &mut text::Digests::default(),
                );
            }
        };

        let pos = self
            .ledger
            .history
            .iter()
            .position(|b| b.skill.as_ref() == Some(event))
            .context(msg("error.no_history"))?;
        let copy = event.copies.get(index).context(msg("error.no_history"))?;
        let name = &event.name;
        let marker = format!("{name}/SKILL.md");
        check_path(&marker)?;
        ensure!(
            !name.contains('/')
                && self.ledger.history[pos]
                    .path
                    .split_once('/')
                    .is_some_and(|(skill, _)| skill == name),
            msg("error.invalid_file")
        );
        ensure!(!excluded.matches(&marker), msg("error.excluded_restore"));
        let current = skill_files(&next.catalog, name);
        ensure!(
            &current == expected.as_ref()
                && next.history[pos].skill.as_ref() == Some(event)
                && !next.pending().any(|s| s.name == *name && s.id != event.id)
                && !next.history[self.ledger.history.len()..]
                    .iter()
                    .any(|b| b.skill.as_ref().is_some_and(|s| s.name == *name)),
            msg("error.skill_changed")
        );
        for (path, blob) in &copy.files {
            ensure!(
                path.split_once('/').is_some_and(|(skill, _)| skill == name),
                msg("error.invalid_file")
            );
            self.check_saved_file(path, blob)?;
        }
        let before = skill_times(&next.catalog, name);
        let paths: BTreeSet<_> = current
            .keys()
            .chain(copy.files.keys())
            .chain(event.pending.iter().flat_map(|held| held.keys()))
            .collect();
        for path in paths {
            let target = copy.files.get(path);
            if event.pending.is_some() || current.get(path) != target {
                let parent = event
                    .pending
                    .as_ref()
                    .and_then(|held| held.get(path))
                    .or_else(|| next.catalog.get(path));
                let mut edit = Version::edit(parent, &next.device, target.cloned(), None)?;
                edit.modified = copy.modified.get(path).copied();
                edit.chosen = true;
                Arc::make_mut(&mut next.catalog).insert(path.clone(), edit);
            }
        }
        // 版の選択を一度で取り消せるよう、自動統合やその後の編集を含む
        // 選択前のスキル全体も残す。
        let history = Arc::make_mut(&mut next.history);
        let mut entry = history.remove(pos);
        let saved = Arc::make_mut(entry.skill.as_mut().unwrap());
        if saved.pending.take().is_none() || !current.is_empty() {
            saved.add(&self.objects, Source::BeforeChoice, current, before);
        }
        saved.selected = Some(index);
        history.push(entry);
        Ok(())
    }
}

#[test]
fn overwrite_checks_the_new_text_only_once_across_history() {
    let temp = tempfile::tempdir().unwrap();
    let mut engine = Engine::open(&temp.path().join("data"), &[temp.path().join("root")]).unwrap();
    let path = "review/SKILL.md";
    let store = |text: &str| {
        let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
        fs::write(engine.objects.join(&hash), text).unwrap();
        Blob {
            hash,
            size: text.len() as u64,
            executable: false,
        }
    };
    for i in 0..=8 {
        let edit = Version::edit(
            engine.ledger.catalog.get(path),
            "local",
            Some(store(&format!("version {i}\n"))),
            Some(path),
        )
        .unwrap();
        engine
            .ledger
            .merge(
                path,
                edit,
                &engine.objects,
                &Exclusions::default(),
                &mut text::Digests::default(),
            )
            .unwrap();
    }
    assert_eq!(engine.ledger.history.len(), 8);
    let after = Version::edit(None, "local", Some(store("version 9\n")), None).unwrap();
    text::DIGEST_READS.set(0);
    assert_eq!(
        engine.overwrite_risk(path, &after, &mut text::Digests::default()),
        None
    );
    // 履歴 8 件と現行版、新版を 1 回ずつ。
    assert_eq!(text::DIGEST_READS.get(), 10);

    // 新版がバイナリのときも、履歴の件数だけ開き直さない。
    let binary = Version::edit(None, "local", Some(store("version \0\n")), None).unwrap();
    text::DIGEST_READS.set(0);
    assert_eq!(
        engine.overwrite_risk(path, &binary, &mut text::Digests::default()),
        None
    );
    assert_eq!(text::DIGEST_READS.get(), 1);
}
