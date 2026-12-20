use super::*;
use crate::{
    model::{Blob, SkillConflict, Source, skill_files},
    storage::{Scan, check_path, marker_name, verify_object},
};
use std::collections::BTreeMap;

impl Engine {
    // Group only this reconciliation's conflicts. Timestamps are neither
    // unique nor reliable boundaries between two edits to the same skill.
    pub(super) fn group_conflicts(
        &self,
        next: &mut Ledger,
        scans: &[Scan],
        remote: &[(&str, &Catalog)],
    ) -> Result<()> {
        let start = self.ledger.history.len();
        if !next.history[start..].iter().any(|b| b.conflict) {
            return Ok(());
        }
        let history = Arc::make_mut(&mut next.history);
        let mut groups = BTreeMap::new();
        for entry in history.split_off(start) {
            if entry.conflict {
                let (name, _) = entry
                    .path
                    .split_once('/')
                    .context(msg("error.invalid_file"))?;
                groups.insert(name.to_owned(), entry);
            } else {
                history.push(entry);
            }
        }
        for (name, mut entry) in groups {
            let marker = format!("{name}/SKILL.md");
            let prefix = format!("{name}/");
            let mut event = SkillConflict {
                id: random_key()?,
                name,
                copies: Vec::new(),
                selected: None,
            };
            // Capture each complete input before installs. Never reconstruct
            // either side from the per-file winners in the merged catalog.
            for (root, scan) in self.roots.iter().zip(scans) {
                let observed = self.ledger.observed.get(root);
                if !scan.files.contains_key(&marker)
                    && !observed.is_some_and(|old| old.contains_key(&marker))
                {
                    continue;
                }
                let files = scan
                    .files
                    .range(prefix.clone()..)
                    .take_while(|(p, _)| p.starts_with(&prefix))
                    .map(|(p, b)| (p.clone(), b.clone()))
                    .collect();
                event.add(Source::Folder(root.clone()), files);
            }
            for &(computer, catalog) in remote {
                if catalog.contains_key(&marker) {
                    event.add(
                        Source::Computer(computer.to_owned()),
                        skill_files(catalog, &event.name),
                    );
                }
            }
            // The prior catalog can be the only other copy when the user
            // replaces all attached folders at once.
            if event.copies.len() < 2 && self.ledger.catalog.contains_key(&marker) {
                event.add(
                    Source::Synced,
                    skill_files(&self.ledger.catalog, &event.name),
                );
            }
            entry.skill = Some(Arc::new(event));
            history.push(entry);
        }
        Ok(())
    }

    fn check_saved_file(&self, path: &str, blob: &Blob) -> Result<()> {
        check_path(path)?;
        let excluded = &self.scanner.excluded;
        ensure!(!excluded.matches(path), msg("error.excluded_restore"));
        verify_object(&self.objects, blob)?;
        if let Some(name) = marker_name(path)
            && excluded.checks_body(name)
        {
            let file = fs::File::open(self.objects.join(&blob.hash))?;
            ensure!(
                excluded.body_match(file)?.is_none(),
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
                self.check_saved_file(&backup.path, &backup.blob)?;
                let edit = Version::edit(
                    next.catalog.get(&backup.path),
                    &next.device,
                    Some(backup.blob.clone()),
                    None,
                )?;
                return next.merge(&backup.path, edit, &self.objects, excluded);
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
        let paths: BTreeSet<_> = current.keys().chain(copy.files.keys()).collect();
        for path in paths {
            let target = copy.files.get(path);
            if current.get(path) != target {
                let edit =
                    Version::edit(next.catalog.get(path), &next.device, target.cloned(), None)?;
                Arc::make_mut(&mut next.catalog).insert(path.clone(), edit);
            }
        }
        // Keep the previous complete result too, including any clean merges
        // and subsequent edits, so the choice can be undone in one step.
        let history = Arc::make_mut(&mut next.history);
        let mut entry = history.remove(pos);
        let saved = Arc::make_mut(entry.skill.as_mut().unwrap());
        saved.add(Source::BeforeChoice, current);
        saved.selected = Some(index);
        history.push(entry);
        Ok(())
    }
}
