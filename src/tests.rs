use super::*;
use crate::engine::Engine;
use crate::wire::{Snapshot, Update};
use std::{
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    thread,
};
use tempfile::{TempDir, tempdir};

const MARKER: &str = "review/SKILL.md";

struct Pc {
    dir: TempDir,
    roots: Vec<PathBuf>,
    engine: Engine,
}

impl Pc {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let roots = vec![dir.path().join("claude"), dir.path().join("codex")];
        let engine = Engine::open(&dir.path().join("state"), &roots).unwrap();
        Self { dir, roots, engine }
    }

    fn write(&self, side: usize, name: &str, text: impl AsRef<[u8]>) {
        let file = self.roots[side].join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn scan(&mut self) -> usize {
        self.engine.scanner.invalidate();
        self.engine.reconcile(&[], None, None).unwrap()
    }

    fn check(&self, name: &str, value: &[u8]) {
        for root in &self.roots {
            assert_eq!(fs::read(root.join(name)).unwrap(), value);
        }
    }

    fn set_excluded(&mut self, names: &[&str]) {
        let excluded =
            model::Exclusions::from(names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        self.engine = Engine::open_filtered(&self.engine.data, &self.roots, excluded).unwrap();
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot::from_engine(&self.engine, "Test".into()).unwrap()
    }
}

fn pair(a: &Pc, b: &Pc, same_group: bool) -> (Result<Update>, Result<Update>) {
    pair_snapshots(a, b, &a.snapshot(), Arc::new(b.snapshot()), same_group)
}

fn pair_snapshots(
    a: &Pc,
    b: &Pc,
    local: &Snapshot,
    snapshot: Arc<Snapshot>,
    same_group: bool,
) -> (Result<Update>, Result<Update>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let activity = b.engine.scanner.activity.clone();
    let server = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        wire::exchange(
            socket,
            false,
            &[2; 32],
            &snapshot,
            Arc::new(AtomicBool::new(true)),
            &activity,
        )
    });
    let key = if same_group { [2; 32] } else { [1; 32] };
    let client = wire::exchange(
        TcpStream::connect(addr).unwrap(),
        true,
        &key,
        local,
        Arc::new(AtomicBool::new(true)),
        &a.engine.scanner.activity,
    );
    (client, server.join().unwrap())
}

fn sync(a: &mut Pc, b: &mut Pc) {
    let (left, right) = pair(a, b, true);
    for (pc, update) in [(a, left.unwrap()), (b, right.unwrap())] {
        pc.engine
            .reconcile(update.remote.as_slice(), None, None)
            .unwrap();
    }
}

#[test]
fn encrypted_two_way_sync_deltas_restart_and_deletion() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    let binary = vec![42; 180_000];
    a.write(0, MARKER, "one");
    a.write(0, "review/assets/demo.bin", &binary);
    b.write(1, "別のスキル/SKILL.md", "other");
    a.scan();
    b.scan();
    sync(&mut a, &mut b);
    b.check(MARKER, b"one");
    b.check("review/assets/demo.bin", &binary);
    a.check("別のスキル/SKILL.md", b"other");
    assert!(pair(&a, &b, true).0.unwrap().remote.is_none());
    b.write(1, MARKER, "two");
    b.scan();
    a.engine = Engine::open(&a.dir.path().join("state"), &a.roots).unwrap();
    assert_eq!(a.scan(), 0);
    sync(&mut a, &mut b);
    a.check(MARKER, b"two");
    fs::remove_dir_all(a.roots[0].join("review")).unwrap();
    a.scan();
    sync(&mut a, &mut b);
    assert!(!b.roots[0].join(MARKER).exists());
    assert_eq!(b.scan(), 0);
    let backup = b
        .engine
        .ledger
        .history
        .iter()
        .rev()
        .find(|v| v.path == MARKER)
        .unwrap()
        .clone();
    b.engine.reconcile(&[], Some(&backup), None).unwrap();
    sync(&mut a, &mut b);
    a.check(MARKER, b"two");
}

#[test]
fn concurrent_edits_converge_preserving_both_versions() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "start");
    a.scan();
    b.scan();
    sync(&mut a, &mut b);
    a.write(0, MARKER, "on a");
    b.write(1, MARKER, "on b");
    a.scan();
    b.scan();
    sync(&mut a, &mut b);
    let winner = fs::read(a.roots[0].join(MARKER)).unwrap();
    for pc in [&mut a, &mut b] {
        pc.check(MARKER, &winner);
        let loser = pc
            .engine
            .ledger
            .history
            .iter()
            .find(|v| v.conflict)
            .unwrap();
        let lost = fs::read(pc.engine.objects.join(&loser.blob.hash)).unwrap();
        assert!(matches!(
            (winner.as_slice(), lost.as_slice()),
            (b"on a", b"on b") | (b"on b", b"on a")
        ));
        assert_eq!(pc.scan(), 0);
    }
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
}

#[test]
fn same_name_skills_merge_by_path_on_first_sync_and_after_deletion() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "version A");
    b.write(0, MARKER, "version B");
    a.write(0, "review/guide.md", "guide");
    b.write(0, "review/checklist.md", "list");
    a.scan();
    b.scan();
    sync(&mut a, &mut b);

    let expected = [b"version A", b"version B"]
        .into_iter()
        .max_by_key(|text| blake3::hash(*text).to_hex())
        .unwrap();
    for pc in [&a, &b] {
        pc.check(MARKER, expected);
        pc.check("review/guide.md", b"guide");
        pc.check("review/checklist.md", b"list");
    }

    fs::remove_file(a.roots[0].join("review/guide.md")).unwrap();
    b.write(0, "review/guide.md", "edited offline");
    a.scan();
    b.scan();
    sync(&mut a, &mut b);
    for pc in [&a, &b] {
        pc.check("review/guide.md", b"edited offline");
    }
}

#[test]
fn local_mirrors_have_independent_histories() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "first");
    pc.write(1, MARKER, "second");
    pc.scan();
    assert_eq!(pc.engine.ledger.history.len(), 1);
    assert!(pc.engine.ledger.history[0].conflict);
    assert_eq!(pc.scan(), 0);
}

