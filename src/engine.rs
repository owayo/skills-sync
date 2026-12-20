use crate::i18n::msg;
use anyhow::{Context, Result, ensure};
use std::sync::Arc;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use crate::{
    model::{
        Backup, Catalog, ConflictMode, Exclusions, Ledger, Restore, ReviewReason, Version,
        random_key, text, valid_hash, validate,
    },
    storage::{
        Scanner, check_root, excluded_path, install, management::Removal, remove_excluded,
        save_json,
    },
};

mod conflicts;

pub struct Engine {
    pub data: PathBuf,
    pub objects: PathBuf,
    pub roots: Vec<PathBuf>,
    pub ledger: Ledger,
    pub scanner: Scanner,
    pub skipped: usize,
    pub conflict_mode: ConflictMode,
    pub pending_delete: Option<(String, usize)>,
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

fn archive_backups(data: &Path, entries: &[Backup]) -> Result<()> {
    let archive = data.join("archive");
    fs::create_dir_all(&archive)?;
    let id = blake3::hash(&serde_json::to_vec(entries)?);
    save_json(&archive.join(format!("{id}.json")), &entries)
}

// Drop both sides of the comparison together so a newly excluded path never
// becomes a deletion. Keep its backup data outside the list of restore actions.
fn detach_excluded(data: &Path, ledger: &mut Ledger) -> Result<bool> {
    let mut changed = remove_excluded(Arc::make_mut(&mut ledger.catalog));
    changed |= remove_excluded(Arc::make_mut(&mut ledger.suspended));
    for files in ledger.observed.values_mut() {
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

// Retain the version clocks privately while excluded. Forget each mirror's
// observations so that missing files are not interpreted as edits on resume.
fn apply_exclusions(ledger: &mut Ledger, excluded: &Exclusions) -> bool {
    if excluded.is_empty() && ledger.suspended.is_empty() {
        return false;
    }
    let catalog = Arc::make_mut(&mut ledger.catalog);
    let suspended = Arc::make_mut(&mut ledger.suspended);
    let before = catalog.len();
    catalog.extend(suspended.extract_if(.., |path, _| !excluded.matches(path)));
    let restored = catalog.len() != before;
    suspended.extend(catalog.extract_if(.., |path, _| excluded.matches(path)));
    let mut changed = restored || catalog.len() != before;
    for files in ledger.observed.values_mut() {
        let before = files.len();
        Arc::make_mut(files).retain(|path, _| !excluded.matches(path));
        changed |= before != files.len();
    }
    changed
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
        let mut ledger: Ledger = if file.try_exists()? {
            serde_json::from_reader(std::io::BufReader::new(fs::File::open(&file)?))?
        } else {
            Ledger {
                device: random_key()?,
                ..Default::default()
            }
        };
        ensure!(valid_hash(&ledger.device), msg("error.device_id"));
        let mut detached = detach_excluded(data, &mut ledger)?;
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
        let mut scanner = Scanner::default();
        scanner
            .bodies
            .resolve_rules(&roots, &mut excluded, Some((&ledger, &objects)))?;
        detached |= apply_exclusions(&mut ledger, &excluded);
        validate(&ledger.catalog)?;
        // Removing a destination only detaches its observation. It must never
        // turn files in that folder into deletions on the other destinations.
        if detached || ledger.bindings != bindings {
            ledger.observed.retain(|root, _| roots.contains(root));
            ledger.bindings = bindings;
            save_json(&file, &ledger)?;
        }
        let base = data.canonicalize()?;
        ensure!(
            roots
                .iter()
                .all(|p| !base.starts_with(p) && !p.starts_with(&base)),
            msg("error.storage_overlap")
        );
        scanner.excluded = excluded;
        Ok(Self {
            data: data.to_path_buf(),
            objects,
            roots,
            ledger,
            scanner,
            skipped: 0,
            conflict_mode: ConflictMode::default(),
            pending_delete: None,
        })
    }

    fn commit(&mut self, mut next: Ledger) -> Result<()> {
        // Keep the active index bounded without discarding older backup data.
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
            // Unresolved choices are live state, even on a busy device.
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
        if self.ledger != next {
            save_json(&self.data.join("ledger.json"), &next)?;
            self.ledger = next;
        }
        Ok(())
    }

    // Confirm only the live files in the selected skills. Other deletions
    // discovered on the next scan must still pass the normal volume guard.
    pub fn remove_skills(&self, request: &Removal) -> Result<String> {
        ensure!(self.pending_delete.is_none(), msg("error.pending"));
        ensure!(
            canonical_roots(&request.roots, false)? == self.roots,
            msg("error.roots_changed")
        );
        let keys = request.keys();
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
        request.move_to_trash()?;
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

    // Compare every mirror to its own last observation. New, empty mirrors
    // therefore contribute no deletions. No wall-clock time enters resolution.
    pub fn reconcile_sources<'a>(
        &mut self,
        remote: impl IntoIterator<Item = (&'a str, &'a Catalog, ConflictMode)>,
        restore: Option<&Restore>,
        approval: Option<&str>,
    ) -> Result<usize> {
        self.pending_delete = None;
        if restore.is_some() {
            self.scanner.invalidate();
        }
        if self.scanner.excluded.has_body_rules() {
            // Check every mirror before comparing any files with their previous
            // versions. A match in one folder protects the other copies too.
            let mut excluded = self.scanner.excluded.clone();
            self.scanner.bodies.resolve_rules(
                &self.roots,
                &mut excluded,
                Some((&self.ledger, &self.objects)),
            )?;
            if excluded.body_hits != self.scanner.excluded.body_hits {
                let mut updated = self.ledger.clone();
                apply_exclusions(&mut updated, &excluded);
                validate(&updated.catalog)?;
                self.commit(updated)?;
                self.scanner.excluded = excluded;
            }
        }
        let mut next = self.ledger.clone();
        let held: BTreeSet<_> = self.ledger.pending().map(|s| s.name.as_str()).collect();
        let mut scans = Vec::new();
        self.skipped = 0;
        for root in &self.roots {
            let attached = !self.ledger.observed.contains_key(root);
            let old = self.ledger.observed.get(root).cloned().unwrap_or_default();
            let scan = self
                .scanner
                .scan(root, &self.objects, &self.ledger.catalog, &old)
                .with_context(|| msg("error.check_root").with(root.display()))?;
            let actor =
                blake3::hash(format!("{}:{}", self.ledger.device, root.display()).as_bytes())
                    .to_hex()
                    .to_string();
            let names: BTreeSet<_> = scan.files.keys().chain(old.keys()).collect();
            for name in names {
                let current = scan.files.get(name);
                let parent = self.ledger.catalog.get(name);
                let skill = name.split('/').next().unwrap().to_lowercase();
                ensure!(
                    !scan.skipped.contains(&skill),
                    msg("error.skill_link").with(name)
                );
                if held.contains(name.split('/').next().unwrap()) {
                    continue;
                }
                let synced = parent.and_then(|p| p.value.as_ref());
                if current == old.get(name)
                    || self.scanner.matches_target(&self.objects, current, synced)
                {
                    continue;
                }
                // A newly attached folder never observed the catalog version.
                // Its pre-existing copy must not masquerade as a later edit.
                if attached
                    && synced.is_some()
                    && let Some(blob) = current
                {
                    Arc::make_mut(&mut next.history).push(Backup {
                        path: name.clone(),
                        blob: blob.clone(),
                        when: crate::model::now(),
                        conflict: true,
                        reason: Some(ReviewReason::Import),
                        merged: false,
                        skill: None,
                    });
                    continue;
                }
                let based_on_synced =
                    text::equivalent(&self.objects, old.get(name), synced).then_some(name.as_str());
                let mut edit = Version::edit(parent, &actor, current.cloned(), based_on_synced)?;
                edit.modified = scan.modified.get(name).copied();
                next.merge(name, edit, &self.objects, &self.scanner.excluded)?;
            }
            self.skipped += scan.skipped.len();
            next.observed.insert(root.clone(), scan.files.clone());
            scans.push(scan);
        }
        self.scanner
            .prune(scans.iter().map(|s| s.files.len()).sum());
        let remote: Vec<_> = remote.into_iter().collect();
        for &(_, incoming, _) in &remote {
            validate(incoming)?;
            for (path, version) in incoming {
                if !self.scanner.excluded.matches(path)
                    && !held.contains(path.split('/').next().unwrap())
                {
                    next.merge(path, version.clone(), &self.objects, &self.scanner.excluded)?;
                }
            }
        }
        self.refresh_pending(&mut next, &scans, &remote)?;
        self.group_conflicts(&mut next, &scans, &remote)?;
        if let Some(request) = restore {
            self.restore(&mut next, request)?;
        }
        validate(&next.catalog)?;
        let mut removed: Vec<_> = self
            .ledger
            .catalog
            .iter()
            .filter_map(|(p, v)| {
                (v.value.is_some() && next.catalog[p].value.is_none()).then_some(p)
            })
            .collect();
        // During a first-sync hold, local files may never have entered
        // the public catalog. Include them in the bulk-deletion guard.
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
        let active = self
            .ledger
            .catalog
            .values()
            .filter(|v| v.value.is_some())
            .count();
        if removed.len() >= 10 && removed.len() * 5 > active {
            let token = deletion_token(&removed)?;
            if approval != Some(&token) {
                self.pending_delete = Some((token, removed.len()));
                anyhow::bail!(msg("error.mass_delete"));
            }
        }
        // Journal the desired catalog and pre-write observations together.
        // A crash between any two installs can be repaired on the next scan.
        let mut operation = (!Arc::ptr_eq(&self.ledger.catalog, &next.catalog))
            .then(|| self.scanner.activity.begin());
        self.commit(next)?;
        let mut finished = self.ledger.clone();
        let waiting: BTreeSet<_> = self.ledger.pending().map(|s| s.name.as_str()).collect();
        let mut changed = 0;
        for (root, scan) in self.roots.iter().zip(scans) {
            let observed = finished.observed.get_mut(root).unwrap();
            for (name, version) in self.ledger.catalog.iter() {
                if waiting.contains(name.split('/').next().unwrap())
                    || scan
                        .skipped
                        .contains(&name.split('/').next().unwrap().to_lowercase())
                {
                    continue;
                }
                let current = scan.files.get(name);
                let target = version.value.as_ref();
                if self.scanner.matches_target(&self.objects, current, target) {
                    continue;
                }
                operation.get_or_insert_with(|| self.scanner.activity.begin());
                install(root, &self.objects, name, current, target)
                    .with_context(|| msg("error.write_pending").with(name))?;
                let observed = Arc::make_mut(observed);
                match target {
                    Some(blob) => {
                        observed.insert(name.clone(), blob.clone());
                    }
                    None => {
                        observed.remove(name);
                    }
                }
                changed += 1;
            }
        }
        self.commit(finished)?;
        Ok(changed)
    }
}
