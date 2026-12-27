use super::{Ledger, random_key, save_json};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

const RECORD: &str = "observations.json";
const MAX_RECORD_BYTES: usize = 64 * 1024;

// 台帳を置き換えるたびに世代を変える。前回の反映結果は台帳に取り込み済みなので、
// 古い差分がディスクに残っても再適用しない。削除の取り消しでも世代を戻さない。
pub(super) fn save_ledger(file: &Path, ledger: &mut Ledger) -> Result<()> {
    let previous = std::mem::replace(&mut ledger.observation_generation, random_key()?);
    if let Err(error) = save_json(file, ledger) {
        ledger.observation_generation = previous;
        return Err(error);
    }
    #[cfg(test)]
    tests::WRITES.update(|(full, delta)| (full + 1, delta));
    Ok(())
}

// 反映した値と削除の区別は、同じ世代のカタログから復元できる。
#[derive(Serialize, Deserialize)]
pub(super) struct Applied {
    generation: String,
    paths: Vec<(PathBuf, String)>,
    #[serde(skip)]
    remaining: usize,
}

impl Applied {
    pub(super) fn new(ledger: &Ledger) -> Self {
        Self {
            generation: ledger.observation_generation.clone(),
            paths: Vec::new(),
            // 世代 ID と JSON の外枠を先に確保する。
            remaining: MAX_RECORD_BYTES - 128,
        }
    }

    pub(super) fn record_install(&mut self, root: &Path, path: &str) -> bool {
        // JSON では制御文字 1 バイトが最大 6 バイトになる。区切り文字も数える。
        let bytes = 8 + 6 * (root.as_os_str().len() + path.len());
        if bytes > self.remaining {
            return false;
        }
        self.remaining -= bytes;
        self.paths.push((root.to_owned(), path.to_owned()));
        true
    }

    pub(super) fn save(&self, data: &Path) -> Result<()> {
        save_json(&data.join(RECORD), self)?;
        #[cfg(test)]
        tests::WRITES.update(|(full, delta)| (full, delta + 1));
        Ok(())
    }
}