#[test]
fn untrusted_keys_are_rejected() {
    let (a, b) = (Pc::new(), Pc::new());
    let (left, right) = pair(&a, &b, false);
    assert!(left.is_err() && right.is_err());
    let s = runtime::Settings {
        key: model::random_key().unwrap(),
        ..Default::default()
    };
    assert_eq!(runtime::Settings::parse(&s.invite()).unwrap(), s.key);
    assert!(runtime::Settings::parse(&(s.invite() + "0")).is_err());
}

#[test]
fn cross_platform_paths_and_unmanaged_files_are_protected() {
    for path in [
        "/a",
        "../a",
        "a//b",
        "a/../b",
        "a/.git/config",
        "x/.env",
        "a/b:c",
        "foo\\bar/x",
        "a/CON.txt",
        "a/com2",
        "x/LPT²",
        "x/.. ",
        "synced/item/SKILL.md",
        ".system/x",
        "x/cafe\u{301}.md",
    ] {
        assert!(storage::check_path(path).is_err(), "{path}");
    }
    let mut pc = Pc::new();
    pc.write(0, MARKER, "ok");
    for ignored in [
        "review/.env",
        "review/token.pem",
        "review/node_modules/a",
        "synced/cloud/SKILL.md",
        ".system/SKILL.md",
        "docs/readme",
    ] {
        pc.write(0, ignored, "private");
    }
    pc.scan();
    assert_eq!(pc.engine.ledger.catalog.len(), 1);
    assert!(
        storage::install(
            &pc.engine.roots[0],
            &pc.engine.objects,
            MARKER,
            None,
            pc.engine.ledger.catalog[MARKER].value.as_ref()
        )
        .is_err()
    );
    pc.write(0, "review/Hello/a.txt", "x");
    pc.write(1, "review/hello/b.txt", "y");
    assert!(pc.engine.reconcile(&[], None, None).is_err());
}

#[test]
fn managed_directories_stay_local_and_do_not_trigger_scans() {
    let mut pc = Pc::new();
    let root = &pc.engine.roots[0];
    let excluded = &pc.engine.scanner.excluded;
    let hidden = [
        ".system/SKILL.md",
        ".trash/old/SKILL.md",
        ".ruff_cache/entry",
        "Synced/SKILL.md",
        "anthropic-skills/SKILL.md",
        "review/.system/private.txt",
        "review/.trash/private.txt",
        "review/__pycache__/cache",
        "review/__MACOSX/meta",
        "review/$RECYCLE.BIN/item",
        "review/System Volume Information/index",
    ];
    for name in hidden {
        pc.write(0, name, "private");
        assert!(!storage::watched_path(
            &pc.engine.roots,
            &root.join(name),
            excluded
        ));
        assert!(storage::check_path(name).is_err());
    }
    assert!(storage::check_path("anthropic-skills:example/SKILL.md").is_err());
    assert!(storage::watched_path(&pc.engine.roots, root, excluded));
    assert!(storage::watched_path(
        &pc.engine.roots,
        &root.join(MARKER),
        excluded
    ));
    pc.write(0, MARKER, "public");
    pc.write(0, "review/synced/notes.md", "notes");
    pc.scan();
    pc.check("review/synced/notes.md", b"notes");
    pc.write(0, ".trash/old/SKILL.md", "private edit");
    assert_eq!(pc.scan(), 0);
    assert_eq!(pc.engine.ledger.catalog.len(), 2);
    assert_eq!(pc.engine.skipped, 0);
    assert_eq!(fs::read_dir(&pc.engine.objects).unwrap().count(), 2);
    for name in hidden {
        assert!(!pc.roots[1].join(name).exists());
    }
}

#[test]
fn mixed_peer_catalog_skips_managed_files_before_download() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "public");
    a.write(0, "old/SKILL.md", "private");
    a.scan();
    // Simulate a peer with an older exclusion policy.
    let catalog = Arc::make_mut(&mut a.engine.ledger.catalog);
    let private = catalog.remove("old/SKILL.md").unwrap();
    let hash = private.value.as_ref().unwrap().hash.clone();
    catalog.insert(".system/SKILL.md".into(), private.clone());
    catalog.insert(".trash/old/SKILL.md".into(), private);
    b.write(0, ".system/SKILL.md", "keep");
    let (sent, received) = pair(&a, &b, true);
    sent.unwrap();
    let received = received.unwrap().remote.unwrap();
    assert_eq!(received.len(), 1);
    assert!(!b.engine.objects.join(hash).exists());
    b.engine.reconcile(&[received], None, None).unwrap();
    b.check(MARKER, b"public");
    assert_eq!(
        fs::read(b.roots[0].join(".system/SKILL.md")).unwrap(),
        b"keep"
    );
    assert!(!b.roots[1].join(".trash").exists());
}

#[test]
fn previously_tracked_system_paths_are_detached_without_deletion() {
    let mut pc = Pc::new();
    let path = ".trash/old/SKILL.md";
    pc.write(0, MARKER, "skill");
    pc.write(0, path, "local");
    pc.scan();
    let ledger = &mut pc.engine.ledger;
    let version = ledger.catalog[MARKER].clone();
    let blob = version.value.clone().unwrap();
    Arc::make_mut(&mut ledger.catalog).insert(path.into(), version);
    for files in ledger.observed.values_mut() {
        Arc::make_mut(files).insert(path.into(), blob.clone());
    }
    let backup = model::Backup {
        path: path.into(),
        blob,
        when: 1,
        conflict: false,
    };
    Arc::make_mut(&mut ledger.history).push(backup.clone());
    let file = pc.engine.data.join("ledger.json");
    storage::save_json(&file, ledger).unwrap();
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    assert_eq!(pc.scan(), 0);
    let saved: model::Ledger = serde_json::from_reader(File::open(file).unwrap()).unwrap();
    assert_eq!(saved.catalog.len(), 1);
    assert!(
        saved
            .observed
            .values()
            .all(|files| !files.contains_key(path))
    );
    assert!(saved.history.is_empty());
    assert!(pc.engine.reconcile(&[], Some(&backup), None).is_err());
    assert!(pc.engine.data.join("archive").is_dir());
    assert_eq!(fs::read(pc.roots[0].join(path)).unwrap(), b"local");
    assert!(!pc.roots[1].join(path).exists());
    pc.check(MARKER, b"skill");
}

#[test]
fn managed_subtrees_cannot_be_selected_as_sync_roots() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("state");
    let root = temp.path().join(".codex-work/skills");
    let mut choices = folders::Folders {
        candidates: vec![],
        selected: vec![],
    };
    for name in [
        ".system",
        ".trash/old",
        "synced",
        "anthropic-skills",
        ".cache",
    ] {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        assert!(choices.add(dir.clone()).is_err());
        assert!(Engine::open(&data, &[dir]).is_err());
    }
    #[cfg(unix)]
    {
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(root.join(".system"), &alias).unwrap();
        assert!(choices.add(alias.clone()).is_err());
        assert!(Engine::open(&data, &[alias]).is_err());
    }
    choices.add(root).unwrap();
    assert_eq!(choices.checked(&data).unwrap().len(), 1);
}

#[test]
fn missing_root_and_bulk_deletion_are_not_silently_accepted() {
    let mut pc = Pc::new();
    for i in 0..11 {
        pc.write(1, &format!("s{i}/SKILL.md"), "ok");
    }
    pc.scan();
    fs::remove_dir_all(&pc.roots[1]).unwrap();
    assert!(pc.engine.reconcile(&[], None, None).is_err());
    assert!(Engine::open(&pc.engine.data, &pc.roots).is_err());
    fs::create_dir(&pc.roots[1]).unwrap();
    assert!(pc.engine.reconcile(&[], None, None).is_err());
    assert!(pc.roots[0].join("s0/SKILL.md").exists());
    let (token, n) = pc.engine.pending_delete.clone().unwrap();
    assert_eq!(n, 11);
    pc.engine.reconcile(&[], None, Some(&token)).unwrap();
    assert!(!pc.roots[0].join("s0/SKILL.md").exists());
}

#[cfg(unix)]
#[test]
fn duplicate_roots_and_nested_symlinks_are_safe() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let mut pc = Pc::new();
    let alias = pc.dir.path().join("alias");
    symlink(&pc.roots[0], &alias).unwrap();
    let mut roots = pc.roots.clone();
    roots.push(alias);
    assert_eq!(engine::canonical_roots(&roots, false).unwrap().len(), 2);
    pc.write(0, MARKER, "ok");
    pc.write(0, "review/run.sh", "true");
    fs::set_permissions(
        pc.roots[0].join("review/run.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    pc.scan();
    assert_ne!(
        fs::metadata(pc.roots[1].join("review/run.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0
    );
    symlink(pc.dir.path(), pc.roots[1].join("review/out")).unwrap();
    assert!(pc.engine.reconcile(&[], None, None).is_err());
    assert!(
        storage::install(
            &pc.engine.roots[1],
            &pc.engine.objects,
            "review/out/file",
            None,
            pc.engine.ledger.catalog[MARKER].value.as_ref()
        )
        .is_err()
    );
    assert!(!pc.dir.path().join("file").exists());
}

#[test]
fn three_nodes_relay_offline_edits_and_do_not_resurrect_deletions() {
    let (mut a, mut b, mut c) = (Pc::new(), Pc::new(), Pc::new());
    a.write(0, MARKER, "initial");
    a.write(0, "review/notes.txt", "notes");
    a.scan();
    b.scan();
    c.scan();
    sync(&mut a, &mut b);
    sync(&mut b, &mut c);
    a.write(1, MARKER, "edited offline");
    fs::remove_file(c.roots[0].join("review/notes.txt")).unwrap();
    a.scan();
    c.scan();
    sync(&mut a, &mut b);
    sync(&mut b, &mut c);
    sync(&mut a, &mut b);
    for pc in [&a, &b, &c] {
        pc.check(MARKER, b"edited offline");
        assert!(!pc.roots[1].join("review/notes.txt").exists());
    }
    assert_eq!(a.engine.ledger.catalog, c.engine.ledger.catalog);
}

#[test]
fn unchanged_scan_shares_catalog_and_history() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "content");
    pc.scan();
    let previous = pc.engine.ledger.clone();
    assert_eq!(pc.scan(), 0);
    assert!(Arc::ptr_eq(&previous.catalog, &pc.engine.ledger.catalog));
    assert!(Arc::ptr_eq(&previous.history, &pc.engine.ledger.history));
}

#[test]
#[ignore = "large file memory benchmark"]
fn stream_large_file() {
    let mut a = Pc::new();
    let mut b = Pc::new();
    a.write(0, MARKER, "test");
    let size = 240_u64 * 1024 * 1024;
    File::create(a.roots[0].join("review/resource.bin"))
        .unwrap()
        .set_len(size)
        .unwrap();
    a.scan();
    b.scan();
    sync(&mut a, &mut b);
    assert_eq!(
        fs::metadata(b.roots[1].join("review/resource.bin"))
            .unwrap()
            .len(),
        size
    );
    assert!(pair(&a, &b, true).0.unwrap().remote.is_none());
}

#[test]
fn agents_skills_is_selected_by_default_only_when_it_is_a_directory() {
    let home = tempdir().unwrap();
    let agents = home.path().join(".agents/skills");
    fs::create_dir(home.path().join(".agents")).unwrap();
    assert!(!runtime::Layout::defaults(home.path()).contains(&agents));

    fs::write(&agents, b"").unwrap();
    assert!(!runtime::Layout::defaults(home.path()).contains(&agents));

    fs::remove_file(&agents).unwrap();
    fs::create_dir(&agents).unwrap();
    assert!(runtime::Layout::defaults(home.path()).contains(&agents));
}

#[test]
fn nested_marker_counts_as_a_file_of_its_parent_skill() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "parent");
    pc.write(0, "review/examples/SKILL.md", "example");
    pc.scan();
    assert_eq!(pc.engine.ledger.skill_counts(), [("review".into(), 2)]);
    fs::remove_file(pc.roots[0].join("review/examples/SKILL.md")).unwrap();
    pc.scan();
    assert_eq!(pc.engine.ledger.skill_counts(), [("review".into(), 1)]);
}