pub(super) fn apply_observations(data: &Path, ledger: &mut Ledger) -> Result<()> {
    if ledger.observation_generation.is_empty() {
        return Ok(());
    }
    let file = match fs::File::open(data.join(RECORD)) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    // 不完全な差分は一部だけ反映せず、反映前に保存した台帳から再開する。
    if bytes.len() > MAX_RECORD_BYTES {
        return Ok(());
    }
    let Ok(applied) = serde_json::from_slice::<Applied>(&bytes) else {
        return Ok(());
    };
    if applied.generation != ledger.observation_generation
        || !applied.paths.iter().all(|(root, path)| {
            ledger.observed.contains_key(root) && ledger.catalog.contains_key(path)
        })
    {
        return Ok(());
    }
    for (root, path) in applied.paths {
        let files = Arc::make_mut(ledger.observed.get_mut(&root).unwrap());
        if let Some(blob) = &ledger.catalog[&path].value {
            files.insert(path, blob.clone());
        } else {
            files.remove(&path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, read_ledger};
    use std::cell::Cell;
    use tempfile::tempdir;

    thread_local! {
        pub(super) static WRITES: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }

    const MARKER: &str = "review/SKILL.md";

    fn setup() -> Result<(tempfile::TempDir, Engine)> {
        let dir = tempdir()?;
        let root = dir.path().canonicalize()?;
        let roots = [root.join("a"), root.join("b")];
        let mut engine = Engine::open(&dir.path().join("data"), &roots)?;
        fs::create_dir(engine.roots[0].join("review"))?;
        fs::write(engine.roots[0].join(MARKER), "first")?;
        assert_eq!(engine.reconcile(&[], None, None)?, 1);
        Ok((dir, engine))
    }

    fn base(engine: &Engine) -> Result<Ledger> {
        Ok(serde_json::from_slice(&fs::read(
            engine.data.join("ledger.json"),
        )?)?)
    }

    #[test]
    fn edits_and_deletion_save_one_ledger_and_one_bounded_record() -> Result<()> {
        let (_dir, mut engine) = setup()?;
        let record = engine.data.join(RECORD);
        let roots = engine.roots.clone();
        for (side, text) in [(1, Some("second")), (0, Some("third")), (1, None)] {
            let previous = engine.ledger.clone();
            let file = roots[side].join(MARKER);
            match text {
                Some(content) => fs::write(file, content)?,
                None => fs::remove_file(file)?,
            }
            WRITES.set((0, 0));
            engine.scanner.invalidate();
            assert_eq!(engine.reconcile(&[], None, None)?, 1);
            assert_eq!(WRITES.get(), (1, 1));
            assert!(fs::metadata(&record)?.len() <= MAX_RECORD_BYTES as u64);
            let before = base(&engine)?;
            assert_ne!(
                before.observation_generation,
                previous.observation_generation
            );
            assert_eq!(
                before.observed[&roots[1 - side]],
                previous.observed[&roots[1 - side]]
            );
            assert!(before.observed != engine.ledger.observed);
            assert!(read_ledger(&engine.data)?.unwrap() == engine.ledger);

            WRITES.set((0, 0));
            engine = Engine::open(&engine.data, &roots)?;
            assert_eq!(engine.reconcile(&[], None, None)?, 0);
            assert_eq!(WRITES.get(), (0, 0));
        }
        Ok(())
    }

    #[test]
    fn old_record_cannot_mark_an_interrupted_install_as_complete() -> Result<()> {
        let (_dir, mut engine) = setup()?;
        let roots = engine.roots.clone();
        let original = engine.ledger.observed[&roots[1]].clone();
        let blocked = roots[1].join("review/B");
        fs::create_dir(&blocked)?;
        fs::write(roots[0].join("review/A"), "installed")?;
        fs::write(roots[0].join("review/B"), "blocked")?;
        fs::write(roots[0].join(MARKER), "first edit")?;
        engine.scanner.invalidate();
        assert!(engine.reconcile(&[], None, None).is_err());
        assert_eq!(fs::read(roots[1].join("review/A"))?, b"installed");
        let pending = read_ledger(&engine.data)?.unwrap();
        assert_eq!(pending.observed[&roots[1]], original);
        assert!(pending == base(&engine)?);

        fs::remove_dir(blocked)?;
        fs::write(roots[1].join(MARKER), "independent edit")?;
        engine = Engine::open(&engine.data, &roots)?;
        engine.reconcile(&[], None, None)?;
        assert!(engine.ledger.pending().any(|event| event.name == "review"));
        assert_eq!(fs::read(roots[0].join(MARKER))?, b"first edit");
        assert_eq!(fs::read(roots[1].join(MARKER))?, b"independent edit");
        assert!(read_ledger(&engine.data)?.unwrap() == engine.ledger);
        Ok(())
    }

    #[test]
    fn failed_record_replacement_keeps_the_pre_install_ledger() -> Result<()> {
        let (dir, mut engine) = setup()?;
        let record = engine.data.join(RECORD);
        let old = dir.path().join("old");
        fs::rename(&record, &old)?;
        fs::create_dir(&record)?;
        fs::write(engine.roots[0].join(MARKER), "installed")?;
        engine.scanner.invalidate();
        assert!(engine.reconcile(&[], None, None).is_err());
        assert_eq!(fs::read(engine.roots[1].join(MARKER))?, b"installed");
        assert!(engine.ledger == base(&engine)?);
        fs::remove_dir(&record)?;
        fs::rename(old, record)?;
        let history = engine.ledger.history.clone();
        engine = Engine::open(&engine.data, &engine.roots)?;
        assert_eq!(engine.reconcile(&[], None, None)?, 0);
        assert_eq!(engine.ledger.history, history);
        assert!(read_ledger(&engine.data)?.unwrap() == engine.ledger);
        Ok(())
    }

    #[test]
    fn legacy_ledgers_ignore_records_until_the_next_save() -> Result<()> {
        let (_dir, mut engine) = setup()?;
        let mut old = base(&engine)?;
        old.observation_generation.clear();
        let file = engine.data.join("ledger.json");
        save_json(&file, &old)?;
        assert!(read_ledger(&engine.data)?.unwrap() == old);
        engine = Engine::open(&engine.data, &engine.roots)?;
        assert_eq!(engine.reconcile(&[], None, None)?, 0);
        assert!(!engine.ledger.observation_generation.is_empty());
        assert_eq!(
            engine.ledger.observed[&engine.roots[0]],
            engine.ledger.observed[&engine.roots[1]]
        );
        Ok(())
    }

    #[test]
    fn invalid_records_never_apply_a_partial_update() -> Result<()> {
        let (_dir, engine) = setup()?;
        let before = base(&engine)?;
        let record = engine.data.join(RECORD);
        let mut applied: Applied = serde_json::from_slice(&fs::read(&record)?)?;
        assert!(before.observed != engine.ledger.observed);
        applied
            .paths
            .push((engine.roots[0].clone(), "unknown/SKILL.md".into()));
        save_json(&record, &applied)?;
        assert!(read_ledger(&engine.data)?.unwrap() == before);
        fs::write(&record, b"{")?;
        assert!(read_ledger(&engine.data)?.unwrap() == before);
        applied.paths.pop();
        let mut oversized = serde_json::to_vec(&applied)?;
        oversized.resize(MAX_RECORD_BYTES + 1, b' ');
        fs::write(&record, oversized)?;
        assert!(read_ledger(&engine.data)?.unwrap() == before);
        Ok(())
    }

    #[test]
    fn rollback_saves_completed_observations_under_a_fresh_generation() -> Result<()> {
        let (_dir, engine) = setup()?;
        let file = engine.data.join("ledger.json");
        let mut previous = engine.ledger.clone();
        let mut removed = previous.clone();
        removed.observed.clear();
        assert!(save_ledger(&engine.data.join("objects"), &mut removed).is_err());
        assert_eq!(
            removed.observation_generation,
            previous.observation_generation
        );
        assert!(read_ledger(&engine.data)?.unwrap() == previous);
        save_ledger(&file, &mut removed)?;
        assert!(read_ledger(&engine.data)?.unwrap() == removed);
        save_ledger(&file, &mut previous)?;
        assert_ne!(
            previous.observation_generation,
            engine.ledger.observation_generation
        );
        assert_eq!(previous.observed, engine.ledger.observed);
        assert!(read_ledger(&engine.data)?.unwrap() == previous);
        Ok(())
    }

    #[test]
    fn large_installs_fall_back_to_a_complete_ledger() -> Result<()> {
        let (_dir, mut engine) = setup()?;
        let old = fs::read(engine.data.join(RECORD))?;
        for index in 0..128 {
            let name = format!("review/{index}-{}", "x".repeat(100));
            fs::write(engine.roots[0].join(name), "helper")?;
        }
        WRITES.set((0, 0));
        assert_eq!(engine.reconcile(&[], None, None)?, 128);
        assert_eq!(WRITES.get(), (2, 0));
        assert_eq!(fs::read(engine.data.join(RECORD))?, old);
        assert!(base(&engine)? == engine.ledger);
        assert!(read_ledger(&engine.data)?.unwrap() == engine.ledger);
        Ok(())
    }
}