#[test]
fn profiles_are_opt_in_and_custom_folders_survive_restart() {
    let temp = tempdir().unwrap();
    let home = temp.path().to_owned();
    let layout = runtime::Layout {
        home: home.clone(),
        data: home.join("state"),
        name: "Test".into(),
    };
    fs::create_dir(&layout.data).unwrap();
    let work = home.join(".claude-work/skills");
    let personal = home.join(".codex-home/skills");
    let custom = home.join("Library/My Skills");
    for dir in [&work, &personal, &custom] {
        fs::create_dir_all(dir).unwrap();
    }
    let mut settings = layout.load().unwrap();
    assert!(!settings.folders.contains(&work));
    let mut choices = folders::Folders::new(&layout, &settings.folders).unwrap();
    assert!(choices.candidates.contains(&personal));
    choices.toggle(choices.candidates.iter().position(|p| p == &work).unwrap());
    choices.add(custom.clone()).unwrap();
    choices.add(custom.clone()).unwrap();
    settings.folders = choices.checked(&layout.data).unwrap();
    settings.key = model::random_key().unwrap();
    layout.save(&settings).unwrap();
    let restored = layout.load().unwrap();
    assert_eq!(restored.folders, settings.folders);
    assert!(restored.folders.contains(&work));
    assert!(restored.folders.contains(&custom));
    assert!(!restored.folders.contains(&personal));
    let nested = custom.join("nested");
    fs::create_dir_all(&nested).unwrap();
    choices.add(nested).unwrap();
    assert!(choices.checked(&layout.data).is_err());
}

#[test]
fn attaching_and_detaching_does_not_propagate_deletions() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "original");
    pc.scan();
    let more = pc.dir.path().join("more");
    let mut roots = pc.roots.clone();
    roots.push(more.clone());
    pc.engine = Engine::open(&pc.engine.data, &roots).unwrap();
    pc.scan();
    assert_eq!(fs::read(more.join(MARKER)).unwrap(), b"original");
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    pc.write(1, MARKER, "revised");
    pc.scan();
    pc.check(MARKER, b"revised");
    assert_eq!(fs::read(more.join(MARKER)).unwrap(), b"original");
    fs::remove_file(more.join(MARKER)).unwrap();
    pc.engine = Engine::open(&pc.engine.data, &roots).unwrap();
    pc.scan();
    pc.check(MARKER, b"revised");
}

#[test]
fn unrelated_folder_is_never_imported_on_a_later_pass() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "skill");
    pc.write(1, "review/private.txt", "not a skill");
    pc.scan();
    pc.scan();
    assert!(!pc.roots[0].join("review/private.txt").exists());
    assert!(!pc.roots[1].join(MARKER).exists());
}

#[test]
fn only_changes_and_transfers_animate_the_tray() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    let left = a.engine.scanner.activity.clone();
    let right = b.engine.scanner.activity.clone();
    a.scan();
    b.scan();
    sync(&mut a, &mut b);
    assert!(!left.take_active() && !right.take_active());

    a.write(0, MARKER, "change");
    a.scan();
    assert!(left.take_active());
    a.scan();
    assert!(!left.take_active());
    assert!(pair(&a, &b, false).0.is_err());
    assert!(!left.take_active() && !right.take_active());

    sync(&mut a, &mut b);
    assert!(left.take_active() && right.take_active());
    sync(&mut a, &mut b);
    assert!(!left.take_active() && !right.take_active());
}

#[test]
fn exclusions_are_local_exact_and_applied_before_capture_or_download() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "private");
    a.write(0, "review/asset", "also private");
    a.write(0, "review-extra/SKILL.md", "shared");
    a.write(0, ".system/SKILL.md", "managed");
    a.write(0, "folder/doc", "no marker");
    b.write(1, MARKER, "remote");
    let mut choices = storage::discover_skills(&a.roots[0]).unwrap();
    choices.sort();
    assert_eq!(choices, ["review", "review-extra"]);
    let missing = a.dir.path().join("missing");
    assert!(storage::discover_skills(&missing).unwrap().is_empty());
    assert!(!missing.exists());
    a.set_excluded(&["ReVieW", "café"]);
    for path in [MARKER, "review/asset", "CAFE\u{301}/SKILL.md"] {
        assert!(!storage::watched_path(
            &a.engine.roots,
            &a.engine.roots[0].join(path),
            &a.engine.scanner.excluded
        ));
    }
    a.scan();
    b.scan();
    assert_eq!(a.engine.ledger.catalog.len(), 1);
    assert_eq!(fs::read_dir(&a.engine.objects).unwrap().count(), 1);
    assert!(!a.roots[1].join(MARKER).exists());
    assert!(a.engine.scanner.activity.take_active());
    a.write(0, MARKER, "private edit");
    assert_eq!(a.scan(), 0);
    assert!(!a.engine.scanner.activity.take_active());
    sync(&mut a, &mut b);
    a.check("review-extra/SKILL.md", b"shared");
    b.check("review-extra/SKILL.md", b"shared");
    b.check(MARKER, b"remote");
    assert_eq!(fs::read_dir(&a.engine.objects).unwrap().count(), 1);
    assert_eq!(fs::read(a.roots[0].join(MARKER)).unwrap(), b"private edit");
    assert!(!a.roots[1].join(MARKER).exists());
    assert!(!b.roots[0].join("review/asset").exists());
}

#[test]
fn excluding_a_tracked_skill_suspends_its_clock_without_deleting_copies() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "first");
    a.scan();
    a.write(0, MARKER, "second");
    a.scan();
    sync(&mut a, &mut b);
    let saved = a.engine.ledger.catalog[MARKER].clone();
    let backup = a.engine.ledger.history[0].clone();
    a.set_excluded(&["review"]);
    assert_eq!(a.scan(), 0);
    assert!(a.engine.ledger.catalog.is_empty());
    assert_eq!(a.engine.ledger.suspended[MARKER], saved);
    assert!(
        a.engine
            .ledger
            .observed
            .values()
            .all(|files| files.is_empty())
    );
    assert!(a.engine.reconcile(&[], Some(&backup), None).is_err());
    a.check(MARKER, b"second");
    a.write(0, MARKER, "local edit");
    fs::remove_file(a.roots[1].join(MARKER)).unwrap();
    a.set_excluded(&["review"]);
    a.scan();
    sync(&mut a, &mut b);
    assert!(!a.roots[1].join(MARKER).exists());
    b.check(MARKER, b"second");
    a.set_excluded(&[]);
    assert!(a.engine.ledger.suspended.is_empty());
    a.scan();
    sync(&mut a, &mut b);
    a.check(MARKER, b"local edit");
    b.check(MARKER, b"local edit");
}

#[test]
fn excluded_peer_ignores_remote_edits_and_deletions_without_repeated_transfers() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    b.write(1, MARKER, "original");
    b.scan();
    sync(&mut a, &mut b);
    a.set_excluded(&["review"]);
    b.write(0, MARKER, "changed");
    b.scan();
    let left = a.snapshot();
    let right = Arc::new(b.snapshot());
    assert!(
        !serde_json::to_string(&left.hello)
            .unwrap()
            .contains("review")
    );
    for first in [true, false] {
        let (x, y) = pair_snapshots(&a, &b, &left, right.clone(), true);
        assert!(x.unwrap().remote.is_none());
        assert!(y.unwrap().remote.is_none());
        assert_eq!(a.engine.scanner.activity.take_active(), first);
        assert_eq!(b.engine.scanner.activity.take_active(), first);
    }
    a.check(MARKER, b"original");
    fs::remove_file(b.roots[0].join(MARKER)).unwrap();
    b.scan();
    sync(&mut a, &mut b);
    a.check(MARKER, b"original");
    assert!(!b.roots[1].join(MARKER).exists());
    a.set_excluded(&[]);
    a.scan();
    sync(&mut a, &mut b);
    assert!(!a.roots[1].join(MARKER).exists());
}

#[test]
fn saved_exclusions_work_before_pairing_and_default_to_empty_on_upgrade() {
    let pc = Pc::new();
    let layout = runtime::Layout {
        home: pc.dir.path().to_owned(),
        data: pc.engine.data.clone(),
        name: "test".into(),
    };
    let mut settings = layout.load().unwrap();
    assert!(!settings.hide_excluded_skills);
    settings.hide_excluded_skills = true;
    settings.excluded_skills = model::Exclusions::from(vec!["Café".into(), "Review".into()]);
    layout.save(&settings).unwrap();
    let restored = layout.load().unwrap();
    assert!(restored.key.is_empty() && !restored.enabled);
    assert!(restored.hide_excluded_skills);
    assert!(restored.excluded_skills.matches("cafe\u{301}/SKILL.md"));
    assert!(restored.excluded_skills.matches("review/data.txt"));
    settings.enabled = true;
    assert!(layout.save(&settings).is_err());
    let legacy = serde_json::json!({"enabled": true, "key": model::random_key().unwrap()});
    storage::save_json(&layout.data.join("settings.json"), &legacy).unwrap();
    let upgraded = layout.load().unwrap();
    assert_eq!(upgraded.excluded_skills.names().len(), 0);
    assert!(!upgraded.hide_excluded_skills);
}

fn removal(pc: &Pc, names: &[&str]) -> storage::management::Removal {
    let selected = storage::management::inventory(&pc.roots, None)
        .unwrap()
        .into_iter()
        .filter(|s| names.contains(&s.name.as_str()))
        .collect();
    storage::management::Removal {
        roots: pc.roots.clone(),
        selected,
    }
}

#[test]
fn inventory_groups_real_locations_and_uses_latest_file_per_copy() {
    use std::time::{Duration, UNIX_EPOCH};
    let pc = Pc::new();
    pc.write(0, MARKER, "one");
    pc.write(0, "review/examples/help.md", "doc");
    pc.write(0, "review/.cache/state", "ignored");
    pc.write(0, ".system/SKILL.md", "system");
    pc.write(1, ".trash/SKILL.md", "trash");
    pc.write(1, "Review/SKILL.md", "two");
    pc.write(1, "notes/test", "skip");
    for (side, path, age) in [
        (0, MARKER, 1),
        (0, "review/examples/help.md", 3),
        (1, "Review/SKILL.md", 2),
    ] {
        File::options()
            .write(true)
            .open(pc.roots[side].join(path))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + age))
            .unwrap();
    }
    let mut roots = pc.roots.clone();
    roots.push(pc.roots[0].clone());
    let result = storage::management::inventory(&roots, None).unwrap();
    assert_eq!(result.len(), 1);
    let copies = &result[0].locations;
    assert_eq!(copies.len(), 2);
    assert_eq!(copies[0].display, pc.roots[0].join("review"));
    assert_eq!(copies[1].display, pc.roots[1].join("Review"));
    assert_eq!(copies[0].files, 2);
    assert_eq!(copies[1].files, 1);
    assert_eq!(
        copies[0].modified,
        UNIX_EPOCH + Duration::from_secs(1_700_000_003)
    );
    assert!(copies[0].modified > copies[1].modified);
    assert_eq!(fs::read_dir(&pc.engine.objects).unwrap().count(), 0);
}

#[test]
fn preview_reads_only_the_requested_copy_and_limits_utf8_safely() {
    use crate::storage::management::{Location, inventory};

    let pc = Pc::new();
    pc.write(0, MARKER, "First");
    pc.write(1, MARKER, "別の内容");
    let skills = inventory(&pc.roots, None).unwrap();
    let copies = &skills[0].locations;
    assert_eq!(
        copies[1].read_skill_preview().unwrap(),
        ("別の内容".into(), false)
    );
    let prefix = "a".repeat(Location::PREVIEW_LIMIT - 1);
    pc.write(0, MARKER, format!("{prefix}漢字"));
    assert_eq!(copies[0].read_skill_preview().unwrap(), (prefix, true));
    assert_eq!(
        fs::read(pc.roots[0].join(MARKER)).unwrap().len(),
        Location::PREVIEW_LIMIT + 5
    );
    pc.write(0, MARKER, [0xff]);
    assert!(copies[0].read_skill_preview().is_err());
    fs::remove_file(pc.roots[0].join(MARKER)).unwrap();
    assert!(copies[0].read_skill_preview().is_err());
    assert_eq!(fs::read_dir(&pc.engine.objects).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn preview_rejects_links_substituted_after_inventory() {
    use std::os::unix::fs::symlink;
    let pc = Pc::new();
    pc.write(0, MARKER, "user");
    pc.write(1, MARKER, "other");
    let skills = crate::storage::management::inventory(&pc.roots, None).unwrap();
    let copy = &skills[0].locations[0];
    let marker = pc.roots[0].join(MARKER);
    fs::remove_file(&marker).unwrap();
    symlink(pc.roots[1].join(MARKER), &marker).unwrap();
    assert!(copy.read_skill_preview().is_err());
    fs::remove_file(&marker).unwrap();
    fs::remove_dir(&copy.path).unwrap();
    symlink(pc.roots[1].join("review"), &copy.path).unwrap();
    assert!(copy.read_skill_preview().is_err());
}

#[test]
fn selected_skills_move_to_private_trash_and_sync_without_resurrection() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "review");
    a.write(0, "review/notes.txt", "notes");
    a.write(0, "review/.env", "local");
    a.write(0, "review-two/SKILL.md", "second");
    a.write(0, "review-extra/SKILL.md", "keep");
    a.scan();
    sync(&mut a, &mut b);
    let request = removal(&a, &["review", "review-two"]);
    let approval = a.engine.remove_skills(&request).unwrap();
    a.engine.reconcile(&[], None, Some(&approval)).unwrap();
    let trash = a.roots[0].join(".skills-sync-trash");
    let batch = fs::read_dir(&trash)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(batch.join("review/.env")).unwrap(), b"local");
    assert_eq!(
        fs::read(batch.join("review-two/SKILL.md")).unwrap(),
        b"second"
    );
    assert!(storage::check_root(&batch).is_err());
    assert!(a.engine.ledger.history.iter().any(|b| b.path == MARKER));
    sync(&mut a, &mut b);
    for pc in [&mut a, &mut b] {
        pc.check("review-extra/SKILL.md", b"keep");
        assert_eq!(pc.scan(), 0);
        for root in &pc.roots {
            assert!(!root.join(MARKER).exists());
            assert!(!root.join("review-two").exists());
        }
        assert_eq!(
            storage::management::inventory(&pc.roots, None)
                .unwrap()
                .len(),
            1
        );
    }
    assert!(!b.roots[0].join(".skills-sync-trash").exists());
}

#[test]
fn batch_stops_before_moving_anything_on_a_stale_selection() {
    let pc = Pc::new();
    pc.write(0, "alpha/SKILL.md", "keep");
    pc.write(0, MARKER, "before");
    let stale = removal(&pc, &["alpha", "review"]);
    pc.write(0, MARKER, "changed after confirmation");
    assert!(stale.move_to_trash().is_err());
    assert!(pc.roots[0].join("alpha/SKILL.md").exists());
    let stale = removal(&pc, &["alpha", "review"]);
    pc.write(1, MARKER, "new location");
    assert!(stale.move_to_trash().is_err());
    assert!(!pc.roots[0].join(".skills-sync-trash").exists());
    assert!(pc.roots[1].join(MARKER).exists());
}

#[test]
fn explicit_batch_confirmation_never_approves_unrelated_deletions() {
    let mut pc = Pc::new();
    for i in 0..11 {
        pc.write(0, &format!("sample/{i}.txt"), "entry");
    }
    pc.write(0, "sample/SKILL.md", "sample");
    pc.write(0, MARKER, "other");
    pc.scan();
    let token = pc.engine.remove_skills(&removal(&pc, &["sample"])).unwrap();
    fs::remove_file(pc.roots[0].join(MARKER)).unwrap();
    assert!(pc.engine.reconcile(&[], None, Some(&token)).is_err());
    assert_eq!(pc.engine.pending_delete.as_ref().unwrap().1, 13);
    pc.write(0, MARKER, "other");
    pc.engine.reconcile(&[], None, Some(&token)).unwrap();
    assert!(pc.engine.pending_delete.is_none());
    pc.check(MARKER, b"other");
}

#[test]
fn paused_worker_can_remove_excluded_copies_without_a_group_or_replication() {
    use std::sync::mpsc;
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.set_excluded(&["review"]);
    a.write(0, MARKER, "local");
    b.write(0, MARKER, "remote");
    let layout = runtime::Layout {
        home: a.dir.path().into(),
        data: a.engine.data.clone(),
        name: "test".into(),
    };
    let mut worker = runtime::Worker::start(layout, runtime::Settings::default());
    let (tx, rx) = mpsc::channel();
    worker
        .send(runtime::Command::Remove(removal(&a, &["review"]), tx))
        .unwrap();
    rx.recv_timeout(std::time::Duration::from_secs(30))
        .unwrap()
        .unwrap();
    worker.stop();
    a.scan();
    b.scan();
    sync(&mut a, &mut b);
    assert!(!a.roots[0].join(MARKER).exists());
    b.check(MARKER, b"remote");
}

#[cfg(unix)]
#[test]
fn management_rejects_link_substitution_and_linked_trash() {
    use std::os::unix::fs::symlink;
    let pc = Pc::new();
    pc.write(0, MARKER, "user");
    let request = removal(&pc, &["review"]);
    let original = pc.dir.path().join("elsewhere");
    let path = pc.roots[0].join("review");
    fs::rename(&path, &original).unwrap();
    symlink(&original, &path).unwrap();
    assert!(request.move_to_trash().is_err());
    assert_eq!(fs::read(original.join("SKILL.md")).unwrap(), b"user");
    fs::remove_file(&path).unwrap();
    fs::rename(&original, &path).unwrap();
    symlink(&pc.roots[1], pc.roots[0].join(".skills-sync-trash")).unwrap();
    assert!(removal(&pc, &["review"]).move_to_trash().is_err());
    assert!(path.join("SKILL.md").exists());
    assert_eq!(fs::read_dir(&pc.roots[1]).unwrap().count(), 0);
}

fn keyword_rules() -> model::Exclusions {
    use model::exclusions::Target;
    let mut rules = model::Exclusions::default();
    rules.save_rule(None, Target::Name, " Draft ").unwrap();
    rules.save_rule(None, Target::Body, "社外秘").unwrap();
    rules
}

#[test]
#[ignore = "本文検索のベンチマーク"]
fn benchmark_body_search() {
    use std::time::Instant;

    let rules = keyword_rules();
    for (label, line) in [
        ("ascii", "# Review\nRead the SKILL.md before editing.\n"),
        ("mixed", "# Review\n編集前に SKILL.md を確認します。\n"),
        ("japanese", "編集する前に手順を確認してください。\n"),
    ] {
        let document = line.repeat(4 * 1024 * 1024 / line.len());
        let search = || assert_eq!(rules.body_match(document.as_bytes()).unwrap(), None);
        search();
        for _ in 0..7 {
            let start = Instant::now();
            search();
            println!("{label} {} µs", start.elapsed().as_micros());
        }
    }
}

#[test]
fn keyword_settings_round_trip() {
    use model::exclusions::Target;
    let mut settings: runtime::Settings = serde_json::from_str(
        r#"{"enabled":false,"key":"","excluded_skills":["Draft-Team","Home"]}"#,
    )
    .unwrap();
    let excluded = &mut settings.excluded_skills;
    assert!(excluded.rules().is_empty());
    assert!(excluded.save_rule(None, Target::Name, "  ").is_err());
    assert!(
        excluded
            .save_rule(None, Target::Body, &"あ".repeat(342))
            .is_err()
    );
    excluded.save_rule(None, Target::Name, " Draft ").unwrap();
    assert!(excluded.save_rule(None, Target::Name, "DRAFT").is_err());
    excluded.save_rule(None, Target::Body, "draft").unwrap();
    excluded.save_rule(None, Target::Body, "café日本").unwrap();
    excluded.body_hits = Arc::new([("other".to_string(), 1)].into());
    let saved = serde_json::to_value(&settings).unwrap();
    assert_eq!(
        saved["excluded_skills"],
        serde_json::json!(["Draft-Team", "Home"])
    );
    assert_eq!(saved["exclusion_rules"][0]["keyword"], "Draft");
    assert_eq!(saved["exclusion_rules"][1]["target"], "body");
    let mut rules = serde_json::from_value::<runtime::Settings>(saved)
        .unwrap()
        .excluded_skills;
    assert!(!rules.matches("other/data"));
    assert!(rules.matches("my-draft-tool/data"));
    assert!(!rules.matches("review/draft/data"));
    assert_eq!(rules.body_match("my DRAFT".as_bytes()).unwrap(), Some(1));
    let long = format!("{}CAFE\u{301}日本語", "x".repeat(10 * 32768 - 7));
    assert_eq!(rules.body_match(long.as_bytes()).unwrap(), Some(2));
    rules.remove_rule(0);
    assert!(!rules.matches("my-draft-tool/data"));
    assert!(rules.matches("draft-team/data"));
    assert!(rules.matches("HOME/data"));
}

#[test]
fn keyword_body_rules_recheck_after_edits() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "public");
    a.write(0, "review/helper", "original");
    a.scan();
    sync(&mut a, &mut b);
    let original = a.engine.ledger.catalog[MARKER].clone();
    a.engine = Engine::open_filtered(&a.engine.data, &a.roots, keyword_rules()).unwrap();
    a.write(1, MARKER, "# 社外秘の作業");
    a.write(1, "review/helper", "private edit");
    a.write(0, "my-draft/SKILL.md", "new");
    a.write(0, "other/SKILL.md", "社外秘");
    assert_eq!(a.engine.reconcile(&[], None, None).unwrap(), 0);
    assert!(a.engine.ledger.catalog.is_empty());
    assert_eq!(a.engine.ledger.suspended[MARKER], original);
    assert_eq!(fs::read_dir(&a.engine.objects).unwrap().count(), 2);
    assert!(!a.roots[1].join("other").exists());
    assert!(!a.roots[1].join("my-draft").exists());
    sync(&mut a, &mut b);
    b.check(MARKER, b"public");
    b.check("review/helper", b"original");
    assert_eq!(fs::read(a.roots[0].join(MARKER)).unwrap(), b"public");
    a.engine = Engine::open_filtered(&a.engine.data, &a.roots, keyword_rules()).unwrap();
    assert!(a.engine.ledger.catalog.is_empty());
    a.write(1, MARKER, "published");
    a.engine.reconcile(&[], None, None).unwrap();
    a.check(MARKER, b"published");
    sync(&mut b, &mut a);
    b.check(MARKER, b"published");
    assert!(a.engine.ledger.suspended.is_empty());
    a.set_excluded(&[]);
    a.scan();
    a.check("other/SKILL.md", "社外秘".as_bytes());
    a.check("my-draft/SKILL.md", b"new");
}

#[test]
fn keyword_body_rules_filter_transfers() {
    for legacy in [false, true] {
        let (mut a, mut b) = (Pc::new(), Pc::new());
        a.engine = Engine::open_filtered(&a.engine.data, &a.roots, keyword_rules()).unwrap();
        b.write(0, MARKER, "text\n社外秘\n");
        b.write(0, "review/asset", "secret asset");
        b.write(0, "feature-DRAFT/SKILL.md", "by name");
        b.write(0, "public/SKILL.md", "ok");
        b.write(0, "public/draft.txt", "社外秘");
        b.scan();
        let mut sender = b.snapshot();
        if legacy {
            sender.hello.marker_first = None;
        } else {
            // A new peer must never be asked for assets of a rejected marker.
            let asset = sender.catalog["review/asset"].value.as_ref().unwrap();
            fs::remove_file(sender.objects.join(&asset.hash)).unwrap();
        }
        let receiver = a.snapshot();
        let hello = serde_json::to_string(&receiver.hello).unwrap();
        assert!(!hello.contains("社外秘") && !hello.contains("Draft"));
        let (left, right) = pair_snapshots(&a, &b, &receiver, Arc::new(sender), true);
        let update = left.unwrap();
        right.unwrap();
        a.engine
            .reconcile(update.remote.as_slice(), None, None)
            .unwrap();
        assert_eq!(fs::read_dir(&a.engine.objects).unwrap().count(), 2);
        a.check("public/SKILL.md", b"ok");
        a.check("public/draft.txt", "社外秘".as_bytes());
        assert!(!a.roots[0].join("review").exists());
        assert!(!a.roots[0].join("feature-DRAFT").exists());
        let left = a.snapshot();
        let right = Arc::new(b.snapshot());
        a.engine.scanner.activity.take_active();
        for first in [true, false] {
            let (x, y) = pair_snapshots(&a, &b, &left, right.clone(), true);
            assert!(x.unwrap().remote.is_none());
            assert!(y.unwrap().remote.is_none());
            assert_eq!(a.engine.scanner.activity.take_active(), first);
        }
        b.write(0, MARKER, "now public");
        b.scan();
        sync(&mut b, &mut a);
        a.check(MARKER, b"now public");
        a.check("review/asset", b"secret asset");
    }
}

#[test]
fn keyword_body_rules_reject_history() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "社外秘");
    pc.scan();
    pc.write(0, MARKER, "shared");
    pc.scan();
    let previous = pc.engine.ledger.history[0].clone();
    pc.engine = Engine::open_filtered(&pc.engine.data, &pc.roots, keyword_rules()).unwrap();
    assert!(pc.engine.reconcile(&[], Some(&previous), None).is_err());
    pc.check(MARKER, b"shared");
}

#[test]
fn keyword_body_rules_after_detaching() {
    let mut a = Pc::new();
    a.write(0, MARKER, "# 社外秘");
    a.scan();
    let new_root = a.dir.path().join("empty");
    let mut reopened = Engine::open_filtered(
        &a.engine.data,
        std::slice::from_ref(&new_root),
        keyword_rules(),
    )
    .unwrap();
    assert_eq!(reopened.reconcile(&[], None, None).unwrap(), 0);
    assert!(!new_root.join(MARKER).exists());
    assert!(reopened.ledger.catalog.is_empty());
    assert!(reopened.ledger.suspended.contains_key(MARKER));
    a.check(MARKER, "# 社外秘".as_bytes());
}

#[test]
fn keyword_body_rules_changed_peer() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.engine = Engine::open_filtered(&a.engine.data, &a.roots, keyword_rules()).unwrap();
    b.write(0, MARKER, "public");
    b.write(0, "review/asset", "before");
    b.scan();
    sync(&mut b, &mut a);
    a.check(MARKER, b"public");
    b.write(1, MARKER, "社外秘");
    fs::remove_file(b.roots[1].join("review/asset")).unwrap();
    b.scan();
    sync(&mut b, &mut a);
    a.check(MARKER, b"public");
    a.check("review/asset", b"before");
    b.check(MARKER, "社外秘".as_bytes());
    b.write(0, MARKER, "public again");
    b.scan();
    sync(&mut a, &mut b);
    a.check(MARKER, b"public again");
    assert!(!a.roots[0].join("review/asset").exists());
}

#[test]
fn keyword_either_settings() {
    use model::exclusions::Target;

    let mut rules: model::Exclusions = serde_json::from_str(
        r#"{
        "excluded_skills":["local"],
        "exclusion_rules":[{"target":"name","keyword":"Draft"},{"target":"body","keyword":"old"}]
    }"#,
    )
    .unwrap();
    assert!(!rules.matches("older/data"));
    assert_eq!(rules.body_match(b"Draft".as_slice()).unwrap(), None);
    rules.body_hits = Arc::new([("review".to_owned(), 1)].into());
    assert!(rules.save_rule(Some(1), Target::Name, " DRAFT ").is_err());
    assert_eq!(rules.rule_for("review"), Some(1));
    rules.save_rule(Some(1), Target::Either, "café").unwrap();
    assert_eq!(rules.rule_for("review"), None);
    assert_eq!(rules.rules().len(), 2);
    assert!(
        rules
            .save_rule(None, Target::Either, "CAFE\u{301}")
            .is_err()
    );
    let saved = serde_json::to_value(&rules).unwrap();
    assert_eq!(saved["exclusion_rules"][1]["target"], "either");
    let mut rules: model::Exclusions = serde_json::from_value(saved).unwrap();
    assert_eq!(rules.rule_for(&model::skill_key("my-CAFE\u{301}")), Some(1));
    assert_eq!(
        rules.body_match("My CAFÉ guide".as_bytes()).unwrap(),
        Some(1)
    );
    assert!(!rules.matches("other/café"));
    rules.save_rule(Some(1), Target::Name, "café").unwrap();
    assert!(!rules.has_body_rules());
    assert!(rules.matches("local/data") && rules.matches("my-draft/SKILL.md"));
}

#[test]
fn keyword_either_transfers() {
    use model::exclusions::Target;

    let (mut a, mut b) = (Pc::new(), Pc::new());
    let mut rules = model::Exclusions::default();
    rules.save_rule(None, Target::Either, "private").unwrap();
    a.engine = Engine::open_filtered(&a.engine.data, &a.roots, rules).unwrap();
    for (pc, side) in [(&mut a, "left"), (&mut b, "right")] {
        for (kind, text) in [
            ("PRIVATE-name", "public"),
            ("body", "Keep Private"),
            ("private-both", "private"),
            ("ok", "share"),
        ] {
            let skill = format!("{side}-{kind}");
            pc.write(0, &format!("{skill}/SKILL.md"), text);
            pc.write(0, &format!("{skill}/private.txt"), "private");
        }
        pc.scan();
    }
    assert_eq!(a.engine.ledger.catalog.len(), 2);
    assert_eq!(a.engine.scanner.excluded.body_hits.len(), 1);
    assert_eq!(a.engine.scanner.excluded.body_hits["left-body"], 0);
    // No request for a marker that can already be excluded by its name.
    let marker = b.engine.ledger.catalog["right-PRIVATE-name/SKILL.md"]
        .value
        .as_ref()
        .unwrap();
    fs::remove_file(b.engine.objects.join(&marker.hash)).unwrap();
    sync(&mut a, &mut b);
    for kind in ["PRIVATE-name", "body", "private-both"] {
        assert!(!a.roots[1].join(format!("left-{kind}")).exists());
        assert!(!a.roots[0].join(format!("right-{kind}")).exists());
        assert!(!b.roots[0].join(format!("left-{kind}")).exists());
    }
    a.check("right-ok/private.txt", b"private");
    b.check("left-ok/SKILL.md", b"share");
    a.write(0, "left-body/SKILL.md", "published");
    a.scan();
    a.check("left-body/SKILL.md", b"published");
    assert!(!a.roots[1].join("left-private-both").exists());
}
