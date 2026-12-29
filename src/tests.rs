use super::*;
use crate::engine::Engine;
use crate::model::exclusions::RuleMatch;
use crate::model::{ConflictMode, ReviewReason};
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

    fn automatic() -> Self {
        let mut pc = Self::new();
        pc.engine.conflict_mode = ConflictMode::Automatic;
        pc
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
            .reconcile_sources(
                update
                    .remote
                    .iter()
                    .map(|catalog| ("Test", catalog, update.hello.conflict_mode)),
                None,
                None,
            )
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
    let (mut a, mut b) = (Pc::automatic(), Pc::automatic());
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
fn independent_markdown_edits_merge_and_keep_both_originals() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    let base = "概要\n\n手順\n\n例\n";
    let left = "新しい概要\n\n手順\n\n例\n";
    let right = "概要\n\n手順\n\n新しい例\n";
    let expected = "新しい概要\n\n手順\n\n新しい例\n";
    a.write(0, MARKER, base);
    a.scan();
    sync(&mut a, &mut b);
    a.write(0, MARKER, left);
    b.write(1, MARKER, right);
    a.scan();
    b.scan();
    a.engine = Engine::open(&a.engine.data, &a.roots).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
    for pc in [&mut a, &mut b] {
        pc.check(MARKER, expected.as_bytes());
        let history = &pc.engine.ledger.history;
        assert_eq!(history.len(), 3);
        assert_eq!(history.iter().filter(|entry| entry.merged).count(), 2);
        for original in [base, left, right] {
            assert!(history.iter().any(|entry| !entry.conflict
                && fs::read(pc.engine.objects.join(&entry.blob.hash)).unwrap()
                    == original.as_bytes()));
        }
        assert_eq!(pc.scan(), 0);
    }
    sync(&mut a, &mut b);
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
    assert!(pair(&a, &b, true).0.unwrap().remote.is_none());
    assert_eq!(a.engine.ledger.history.len(), 3);
    let saved = a
        .engine
        .ledger
        .history
        .iter()
        .find(|entry| {
            fs::read(a.engine.objects.join(&entry.blob.hash)).unwrap() == right.as_bytes()
        })
        .unwrap()
        .clone();
    a.engine.reconcile(&[], Some(&saved), None).unwrap();
    sync(&mut a, &mut b);
    b.check(MARKER, right.as_bytes());
}

#[test]
fn independent_local_edits_merge_in_either_folder_order() {
    for reverse in [false, true] {
        let mut pc = Pc::new();
        pc.write(0, MARKER, "title\r\n\r\nbody\r\n");
        pc.scan();
        pc.write(usize::from(reverse), MARKER, "heading\r\n\r\nbody\r\n");
        pc.write(usize::from(!reverse), MARKER, "title\r\n\r\ntext\r\n");
        pc.scan();
        pc.check(MARKER, b"heading\r\n\r\ntext\r\n");
        assert_eq!(pc.scan(), 0);
    }
}

#[test]
fn mixed_line_endings_merge_in_either_connection_direction() {
    let base = "---\nname: old\n---\nfirst\nmiddle\nlast\n";
    for reverse in [false, true] {
        let (mut a, mut b) = (Pc::new(), Pc::new());
        a.write(0, MARKER, base);
        a.scan();
        sync(&mut a, &mut b);
        let hash = blake3::hash(base.as_bytes()).to_hex().to_string();
        let crlf = base.replace('\n', "\r\n");
        b.write(1, MARKER, &crlf);
        assert_eq!(b.scan(), 0);
        assert!(b.engine.ledger.history.is_empty());

        a.write(0, MARKER, base.replace("old", "new"));
        b.write(1, MARKER, crlf.replace("last", "LAST"));
        for pc in [&mut a, &mut b] {
            pc.scan();
            assert_eq!(pc.engine.ledger.catalog[MARKER].base.as_ref(), Some(&hash));
        }
        if reverse {
            sync(&mut b, &mut a);
        } else {
            sync(&mut a, &mut b);
        }
        for pc in [&mut a, &mut b] {
            assert_eq!(pc.engine.ledger.pending().count(), 0);
            pc.check(MARKER, b"---\nname: new\n---\nfirst\nmiddle\nLAST\n");
            assert_eq!(pc.scan(), 0);
        }
        assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
        sync(&mut a, &mut b);
        assert!(pair(&a, &b, true).0.unwrap().remote.is_none());
    }
}

#[test]
fn mixed_line_endings_preserve_local_edits_and_final_newline() {
    for mode in [ConflictMode::Safe, ConflictMode::Automatic] {
        for reverse in [false, true] {
            let mut pc = Pc::new();
            pc.engine.conflict_mode = mode;
            pc.write(0, MARKER, "first\n\nlast\n");
            pc.scan();
            pc.write(usize::from(reverse), MARKER, "FIRST\n\nlast\n");
            pc.write(usize::from(!reverse), MARKER, "first\r\n\r\nLAST");
            pc.scan();
            assert_eq!(pc.engine.ledger.pending().count(), 0);
            pc.check(MARKER, b"FIRST\n\nLAST");
            assert_eq!(pc.scan(), 0);
        }
    }
}

#[test]
fn mixed_line_endings_do_not_bypass_conflicts() {
    let base = "---\nname: old\nkey: value\nversion: 1\n---\ntext\n";
    for (left, right) in [
        (base.replace("text", "left"), base.replace("text", "right")),
        (base.replace("old", "new"), base.replace('1', "2")),
    ] {
        let mut pc = Pc::new();
        pc.write(0, MARKER, base);
        pc.scan();
        let right = right.replace('\n', "\r\n");
        pc.write(0, MARKER, &left);
        pc.write(1, MARKER, &right);
        pc.scan();
        assert_eq!(pc.engine.ledger.pending().count(), 1);
        for (root, text) in pc.roots.iter().zip([left, right]) {
            assert_eq!(fs::read_to_string(root.join(MARKER)).unwrap(), text);
        }
    }
}

#[test]
fn crlf_merge_checks_the_final_byte_count() {
    let mut pc = Pc::new();
    // 各編集版は上限ちょうどで、統合結果を CRLF に戻すと 1 バイト超過する。
    let base = format!("a\r\n{}\r\nc\r\n", "x".repeat(256 * 1024 - 9));
    pc.write(0, MARKER, &base);
    pc.scan();
    pc.write(0, MARKER, base.replace('a', "aa"));
    pc.write(1, MARKER, base.replace('c', "cc"));
    pc.scan();
    assert_eq!(pc.engine.ledger.pending().count(), 1);
}

#[test]
fn a_single_writer_cannot_reuse_a_revision_or_supply_a_path_as_a_base() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "original");
    pc.scan();
    let mut invalid = (*pc.engine.ledger.catalog).clone();
    invalid.get_mut(MARKER).unwrap().base = Some("../invalid".into());
    assert!(pc.engine.reconcile(&[invalid], None, None).is_err());
    let mut inconsistent = (*pc.engine.ledger.catalog).clone();
    let value = inconsistent
        .get_mut(MARKER)
        .unwrap()
        .value
        .as_mut()
        .unwrap();
    value.executable = !value.executable;
    assert!(pc.engine.reconcile(&[inconsistent], None, None).is_err());
    pc.check(MARKER, b"original");
    assert!(pc.engine.ledger.history.is_empty());
}

#[test]
fn repeated_merges_by_the_same_writers_reuse_the_clock_entry() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "a0\n-\nb0\n");
    pc.scan();
    for n in 1..=4 {
        pc.write(0, MARKER, format!("a{n}\n-\nb{}\n", n - 1));
        pc.write(1, MARKER, format!("a{}\n-\nb{n}\n", n - 1));
        pc.scan();
        pc.check(MARKER, format!("a{n}\n-\nb{n}\n").as_bytes());
        assert_eq!(pc.engine.ledger.catalog[MARKER].clock.len(), 3);
    }
}

#[test]
fn different_delivery_orders_prefer_edits_over_joined_imports() {
    let (mut a, mut b, mut relay) = (Pc::automatic(), Pc::automatic(), Pc::automatic());
    let mut versions = ["one", "two", "three"];
    versions.sort_by_key(|s| blake3::hash(s.as_bytes()).to_hex());
    let [second, independent, first] = versions;
    a.write(0, MARKER, first);
    a.scan();
    sync(&mut a, &mut relay);
    b.write(0, MARKER, independent);
    b.scan();
    a.write(0, MARKER, second);
    a.scan();
    // どの端末も結果を反映する前に、三つの通信をすべて開始する。
    let (at_a, _) = pair(&a, &b, true);
    let (early, _) = pair(&relay, &b, true);
    let (late, _) = pair(&relay, &a, true);
    a.engine
        .reconcile(at_a.unwrap().remote.as_slice(), None, None)
        .unwrap();
    for received in [early, late] {
        relay
            .engine
            .reconcile(received.unwrap().remote.as_slice(), None, None)
            .unwrap();
    }
    let left = &a.engine.ledger.catalog[MARKER];
    let right = &relay.engine.ledger.catalog[MARKER];
    assert_eq!(left.clock, right.clock);
    // 初回コピー同士を先に統合しても、編集済みの版を優先する。
    assert_eq!(left.value, right.value);
    a.check(MARKER, second.as_bytes());
    sync(&mut a, &mut relay);
    sync(&mut a, &mut b);
    assert_eq!(a.engine.ledger.catalog, relay.engine.ledger.catalog);
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
    assert!(pair(&a, &relay, true).0.unwrap().remote.is_none());
    for pc in [&a, &relay] {
        for text in versions {
            let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
            assert!(
                pc.engine.ledger.catalog[MARKER]
                    .value
                    .as_ref()
                    .unwrap()
                    .hash
                    == hash
                    || pc.engine.ledger.history.iter().any(|v| v.blob.hash == hash)
            );
        }
    }
}

#[test]
fn merged_versions_converge_across_three_peers_and_immediate_follow_up_edits() {
    let (mut a, mut b, mut c) = (Pc::new(), Pc::new(), Pc::new());
    a.write(0, MARKER, "a\n-\nb\n-\nc\n");
    a.scan();
    sync(&mut a, &mut b);
    sync(&mut a, &mut c);
    a.write(0, MARKER, "A\n-\nb\n-\nc\n");
    b.write(0, MARKER, "a\n-\nB\n-\nc\n");
    c.write(0, MARKER, "a\n-\nb\n-\nC\n");
    a.scan();
    b.scan();
    c.scan();
    sync(&mut a, &mut b);
    sync(&mut b, &mut c);
    sync(&mut a, &mut c);
    for pc in [&a, &b, &c] {
        pc.check(MARKER, b"A\n-\nB\n-\nC\n");
        assert_eq!(pc.engine.ledger.catalog, a.engine.ledger.catalog);
    }
    a.write(1, MARKER, "follow-up");
    a.scan();
    sync(&mut a, &mut b);
    b.check(MARKER, b"follow-up");
    assert!(b.engine.ledger.history.iter().all(|entry| !entry.conflict));
}

#[test]
fn missing_base_or_old_catalog_does_not_block_sync() {
    let (mut a, mut b) = (Pc::automatic(), Pc::automatic());
    a.write(0, MARKER, "a\n-\nb\n");
    a.scan();
    sync(&mut a, &mut b);
    a.write(0, MARKER, "A\n-\nb\n");
    b.write(0, MARKER, "a\n-\nB\n");
    a.scan();
    b.scan();
    let base = &b.engine.ledger.history[0].blob;
    fs::remove_file(b.engine.objects.join(&base.hash)).unwrap();
    sync(&mut a, &mut b);
    a.check(MARKER, b"A\n-\nB\n");
    assert!(b.engine.ledger.history.last().unwrap().conflict);
    sync(&mut a, &mut b);
    b.check(MARKER, b"A\n-\nB\n");
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);

    // 旧版の端末が元の版の情報を省いて同じファイルと時計を返す。
    let mut legacy = serde_json::to_value(&b.engine.ledger.catalog).unwrap();
    legacy[MARKER]
        .as_object_mut()
        .unwrap()
        .remove("base")
        .unwrap();
    b.engine.ledger.catalog = Arc::new(serde_json::from_value(legacy).unwrap());
    sync(&mut a, &mut b);
    assert!(pair(&a, &b, true).0.unwrap().remote.is_none());
    a.write(0, MARKER, "one\n-\nB\n");
    b.write(0, MARKER, "A\n-\ntwo\n");
    a.scan();
    b.scan();
    Arc::make_mut(&mut b.engine.ledger.catalog)
        .get_mut(MARKER)
        .unwrap()
        .base = None;
    sync(&mut a, &mut b);
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
    assert!(a.engine.ledger.history.last().unwrap().conflict);
}

#[test]
fn unsafe_or_conflicting_inputs_keep_exact_whole_files() {
    for (path, original, left, right) in [
        (MARKER, "a\nb\nc", "a\nleft\nc", "a\nright\nc"),
        ("review/example.sh", "a\nb\nc", "A\nb\nc", "a\nb\nC"),
        ("review/example.md", "a\nb\nc", "A\0\nb\nc", "a\nb\nC"),
        ("review/notes.txt", "a\nb\nc", "A\nb\nc", "a\nb\nC"),
    ] {
        let mut pc = Pc::automatic();
        pc.write(0, MARKER, "skill");
        pc.write(0, path, original);
        pc.scan();
        pc.write(0, path, left);
        pc.write(1, path, right);
        pc.scan();
        let saved = pc.engine.ledger.history.last().unwrap();
        if path.ends_with(".txt") {
            pc.check(path, b"A\nb\nC");
            assert!(saved.merged);
        } else {
            assert!(saved.conflict);
            let copy = fs::read_to_string(pc.engine.objects.join(&saved.blob.hash)).unwrap();
            assert!(copy == left || copy == right);
            pc.check(path, if copy == left { right } else { left }.as_bytes());
        }
        assert_eq!(pc.scan(), 0);
    }
}

#[test]
fn merged_marker_must_still_pass_body_rules() {
    use model::exclusions::Target;
    let mut pc = Pc::new();
    let mut excluded = model::Exclusions::default();
    let blocked = "left\n-\nright";
    excluded.save_rule(None, Target::Body, blocked).unwrap();
    pc.engine = Engine::open_filtered(&pc.engine.data, &pc.roots, excluded).unwrap();
    pc.write(0, MARKER, "a\n-\nb");
    pc.scan();
    pc.write(0, MARKER, "left\n-\nb");
    pc.write(1, MARKER, "a\n-\nright");
    pc.scan();
    assert!(pc.engine.ledger.history.last().unwrap().conflict);
    let hash = blake3::hash(blocked.as_bytes()).to_hex().to_string();
    assert!(!pc.engine.objects.join(hash).exists());
    assert_eq!(pc.scan(), 0);
}

#[test]
fn same_name_skills_merge_by_path_on_first_sync_and_after_deletion() {
    let (mut a, mut b) = (Pc::automatic(), Pc::automatic());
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
fn paused_restart_reads_history_and_pending_copies_without_sync() {
    use runtime::{Command, Layout, Settings, Worker};

    let mut pc = Pc::new();
    pc.write(0, MARKER, "version one");
    pc.scan();
    pc.write(0, MARKER, "version two");
    pc.scan();
    assert_eq!(pc.engine.ledger.history.len(), 1);
    pc.write(0, "pending/SKILL.md", "left");
    pc.write(1, "pending/SKILL.md", "right");
    pc.scan();
    assert_eq!(pc.engine.ledger.pending().count(), 1);

    let layout = Layout {
        home: pc.dir.path().into(),
        data: pc.engine.data.clone(),
        name: "Home".into(),
    };
    let missing = pc.dir.path().join("other");
    let mut folders = pc.roots.clone();
    folders.push(missing.clone());
    layout
        .save(&Settings {
            key: model::random_key().unwrap(),
            folders,
            ..Default::default()
        })
        .unwrap();
    let file = layout.data.join("ledger.json");
    let saved = fs::read(&file).unwrap();
    pc.write(0, MARKER, "offline");
    let settings = layout.load().unwrap();
    let mut worker = Worker::start(layout, settings.clone());
    let backup = pc.engine.ledger.history[0].clone();
    worker
        .send(Command::Restore(model::Restore::File(backup)))
        .unwrap();
    worker.stop();
    let report = worker.take_report(&settings).unwrap();
    assert_eq!(report.history, pc.engine.ledger.history);
    assert_eq!(report.catalog, pc.engine.ledger.catalog);
    assert!(report.awaiting_choice);
    assert!(report.error.is_none() && report.network_error.is_none());
    assert_eq!(report.checked, 0);
    assert_eq!(report.changed, 0);
    assert!(report.peers.is_empty());
    assert_eq!(fs::read(&file).unwrap(), saved);
    assert_eq!(fs::read(pc.roots[0].join(MARKER)).unwrap(), b"offline");
    assert_eq!(fs::read(pc.roots[1].join(MARKER)).unwrap(), b"version two");
    assert!(!missing.exists());
}

#[test]
fn paused_restart_distinguishes_empty_history_from_a_damaged_ledger() {
    use runtime::{Layout, Settings, Worker};

    let dir = tempdir().unwrap();
    let layout = Layout {
        home: dir.path().into(),
        data: dir.path().join("state"),
        name: "Home".into(),
    };
    let root = dir.path().join("skills");
    let settings = Settings {
        local_only: true,
        folders: vec![root.clone()],
        ..Default::default()
    };
    let launch = |settings: Settings| {
        let mut worker = Worker::start(layout.clone(), settings.clone());
        worker.stop();
        worker.take_report(&settings)
    };
    let empty = launch(settings.clone()).unwrap();
    assert!(empty.history.is_empty() && empty.error.is_none());
    assert!(!layout.data.exists());
    fs::create_dir(&layout.data).unwrap();
    let file = layout.data.join("ledger.json");
    fs::write(&file, "{").unwrap();
    assert!(launch(Settings::default()).is_none());
    let damaged = launch(settings).unwrap();
    assert!(damaged.error.is_some());
    assert_eq!(fs::read(&file).unwrap(), b"{");
    assert!(!layout.data.join("objects").exists());
    assert!(!root.exists());
}

#[test]
fn resuming_replaces_paused_history_with_live_updates() {
    use runtime::{Command, Layout, Settings, Worker};

    let mut pc = Pc::new();
    pc.write(0, MARKER, "version one");
    pc.scan();
    pc.write(0, MARKER, "version two");
    let layout = Layout {
        home: pc.dir.path().into(),
        data: pc.engine.data.clone(),
        name: "Home".into(),
    };
    let mut settings = Settings {
        local_only: true,
        folders: pc.roots.clone(),
        ..Default::default()
    };
    let mut worker = Worker::start(layout, settings.clone());
    settings.enabled = true;
    worker.send(Command::Configure(settings.clone())).unwrap();
    worker.send(Command::Scan).unwrap();
    worker.stop();
    let report = worker.take_report(&settings).unwrap();
    assert!(report.error.is_none() && report.checked > 0);
    assert_eq!(report.history.len(), 1);
    pc.check(MARKER, b"version two");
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
fn markerless_conflict_keeps_both_tracked_edits_after_restart() {
    let mut pc = Pc::new();
    let guide = "review/guide.md";
    pc.write(0, MARKER, "skill");
    pc.write(0, guide, "initial");
    pc.scan();
    fs::remove_file(pc.roots[0].join(MARKER)).unwrap();
    pc.scan();
    pc.check(guide, b"initial");

    pc.roots.push(pc.dir.path().join("unmanaged"));
    pc.write(2, guide, "private");
    pc.write(0, guide, "left");
    pc.write(1, guide, "right");
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    pc.scan();
    for body in ["right", "left"] {
        pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
        assert_eq!(pc.scan(), 0);
        let history = &pc.engine.ledger.history;
        let event = history.last().unwrap().skill.as_ref().unwrap();
        let versions: Vec<_> = event
            .copies
            .iter()
            .map(|copy| {
                fs::read_to_string(pc.engine.objects.join(&copy.files[guide].hash)).unwrap()
            })
            .collect();
        assert!(!versions.iter().any(|text| text == "private"));
        assert!(versions.iter().any(|text| text == "left"));
        assert!(versions.iter().any(|text| text == "right"));
        let index = versions.iter().position(|text| text == body).unwrap();
        let choice = choose(&pc, index);
        pc.engine
            .reconcile_sources([], Some(&choice), None)
            .unwrap();
        for root in &pc.roots[..2] {
            assert_eq!(fs::read_to_string(root.join(guide)).unwrap(), body);
            assert!(!root.join(MARKER).exists());
        }
        assert_eq!(fs::read(pc.roots[2].join(guide)).unwrap(), b"private");
    }
}

#[test]
fn skill_conflict_keeps_complete_inputs_and_allows_switching_after_restart() {
    let mut pc = Pc::automatic();
    pc.write(0, MARKER, "A");
    pc.write(0, "review/ref/doc.md", "B");
    pc.write(0, "review/left", "only A");
    pc.write(1, MARKER, "B");
    pc.write(1, "review/ref/doc.md", "A");
    pc.write(1, "review/right", "only B");
    pc.write(0, "review-extra/SKILL.md", "unrelated");
    pc.scan();
    let combined = model::skill_files(&pc.engine.ledger.catalog, "review");
    assert_eq!(combined.len(), 4);
    assert_eq!(pc.engine.ledger.history.len(), 1);
    let saved = pc.engine.ledger.history[0].skill.as_ref().unwrap();
    assert_eq!(saved.copies.len(), 2);
    assert_eq!(
        saved.copies[0].source,
        model::Source::Folder(pc.engine.roots[0].clone())
    );
    let first = choose(&pc, 0);
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    pc.engine.reconcile_sources([], Some(&first), None).unwrap();
    pc.check(MARKER, b"A");
    pc.check("review/ref/doc.md", b"B");
    pc.check("review/left", b"only A");
    assert!(
        pc.roots
            .iter()
            .all(|root| !root.join("review/right").exists())
    );
    let saved = pc.engine.ledger.history[0].skill.as_ref().unwrap();
    assert_eq!(saved.selected, Some(0));
    assert_eq!(saved.copies[2].files, combined);
    let second = choose(&pc, 1);
    pc.engine
        .reconcile_sources([], Some(&second), None)
        .unwrap();
    pc.check(MARKER, b"B");
    pc.check("review/ref/doc.md", b"A");
    pc.check("review/right", b"only B");
    assert!(
        pc.roots
            .iter()
            .all(|root| !root.join("review/left").exists())
    );
    pc.check("review-extra/SKILL.md", b"unrelated");
    assert_eq!(pc.scan(), 0);
    let undo = choose(&pc, 2);
    pc.engine.reconcile_sources([], Some(&undo), None).unwrap();
    assert_eq!(
        model::skill_files(&pc.engine.ledger.catalog, "review"),
        combined
    );
}

#[test]
fn remote_skill_choice_converges_including_deletions() {
    let (mut a, mut b) = (Pc::automatic(), Pc::automatic());
    a.write(0, MARKER, "Home");
    a.write(0, "review/home", "home");
    b.write(0, MARKER, "Work");
    b.write(0, "review/work", "work");
    a.scan();
    b.scan();
    let (left, right) = pair(&a, &b, true);
    a.engine
        .reconcile_sources(
            [(
                "Work",
                &left.unwrap().remote.unwrap(),
                ConflictMode::Automatic,
            )],
            None,
            None,
        )
        .unwrap();
    b.engine
        .reconcile(&[right.unwrap().remote.unwrap()], None, None)
        .unwrap();
    let event = a.engine.ledger.history[0].skill.as_ref().unwrap();
    assert_eq!(event.copies.len(), 2);
    assert_eq!(
        event.copies[1].source,
        model::Source::Computer("Work".into())
    );
    let request = choose(&a, 1);
    a.engine
        .reconcile_sources([], Some(&request), None)
        .unwrap();
    sync(&mut a, &mut b);
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
    for pc in [&mut a, &mut b] {
        pc.check(MARKER, b"Work");
        pc.check("review/work", b"work");
        assert!(
            pc.roots
                .iter()
                .all(|root| !root.join("review/home").exists())
        );
        assert_eq!(
            pc.engine
                .ledger
                .history
                .iter()
                .filter(|b| b.conflict)
                .count(),
            1
        );
        assert_eq!(pc.scan(), 0);
    }
}

#[test]
fn skill_choice_checks_live_edits_exclusions_and_saved_objects_before_writing() {
    let mut pc = Pc::automatic();
    pc.write(0, MARKER, "first");
    pc.write(1, MARKER, "other");
    pc.scan();
    let stale = choose(&pc, 0);
    pc.write(1, "review/new", "keep");
    assert!(pc.engine.reconcile_sources([], Some(&stale), None).is_err());
    pc.scan();
    pc.check("review/new", b"keep");
    let saved = pc.engine.ledger.history[0].clone();
    let event = saved.skill.as_ref().unwrap();
    let loser = event
        .copies
        .iter()
        .position(|copy| copy.files[MARKER] == saved.blob)
        .unwrap();
    let request = choose(&pc, loser);
    pc.set_excluded(&["review"]);
    assert!(
        pc.engine
            .reconcile_sources([], Some(&request), None)
            .is_err()
    );
    pc.set_excluded(&[]);
    pc.scan();
    fs::write(pc.engine.objects.join(&saved.blob.hash), "corrupt").unwrap();
    let before = pc.engine.ledger.clone();
    assert!(
        pc.engine
            .reconcile_sources([], Some(&request), None)
            .is_err()
    );
    assert!(before == pc.engine.ledger);
    pc.check("review/new", b"keep");
}

#[test]
fn choosing_deleted_skill_requires_approval_and_can_be_undone() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "base");
    for i in 0..10 {
        pc.write(0, &format!("review/{i}"), "base");
    }
    pc.scan();
    fs::remove_dir_all(pc.roots[0].join("review")).unwrap();
    pc.write(1, MARKER, "updated");
    for i in 0..10 {
        pc.write(1, &format!("review/{i}"), "updated");
    }
    pc.scan();
    let delete = choose(&pc, 0);
    assert!(
        pc.engine
            .reconcile_sources([], Some(&delete), None)
            .is_err()
    );
    let (token, n) = pc.engine.pending_delete.clone().unwrap();
    assert_eq!(n, 11);
    pc.check(MARKER, b"updated");
    pc.engine
        .reconcile_sources([], Some(&delete), Some(&token))
        .unwrap();
    assert!(pc.roots.iter().all(|root| !root.join(MARKER).exists()));
    let undo = choose(&pc, 1);
    pc.engine.reconcile_sources([], Some(&undo), None).unwrap();
    pc.check(MARKER, b"updated");
    pc.check("review/9", b"updated");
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
            &storage::LocalPaths::new(&pc.engine.roots[0]),
            &pc.engine.objects,
            MARKER,
            &mut model::Tree::new(),
            &pc.engine.ledger.catalog,
        )
        .is_err()
    );
    pc.write(0, "review/Hello/a.txt", "x");
    pc.write(1, "review/hello/b.txt", "y");
    assert!(pc.engine.reconcile(&[], None, None).is_err());
}

#[test]
fn decomposed_names_keep_their_spelling_across_updates_and_deletion() {
    let mut pc = Pc::new();
    let local = "cafe\u{301}/re\u{301}fs";
    let remote = "café/réfs";
    let a = format!("{local}/guide\u{301}.md");
    let b = format!("{remote}/guidé.md");
    pc.write(0, "cafe\u{301}/SKILL.md", "skill");
    pc.write(0, &a, "first");
    pc.scan();
    assert_eq!(fs::read(pc.roots[1].join(&b)).unwrap(), b"first");
    let entries = |dir: &std::path::Path| {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let root = pc.roots[0].clone();
    let skill = root.join("cafe\u{301}");
    let dir = root.join(local);
    let before = [entries(&root), entries(&skill), entries(&dir)];
    pc.write(1, &b, "second");
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    pc.scan();
    assert_eq!(fs::read(root.join(&a)).unwrap(), b"second");
    assert_eq!([entries(&root), entries(&skill), entries(&dir)], before);
    pc.write(0, &a, "third");
    pc.write(1, &format!("{remote}/new.md"), "new");
    pc.scan();
    assert_eq!(fs::read(pc.roots[1].join(&b)).unwrap(), b"third");
    assert_eq!(fs::read(dir.join("new.md")).unwrap(), b"new");
    assert_eq!(entries(&root), before[0]);
    assert_eq!(entries(&skill), before[1]);
    fs::remove_file(pc.roots[1].join(&b)).unwrap();
    pc.scan();
    assert!(!root.join(&a).exists());
    assert_eq!(entries(&dir), [std::ffi::OsStr::new("new.md")]);
    assert_eq!(pc.scan(), 0);
}

#[test]
fn normalized_directory_collision_never_combines_distinct_folders() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "skill");
    pc.write(0, "review/café/one", "one");
    let other = "review/cafe\u{301}/two";
    if pc.roots[0].join("review/cafe\u{301}").exists() {
        // 正規化を区別しないファイルシステムでは二つ目のフォルダを作れない。
        return;
    }
    pc.write(0, other, "two");
    assert!(pc.engine.reconcile(&[], None, None).is_err());
    assert!(!pc.roots[1].join("review").exists());
    assert_eq!(fs::read(pc.roots[0].join(other)).unwrap(), b"two");
    assert_eq!(
        fs::read(pc.roots[0].join("review/café/one")).unwrap(),
        b"one"
    );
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
    // 古い除外規則を使う端末を再現する。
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
        reason: None,
        merged: false,
        skill: None,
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
fn rejected_root_preserves_observations_and_offline_edits() {
    let mut pc = Pc::automatic();
    pc.write(0, MARKER, "original");
    pc.scan();
    let data = &pc.engine.data;
    let ledger = data.join("ledger.json");
    let before = fs::read(&ledger).unwrap();

    for root in [data.as_path(), pc.dir.path(), pc.engine.objects.as_path()] {
        assert!(Engine::open(data, &[root.to_owned()]).is_err());
        assert_eq!(fs::read(&ledger).unwrap(), before);
    }

    pc.write(1, MARKER, "edited while offline");
    pc.engine = Engine::open(data, &pc.roots).unwrap();
    pc.scan();
    pc.check(MARKER, b"edited while offline");
    assert!(pc.engine.ledger.pending().next().is_none());
}

#[test]
fn a_case_only_file_rename_converges_in_both_directions() {
    let mut pc = Pc::new();
    let lower = "review/guide.md";
    let upper = "review/GUIDE.md";
    pc.write(0, MARKER, "skill");
    pc.write(0, lower, "guide");
    pc.scan();
    for (from, to) in [(lower, upper), (upper, lower)] {
        fs::rename(pc.roots[0].join(from), pc.roots[0].join(to)).unwrap();
        pc.write(0, "z/SKILL.md", to);
        pc.scan();
        pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
        assert_eq!(pc.scan(), 0);
        pc.check("z/SKILL.md", to.as_bytes());
        pc.check(to, b"guide");
        for root in &pc.roots {
            let names: Vec<_> = fs::read_dir(root.join("review"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "SKILL.md")
                .collect();
            assert_eq!(names, [std::path::Path::new(to).file_name().unwrap()]);
        }
    }
}

#[test]
fn interrupted_marker_install_retries_without_stranding_helpers() {
    for helper in ["review/A.md", "review/Z.md"] {
        for restart in [false, true] {
            let mut pc = Pc::new();
            pc.write(0, MARKER, "marker");
            pc.write(0, helper, "helper");
            pc.scan();
            // 元の同期先からオブジェクトを再取得できないよう、空の同期先に切り替える。
            pc.roots = vec![pc.dir.path().join("empty")];
            pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
            let marker = pc.engine.ledger.catalog[MARKER].value.as_ref().unwrap();
            let object = pc.engine.objects.join(&marker.hash);
            let saved = pc.dir.path().join("unavailable");
            fs::rename(&object, &saved).unwrap();
            assert!(pc.engine.reconcile(&[], None, None).is_err());
            assert!(!pc.roots[0].join(helper).exists());
            fs::rename(saved, object).unwrap();

            if restart {
                pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
            }
            assert_eq!(pc.scan(), 2);
            assert_eq!(pc.engine.skipped, 0);
            pc.check(MARKER, b"marker");
            pc.check(helper, b"helper");
            pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
            assert_eq!(pc.scan(), 0);
            assert_eq!(pc.engine.skipped, 0);
        }
    }
}

#[test]
fn interrupted_install_does_not_turn_an_unseen_edit_into_a_successor() {
    for delete in [false, true] {
        let mut pc = Pc::new();
        pc.write(0, MARKER, "original");
        pc.scan();
        // 先に書くパスを空のフォルダで塞ぎ、台帳保存後の反映だけを中断する。
        let blocked = pc.roots[1].join("review/AAA");
        fs::create_dir(&blocked).unwrap();
        pc.write(0, "review/AAA", "new");
        pc.write(0, MARKER, "first edit");
        assert!(pc.engine.reconcile(&[], None, None).is_err());
        assert_eq!(fs::read(pc.roots[1].join(MARKER)).unwrap(), b"original");
        fs::remove_dir(blocked).unwrap();
        if delete {
            fs::remove_file(pc.roots[1].join(MARKER)).unwrap();
        } else {
            pc.write(1, MARKER, "independent edit");
        }
        pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
        pc.scan();
        if delete {
            pc.check(MARKER, b"first edit");
        } else {
            assert!(pc.engine.ledger.pending().any(|s| s.name == "review"));
            assert_eq!(fs::read(pc.roots[0].join(MARKER)).unwrap(), b"first edit");
            assert_eq!(
                fs::read(pc.roots[1].join(MARKER)).unwrap(),
                b"independent edit"
            );
        }
    }
}

#[test]
fn replacing_a_directory_with_a_file_syncs_in_both_directions() {
    let mut pc = Pc::new();
    let parent = "review/guide";
    let child = "review/guide/en/intro.md";
    pc.write(0, MARKER, "skill");
    pc.write(0, child, "chapter");
    pc.scan();

    fs::remove_dir_all(pc.roots[0].join(parent)).unwrap();
    pc.write(0, parent, "single file");
    pc.write(0, "z/SKILL.md", "first");
    assert_eq!(pc.scan(), 3);
    pc.check(parent, b"single file");
    pc.check("z/SKILL.md", b"first");
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    assert_eq!(pc.scan(), 0);

    fs::remove_file(pc.roots[1].join(parent)).unwrap();
    pc.write(1, child, "updated chapter");
    pc.write(1, "z/SKILL.md", "second");
    assert_eq!(pc.scan(), 3);
    pc.check(child, b"updated chapter");
    pc.check("z/SKILL.md", b"second");
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    assert_eq!(pc.scan(), 0);
}

#[test]
fn replacing_a_directory_preserves_unmanaged_files_and_can_retry() {
    let mut pc = Pc::new();
    let parent = "review/guide";
    let private = pc.roots[1].join("review/guide/.local");
    pc.write(0, MARKER, "skill");
    pc.write(0, "review/guide/intro.md", "chapter");
    pc.scan();
    fs::write(&private, "private").unwrap();
    fs::remove_dir_all(pc.roots[0].join(parent)).unwrap();
    pc.write(0, parent, "single file");

    assert!(pc.engine.reconcile(&[], None, None).is_err());
    assert_eq!(fs::read(&private).unwrap(), b"private");
    assert_eq!(
        fs::read(pc.roots[1].join("review/guide/intro.md")).unwrap(),
        b"chapter"
    );
    fs::remove_file(&private).unwrap();
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    pc.scan();
    pc.check(parent, b"single file");
}

#[test]
fn replacing_a_directory_checks_every_child_before_removing_any() {
    let mut pc = Pc::new();
    let parent = "review/guide";
    let first = "review/guide/a.md";
    let last = "review/guide/sub/z.md";
    pc.write(0, MARKER, "skill");
    pc.write(0, first, "first");
    pc.write(0, last, "last");
    pc.scan();
    let mut observed = pc.engine.ledger.observed[&pc.engine.roots[1]]
        .as_ref()
        .clone();
    fs::remove_dir_all(pc.roots[0].join(parent)).unwrap();
    pc.write(0, parent, "single file");
    pc.engine = Engine::open(&pc.engine.data, &pc.roots[..1]).unwrap();
    pc.scan();

    // スキャン後に別のアプリが子ファイルを編集した状況を再現する。
    pc.write(1, last, "edited");
    let root = pc.roots[1].canonicalize().unwrap();
    let apply = |files: &mut model::Tree| {
        storage::install(
            &storage::LocalPaths::new(&root),
            &pc.engine.objects,
            parent,
            files,
            &pc.engine.ledger.catalog,
        )
    };
    assert!(apply(&mut observed).is_err());
    assert_eq!(fs::read(root.join(first)).unwrap(), b"first");
    assert_eq!(fs::read(root.join(last)).unwrap(), b"edited");
    pc.write(1, last, "last");
    assert_eq!(apply(&mut observed).unwrap(), 3);
    pc.check(parent, b"single file");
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
            &storage::LocalPaths::new(&pc.engine.roots[1]),
            &pc.engine.objects,
            "review/out/file",
            &mut model::Tree::new(),
            &[(
                "review/out/file".into(),
                pc.engine.ledger.catalog[MARKER].clone()
            )]
            .into(),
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
fn unchanged_scan_reuses_each_line_ending_pair_for_the_same_local_text() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "sample");
    let files = [
        ("review/a.txt", "one\r\ntwo\n"),
        ("review/b.txt", "one\ntwo\r\n"),
    ];
    for (path, original) in files {
        pc.write(0, path, original);
    }
    pc.scan();
    for (path, _) in files {
        pc.write(0, path, "one\ntwo\n");
    }
    assert_eq!(pc.scan(), 0);
    model::text::DIGEST_READS.set(0);
    for _ in 0..2 {
        assert_eq!(pc.engine.reconcile(&[], None, None).unwrap(), 0);
    }
    assert_eq!(model::text::DIGEST_READS.get(), 0);
    assert!(pc.engine.ledger.history.is_empty());
    for (path, original) in files {
        assert_eq!(
            fs::read_to_string(pc.roots[0].join(path)).unwrap(),
            "one\ntwo\n"
        );
        assert_eq!(
            fs::read_to_string(pc.roots[1].join(path)).unwrap(),
            original
        );
    }
    pc.write(0, "review/b.txt", "one\ntwo");
    assert_eq!(pc.engine.reconcile(&[], None, None).unwrap(), 1);
    pc.check("review/b.txt", b"one\ntwo");
}

#[test]
fn edit_compares_each_verified_text_once_per_reconciliation() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "sample");
    let path = "review/file.txt";
    pc.write(0, path, "a".repeat(1024 * 1024));
    pc.scan();
    for (letter, reads) in [("b", 2), ("c", 3)] {
        let content = letter.repeat(1024 * 1024);
        pc.write(0, path, &content);
        model::text::DIGEST_READS.set(0);
        assert_eq!(pc.scan(), 1);
        assert_eq!(model::text::DIGEST_READS.get(), reads);
        pc.check(path, content.as_bytes());
    }
}

#[test]
fn shared_download_is_installed_once_after_filtering_in_both_transfer_modes() {
    use model::exclusions::Target;
    for split in [false, true] {
        let (mut sender, mut receiver) = (Pc::new(), Pc::new());
        sender.write(0, MARKER, "shared");
        sender.write(0, "review/also.txt", "shared");
        sender.write(0, "private/SKILL.md", "draft");
        sender.write(0, "private/hidden.txt", "hidden");
        sender.write(0, "example/SKILL.md", "public");
        sender.write(0, "example/file.txt", "draft");
        sender.scan();
        receiver
            .engine
            .scanner
            .excluded
            .save_rule(None, Target::Body, "draft")
            .unwrap();
        receiver.scan();
        let mut snapshot = sender.snapshot();
        if !split {
            snapshot.hello.marker_first = None;
        }
        let (left, right) = pair_snapshots(
            &sender,
            &receiver,
            &snapshot,
            Arc::new(receiver.snapshot()),
            true,
        );
        left.unwrap();
        let catalog = right.unwrap().remote.unwrap();
        assert_eq!(catalog.len(), 4);
        assert!(!catalog.contains_key("private/SKILL.md"));
        assert!(
            !receiver
                .engine
                .objects
                .join(blake3::hash(b"hidden").to_hex().as_str())
                .exists()
        );
        receiver.engine.reconcile([&catalog], None, None).unwrap();
        receiver.check(MARKER, b"shared");
        receiver.check("review/also.txt", b"shared");
        receiver.check("example/file.txt", b"draft");
    }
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
fn attaching_a_deleted_skill_preserves_both_choices_across_restart() {
    for keep_deleted in [false, true] {
        for (reattach, excluded) in [(false, false), (true, false), (false, true)] {
            let mut pc = Pc::new();
            pc.write(0, MARKER, "old");
            pc.scan();
            if reattach {
                // このフォルダが作った版の時計は、フォルダを外してもカタログに残る。
                pc.engine = Engine::open(&pc.engine.data, &pc.roots[1..]).unwrap();
            } else {
                pc.roots.push(pc.dir.path().join("extra"));
                pc.write(2, MARKER, "old");
            }
            fs::remove_dir_all(pc.roots[1].join("review")).unwrap();
            pc.scan();
            let deleted = pc.engine.ledger.catalog[MARKER].clone();
            assert!(deleted.value.is_none());
            let added = if reattach { 0 } else { 2 };
            pc.write(added, "other/SKILL.md", "new");
            if excluded {
                pc.set_excluded(&["review"]);
                pc.scan();
                pc.check("other/SKILL.md", b"new");
                assert_eq!(pc.engine.ledger.suspended_imports.len(), 1);
            }
            for _ in 0..2 {
                pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
                pc.scan();
                assert_eq!(pending_reason(&pc), ReviewReason::Import);
                assert_eq!(pc.engine.ledger.catalog[MARKER], deleted);
                assert!(pc.engine.ledger.suspended_imports.is_empty());
                assert_eq!(pc.engine.ledger.pending().count(), 1);
                for (index, root) in pc.roots.iter().enumerate() {
                    assert_eq!(root.join(MARKER).exists(), index == added);
                }
                pc.check("other/SKILL.md", b"new");
            }
            let event = pc.engine.ledger.pending().next().unwrap();
            assert_eq!(event.copies.len(), 2);
            let index = event
                .copies
                .iter()
                .position(|copy| copy.files.is_empty() == keep_deleted)
                .unwrap();
            let choice = choose(&pc, index);
            pc.engine
                .reconcile_sources([], Some(&choice), None)
                .unwrap();
            assert_eq!(pc.scan(), 0);
            assert_eq!(pc.engine.ledger.pending().count(), 0);
            if keep_deleted {
                assert!(pc.roots.iter().all(|root| !root.join(MARKER).exists()));
            } else {
                pc.check(MARKER, b"old");
            }
        }
    }
}

#[test]
fn attaching_imports_in_automatic_mode_matches_the_first_scan() {
    for [first, second] in [["blue", "red"], ["red", "blue"]] {
        let mut simultaneous = Pc::automatic();
        simultaneous.write(0, MARKER, first);
        simultaneous.write(1, MARKER, second);
        simultaneous.scan();
        let expected = fs::read(simultaneous.roots[0].join(MARKER)).unwrap();
        simultaneous.check(MARKER, &expected);

        let mut pc = Pc::automatic();
        pc.write(0, MARKER, first);
        pc.scan();
        pc.roots.push(pc.dir.path().join("extra"));
        pc.write(2, MARKER, second);
        pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
        pc.engine.conflict_mode = ConflictMode::Automatic;
        pc.scan();
        pc.check(MARKER, &expected);
        assert_eq!(pc.scan(), 0);
        assert_eq!(pc.engine.ledger.pending().count(), 0);
    }
}

#[test]
fn recreating_a_deleted_skill_in_an_existing_folder_is_an_edit() {
    for excluded in [false, true] {
        let mut pc = Pc::new();
        pc.write(0, MARKER, "first");
        pc.scan();
        fs::remove_dir_all(pc.roots[0].join("review")).unwrap();
        pc.scan();
        let deleted = pc.engine.ledger.catalog[MARKER].clone();
        if excluded {
            pc.set_excluded(&["review"]);
            pc.scan();
        }
        pc.write(1, MARKER, "recreated");
        pc.set_excluded(&[]);
        pc.scan();
        pc.check(MARKER, b"recreated");
        assert_eq!(pc.engine.ledger.pending().count(), 0);
        assert!(pc.engine.ledger.catalog[MARKER].supersedes(&deleted));
    }
}

#[test]
fn attaching_a_stale_copy_keeps_the_synced_file_and_backs_up_the_import() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "original");
    pc.scan();
    pc.write(1, MARKER, "synced");
    pc.scan();
    let synced = pc.engine.ledger.catalog[MARKER].clone();
    let extra = pc.dir.path().join("extra");
    pc.roots.push(extra);
    pc.write(2, MARKER, "older copy");
    pc.write(2, "review/guide.md", "new file");
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    pc.engine.conflict_mode = ConflictMode::Automatic;
    pc.scan();
    pc.check(MARKER, b"synced");
    pc.check("review/guide.md", b"new file");
    assert_eq!(pc.engine.ledger.catalog[MARKER], synced);
    let saved = pc.engine.ledger.history.last().unwrap().clone();
    assert!(saved.conflict);
    assert_eq!(pc.scan(), 0);
    assert!(pc.engine.reconcile(&[], Some(&saved), None).is_err());
    let choice = choose(&pc, 1);
    pc.engine
        .reconcile_sources([], Some(&choice), None)
        .unwrap();
    pc.check(MARKER, b"older copy");
}

fn choose(pc: &Pc, index: usize) -> model::Restore {
    let ledger = &pc.engine.ledger;
    let event = ledger
        .history
        .iter()
        .rev()
        .find_map(|b| b.skill.clone())
        .unwrap();
    model::Restore::Skill {
        expected: Arc::new(model::skill_files(&ledger.catalog, &event.name)),
        event,
        index,
    }
}

#[test]
fn metadata_is_kept_as_a_unit_when_merging_skill_instructions() {
    let base = "---\nname: review\nversion: 1\ndescription: check\n---\n\nbody\n";
    let left = base.replace("review", "new-name");
    for separate in [true, false] {
        let mut pc = Pc::new();
        pc.write(0, MARKER, base);
        pc.scan();
        let right = if separate {
            base.replace("body", "instructions")
        } else {
            base.replace("check", "inspect")
        };
        pc.write(0, MARKER, &left);
        pc.write(1, MARKER, &right);
        pc.scan();
        if separate {
            pc.check(MARKER, left.replace("body", "instructions").as_bytes());
        } else {
            assert!(pc.engine.ledger.history.last().unwrap().conflict);
            let installed = fs::read_to_string(pc.roots[0].join(MARKER)).unwrap();
            assert!(installed == left || installed == right);
        }
    }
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
fn markerless_folders_do_not_publish_new_files() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "skill");
    pc.write(0, "review/docs/guide.md", "old");
    pc.scan();
    fs::remove_file(pc.roots[0].join(MARKER)).unwrap();
    pc.write(0, "review/docs/guide.md", "updated");
    pc.write(0, "review/docs/local.md", "private");
    pc.write(0, "review/new/data.txt", "private");
    pc.scan();
    pc.scan();
    pc.check("review/docs/guide.md", b"updated");
    for path in ["review/docs/local.md", "review/new/data.txt"] {
        assert!(!pc.engine.ledger.catalog.contains_key(path));
        assert!(!pc.roots[1].join(path).exists());
    }
    pc.write(0, MARKER, "restored");
    pc.scan();
    pc.check("review/docs/local.md", b"private");
    pc.check("review/new/data.txt", b"private");
}

#[test]
fn markerless_folders_only_keep_tracking_their_own_files() {
    let mut pc = Pc::new();
    pc.write(0, "review0/SKILL.md", "skill");
    pc.write(0, "review0/sub/notes.md", "first");
    pc.scan();
    pc.write(0, "review/private.md", "unmanaged");
    fs::remove_file(pc.roots[0].join("review0/SKILL.md")).unwrap();
    pc.scan();
    pc.write(0, "review0/sub/notes.md", "second");
    pc.scan();
    pc.check("review0/sub/notes.md", b"second");
    assert!(!pc.roots[1].join("review").exists());
    assert!(!pc.engine.ledger.catalog.contains_key("review/private.md"));
}

#[test]
#[ignore = "管理外フォルダを含むスキャンのベンチマーク"]
fn benchmark_unmanaged_folders() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "skill");
    pc.scan();
    let engine = &mut pc.engine;
    let root = &engine.roots[0];
    let catalog = &engine.ledger.catalog;
    let blob = catalog[MARKER].value.as_ref().unwrap();
    // 前回の記録だけを増やし、ディスク上のファイル数を揃えて探索コストを測る。
    for folders in [0, 128] {
        for i in 0..folders {
            fs::create_dir(root.join(format!("other-{i}"))).unwrap();
        }
        for files in [0, 8192] {
            let previous = (0..files)
                .map(|i| (format!("review/{i}"), blob.clone()))
                .collect();
            let mut scan = || {
                let result = engine
                    .scanner
                    .scan(root, &engine.objects, catalog, &previous)
                    .unwrap();
                assert_eq!(result.skipped.len(), folders);
                assert_eq!(result.files.len(), 1);
            };
            scan();
            for _ in 0..7 {
                let start = std::time::Instant::now();
                scan();
                println!(
                    "folders={folders} files={files} {} µs",
                    start.elapsed().as_micros()
                );
            }
        }
    }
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
fn attaching_a_copy_while_excluded_does_not_publish_it() {
    for exclude in [false, true] {
        let (mut a, mut b) = (Pc::new(), Pc::new());
        for text in ["base", "current"] {
            a.write(0, MARKER, text);
            a.scan();
            sync(&mut a, &mut b);
        }
        let current = a.snapshot().catalog[MARKER].clone();
        b.roots.push(b.dir.path().join("extra"));
        b.write(2, MARKER, "stale");
        if exclude {
            b.set_excluded(&["review"]);
            b.scan();
            assert!(!b.snapshot().catalog.contains_key(MARKER));
        }
        b.set_excluded(&[]);
        b.scan();
        sync(&mut a, &mut b);
        assert_eq!(b.engine.ledger.pending().count(), 1);
        assert_eq!(pending_reason(&b), ReviewReason::Import);
        assert_eq!(b.engine.ledger.catalog[MARKER], current);
        for root in &b.roots[..2] {
            assert_eq!(fs::read(root.join(MARKER)).unwrap(), b"current");
        }
        assert_eq!(fs::read(b.roots[2].join(MARKER)).unwrap(), b"stale");
        assert_eq!(a.engine.ledger.pending().count(), 0);
        assert_eq!(a.snapshot().catalog[MARKER], current);
        a.check(MARKER, b"current");
    }
}

#[test]
fn resuming_a_legacy_ledger_does_not_guess_the_previous_copy() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "current");
    pc.scan();
    pc.set_excluded(&["review"]);
    pc.scan();
    pc.write(1, MARKER, "unknown");
    let file = pc.engine.data.join("ledger.json");
    let mut legacy = serde_json::to_value(&pc.engine.ledger).unwrap();
    legacy.as_object_mut().unwrap().remove("suspended_observed");
    storage::save_json(&file, &legacy).unwrap();
    pc.set_excluded(&[]);
    pc.scan();
    assert_eq!(pending_reason(&pc), ReviewReason::Import);
    assert_eq!(fs::read(pc.roots[0].join(MARKER)).unwrap(), b"current");
    assert_eq!(fs::read(pc.roots[1].join(MARKER)).unwrap(), b"unknown");
}

#[test]
fn excluding_a_pending_copy_keeps_the_other_peers_choice() {
    for exclude in [false, true] {
        let (mut a, mut b) = (Pc::new(), Pc::new());
        a.write(0, MARKER, "left");
        b.write(0, MARKER, "right");
        a.scan();
        b.scan();
        sync(&mut a, &mut b);
        let pending = b.engine.ledger.pending().next().unwrap().clone();
        if exclude {
            b.set_excluded(&["review"]);
            b.scan();
        }
        let choice = choose(&a, 0);
        a.engine.reconcile_sources([], Some(&choice), None).unwrap();
        b.set_excluded(&[]);
        b.scan();
        assert_eq!(b.engine.ledger.pending().next(), Some(&pending));
        assert!(!b.snapshot().catalog.contains_key(MARKER));
        b.check(MARKER, b"right");
        for _ in 0..2 {
            sync(&mut a, &mut b);
            for pc in [&a, &b] {
                assert_eq!(pc.engine.ledger.pending().count(), 0);
                assert_eq!(
                    pc.snapshot().catalog[MARKER],
                    a.engine.ledger.catalog[MARKER]
                );
                pc.check(MARKER, b"left");
            }
        }
    }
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
    let mut excluded = pc.engine.scanner.excluded.clone();
    storage::BodyCache::default()
        .resolve_rules(&pc.roots, &mut excluded, None)
        .unwrap();
    storage::management::Removal::new(pc.roots.clone(), selected, &excluded)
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
    let mut pc = Pc::new();
    pc.write(0, "alpha/SKILL.md", "keep");
    pc.write(0, MARKER, "before");
    let stale = removal(&pc, &["alpha", "review"]);
    pc.write(0, MARKER, "changed after confirmation");
    assert!(pc.engine.remove_skills(&stale).is_err());
    assert!(pc.roots[0].join("alpha/SKILL.md").exists());
    let stale = removal(&pc, &["alpha", "review"]);
    pc.write(1, MARKER, "new location");
    assert!(pc.engine.remove_skills(&stale).is_err());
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
    let mut worker = runtime::Worker::start(
        layout,
        runtime::Settings {
            excluded_skills: a.engine.scanner.excluded.clone(),
            ..Default::default()
        },
    );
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

#[test]
fn removing_body_excluded_copies_is_local_across_restart() {
    use model::exclusions::Target;
    for paused in [false, true] {
        let (mut a, mut b) = (Pc::new(), Pc::new());
        let mut rules = model::Exclusions::default();
        rules
            .save_rule(None, Target::Body, "other keyword")
            .unwrap();
        rules.save_rule(None, Target::Body, "draft").unwrap();
        a.engine = Engine::open_filtered(&a.engine.data, &a.roots, rules.clone()).unwrap();
        a.write(0, MARKER, "public");
        a.write(0, "review/help", "notes");
        a.write(0, "normal/SKILL.md", "remove");
        a.scan();
        sync(&mut a, &mut b);
        assert!(!a.engine.scanner.excluded.matches(MARKER));

        a.write(0, MARKER, "draft");
        storage::BodyCache::default()
            .resolve_rules(&a.roots, &mut rules, None)
            .unwrap();
        assert!(rules.matches(MARKER));
        if !paused {
            a.scan();
        }
        let request = removal(&a, &["review", "normal"]);
        if paused {
            let layout = runtime::Layout {
                home: a.dir.path().into(),
                data: a.engine.data.clone(),
                name: "test".into(),
            };
            let settings = runtime::Settings {
                key: model::random_key().unwrap(),
                folders: a.roots.clone(),
                excluded_skills: rules.clone(),
                ..Default::default()
            };
            let mut worker = runtime::Worker::start(layout, settings);
            let (tx, rx) = std::sync::mpsc::channel();
            worker.send(runtime::Command::Remove(request, tx)).unwrap();
            rx.recv_timeout(std::time::Duration::from_secs(30))
                .unwrap()
                .unwrap();
            worker.stop();
        } else {
            a.engine.remove_skills(&request).unwrap();
            a.scan();
        }
        // 無関係のルールを外しても、削除時の一致は番号に依存しない。
        rules.remove_rule(0);
        for _ in 0..2 {
            a.engine = Engine::open_filtered(&a.engine.data, &a.roots, rules.clone()).unwrap();
            a.scan();
            sync(&mut a, &mut b);
            b.check(MARKER, b"public");
            b.check("review/help", b"notes");
            assert!(a.roots.iter().all(|r| !r.join("review").exists()));
            assert!(!a.snapshot().catalog.contains_key(MARKER));
            assert!(b.roots.iter().all(|r| !r.join("normal").exists()));
        }
        if paused {
            rules.remove_rule(0);
        } else {
            rules.allow_exception("review");
        }
        a.engine = Engine::open_filtered(&a.engine.data, &a.roots, rules).unwrap();
        assert!(a.engine.ledger.removed_by_rule.is_empty());
        a.scan();
        sync(&mut a, &mut b);
        a.check(MARKER, b"public");
        b.check(MARKER, b"public");
    }
}

#[test]
fn paused_removal_keeps_unrelated_suspensions_with_incomplete_body_hits() {
    let mut pc = Pc::new();
    for name in ["held", "removed", "active", "selected"] {
        pc.write(0, &format!("{name}/SKILL.md"), "clean");
    }
    pc.scan();
    for name in ["held", "removed"] {
        pc.write(0, &format!("{name}/SKILL.md"), "hidden\u{200b}");
    }
    pc.scan();
    pc.engine
        .remove_skills(&removal(&pc, &["removed"]))
        .unwrap();
    let before = &pc.engine.ledger;
    assert!(before.removed_by_rule.contains_key("removed"));
    assert!(before.suspended.contains_key("held/SKILL.md"));
    assert!(before.catalog.contains_key("active/SKILL.md"));

    // 画面の判定に抜けと古い一致があっても、対象外の版を移動しない。
    let mut partial = model::Exclusions::default();
    Arc::make_mut(&mut partial.body_hits).insert("active".into(), RuleMatch::Invisible);
    let request = removal(&pc, &["selected"]);
    engine::remove_paused(&pc.engine.data, &partial, &request).unwrap();
    assert!(engine::read_ledger(&pc.engine.data).unwrap().as_ref() == Some(before));
    assert!(pc.roots.iter().all(|root| !root.join("selected").exists()));
}

#[test]
fn changed_removal_scope_bypasses_cached_body_even_with_same_size_and_time() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "clean");
    pc.scan();
    let request = removal(&pc, &["review"]);
    let path = pc.roots[0].join(MARKER);
    let modified = path.metadata().unwrap().modified().unwrap();
    pc.write(0, MARKER, "a\u{200b}b");
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert!(pc.engine.remove_skills(&request).is_err());
    assert!(pc.roots.iter().all(|root| root.join(MARKER).exists()));
    pc.engine.reconcile(&[], None, None).unwrap();
    assert!(pc.engine.ledger.suspended.contains_key(MARKER));
}

#[test]
fn removal_rechecks_the_exclusion_scope_and_preserves_the_ledger_on_failure() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "public");
    pc.scan();
    pc.engine = Engine::open_filtered(&pc.engine.data, &pc.roots, keyword_rules()).unwrap();
    let file = pc.engine.data.join("ledger.json");
    let saved = fs::read(&file).unwrap();
    pc.write(0, MARKER, "社外秘");
    let request = removal(&pc, &["review"]);
    let stale = storage::management::Removal::new(
        pc.roots.clone(),
        request.selected.clone(),
        &model::Exclusions::default(),
    );
    assert!(pc.engine.remove_skills(&stale).is_err());
    assert!(!pc.roots[0].join(".skills-sync-trash").exists());
    fs::write(pc.roots[1].join(".skills-sync-trash"), "blocked").unwrap();
    assert!(pc.engine.remove_skills(&request).is_err());
    assert_eq!(fs::read(file).unwrap(), saved);
    assert!(pc.engine.ledger.removed_by_rule.is_empty());
    assert_eq!(
        fs::read(pc.roots[0].join(MARKER)).unwrap(),
        "社外秘".as_bytes()
    );
    assert_eq!(fs::read(pc.roots[1].join(MARKER)).unwrap(), b"public");
}

#[cfg(unix)]
#[test]
fn management_rejects_link_substitution_and_linked_trash() {
    use std::os::unix::fs::symlink;
    let mut pc = Pc::new();
    pc.write(0, MARKER, "user");
    let request = removal(&pc, &["review"]);
    let original = pc.dir.path().join("elsewhere");
    let path = pc.roots[0].join("review");
    fs::rename(&path, &original).unwrap();
    symlink(&original, &path).unwrap();
    assert!(pc.engine.remove_skills(&request).is_err());
    assert_eq!(fs::read(original.join("SKILL.md")).unwrap(), b"user");
    fs::remove_file(&path).unwrap();
    fs::rename(&original, &path).unwrap();
    symlink(&pc.roots[1], pc.roots[0].join(".skills-sync-trash")).unwrap();
    assert!(pc.engine.remove_skills(&removal(&pc, &["review"])).is_err());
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
fn body_rules_do_not_invent_replacement_characters_at_read_boundaries() {
    use model::exclusions::Target;
    let mut rules = model::Exclusions::default();
    rules.save_rule(None, Target::Body, "�").unwrap();
    for offset in [32767, 32768 + 19, 32768 + 18] {
        let text = format!("{}日本語{}", "a".repeat(offset), "b".repeat(64));
        assert_eq!(rules.body_match(text.as_bytes()).unwrap(), None);
    }
    let actual = format!("{}�", "a".repeat(32768 + 19));
    assert_eq!(rules.body_match(actual.as_bytes()).unwrap(), Some(0));
}

#[test]
fn body_rules_normalize_across_file_and_search_boundaries() {
    use model::exclusions::Target;
    let dir = tempdir().unwrap();
    let file = dir.path().join("SKILL.md");
    for (needle, suffix, offset) in [
        ("か", "か\u{3099}", 32785),
        ("か", "が", 32785),
        ("cafe", "CAFE\u{301}", 32788),
        ("cafe", "CAFÉ", 32788),
        ("が", "か\u{3099}", 32767),
        ("café日本", "CAFE\u{301}日本", 32766),
        ("cafe", "CAFE", 32768),
    ] {
        let mut rules = model::Exclusions::default();
        rules.save_rule(None, Target::Body, needle).unwrap();
        for n in offset - 1..=offset + 1 {
            let body = format!("{}{suffix}", "x".repeat(n));
            fs::write(&file, &body).unwrap();
            let expected = model::skill_key(&body)
                .contains(&model::skill_key(needle))
                .then_some(0);
            for extra in [false, true] {
                let mut rules = rules.clone();
                if extra {
                    rules.save_rule(None, Target::Body, "nevermatch").unwrap();
                }
                assert_eq!(
                    rules.body_match(fs::File::open(&file).unwrap()).unwrap(),
                    expected,
                    "{needle} {suffix} {n} {extra}"
                );
            }
        }
    }
}

#[test]
fn body_rules_handle_short_reads_and_incomplete_utf8_at_eof() {
    use model::exclusions::Target;
    use std::io::Read;

    struct Short<'a>(&'a [u8], usize);
    impl Read for Short<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let len = self.1.min(buf.len());
            self.0.read(&mut buf[..len])
        }
    }

    for (needle, bytes) in [
        ("か", "か\u{3099}".as_bytes()),
        ("が", "か\u{3099}".as_bytes()),
        ("cafe", "CAFE\u{301}".as_bytes()),
        ("café", "CAFE\u{301}".as_bytes()),
        ("�", "日本語".as_bytes()),
        ("��", b"\xff\xe3\x81\x8b".as_slice()),
        ("�", b"\xf0\x9f".as_slice()),
    ] {
        let mut rules = model::Exclusions::default();
        rules.save_rule(None, Target::Body, needle).unwrap();
        let expected = model::skill_key(&String::from_utf8_lossy(bytes))
            .contains(&model::skill_key(needle))
            .then_some(0);
        for size in 1..=bytes.len() {
            assert_eq!(
                rules.body_match(Short(bytes, size)).unwrap(),
                expected,
                "{needle} {bytes:?} {size}"
            );
        }
    }
}

#[test]
fn body_rules_stop_at_a_confirmed_match_and_propagate_read_errors() {
    use model::exclusions::Target;
    use std::io::{self, Read};

    struct Failure;
    impl Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("read failed"))
        }
    }

    let mut rules = model::Exclusions::default();
    rules.save_rule(None, Target::Body, "か").unwrap();
    let padding = "x".repeat(32768 - "か".len());
    let early = format!("か{padding}");
    let pending = format!("{padding}か");
    assert_eq!(
        rules.body_match(early.as_bytes().chain(Failure)).unwrap(),
        Some(0)
    );
    assert!(rules.body_match(pending.as_bytes().chain(Failure)).is_err());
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
    excluded.body_hits = Arc::new([("other".to_string(), RuleMatch::Keyword(1))].into());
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
fn rule_exception_applies_to_merges_and_history_even_after_the_match_changes() {
    use model::exclusions::Target;
    let mut pc = Pc::new();
    let mut rules = model::Exclusions::default();
    rules
        .save_rule(None, Target::Body, "left\n-\nright")
        .unwrap();
    rules.allow_exception("Review");
    pc.engine = Engine::open_filtered(&pc.engine.data, &pc.roots, rules).unwrap();
    pc.write(0, MARKER, "a\n-\nb");
    pc.scan();
    pc.write(0, MARKER, "left\n-\nb");
    pc.write(1, MARKER, "a\n-\nright");
    pc.scan();
    pc.check(MARKER, b"left\n-\nright");
    pc.write(0, MARKER, "edited");
    pc.scan();
    pc.check(MARKER, b"edited");
    let backup = pc.engine.ledger.history.last().unwrap().clone();
    pc.engine.reconcile(&[], Some(&backup), None).unwrap();
    pc.check(MARKER, b"left\n-\nright");
    assert_eq!(pc.scan(), 0);
}

#[test]
fn rule_exceptions_are_exact_local_and_reversible() {
    use model::exclusions::Target;
    let mut rules = model::Exclusions::from(vec!["Draft-Café".into(), "local".into()]);
    rules.save_rule(None, Target::Name, "draft").unwrap();
    rules.save_rule(None, Target::Either, "café").unwrap();
    assert!(rules.set("Draft-Café", false));
    assert!(!rules.set("draft-cafe\u{301}", false));
    assert!(!rules.set("unrelated", false));
    assert_eq!(rules.names().len(), 1);
    assert_eq!(rules.exceptions().len(), 1);
    assert!(!rules.matches("DRAFT-CAFE\u{301}/helper"));
    assert!(rules.matches("Draft-Café-extra/SKILL.md"));
    assert!(rules.matches("local/SKILL.md"));
    assert_eq!(rules.rule_for("draft-café"), Some(RuleMatch::Keyword(0)));
    let saved = serde_json::to_value(&rules).unwrap();
    assert_eq!(saved["rule_exceptions"], serde_json::json!(["Draft-Café"]));
    let mut loaded: model::Exclusions = serde_json::from_value(saved).unwrap();
    assert!(!loaded.matches("DRAFT-CAFÉ/SKILL.md"));
    loaded.remove_rule(0);
    assert!(!loaded.matches("Draft-Café/SKILL.md"));
    assert!(loaded.set("draft-Café", true));
    assert!(loaded.matches("draft-café/SKILL.md"));
    assert_eq!(loaded.exceptions().len(), 0);
    loaded.remove_rule(0);
    assert!(!loaded.matches("draft-café/SKILL.md"));
    assert!(loaded.matches("local/data"));
    assert!(
        serde_json::to_value(loaded)
            .unwrap()
            .get("rule_exceptions")
            .is_none()
    );
}

#[test]
fn local_sync_requires_explicit_setup_and_survives_pause_and_restart() {
    let temp = tempdir().unwrap();
    let layout = runtime::Layout {
        home: temp.path().into(),
        data: temp.path().join("state"),
        name: "Home".into(),
    };
    fs::create_dir(&layout.data).unwrap();
    let mut settings = layout.load().unwrap();
    assert!(!settings.configured());
    settings.folders.push(temp.path().join("work"));
    settings.enabled = true;
    assert!(layout.save(&settings).is_err());
    settings.local_only = true;
    for enabled in [true, false, true] {
        settings.enabled = enabled;
        layout.save(&settings).unwrap();
        settings = layout.load().unwrap();
        assert_eq!(settings.enabled, enabled);
        assert!(settings.configured() && settings.local_only && settings.key.is_empty());
        assert_eq!(settings.folders.len(), 2);
    }
    settings.key = model::random_key().unwrap();
    assert!(layout.save(&settings).is_err());
    settings.local_only = false;
    layout.save(&settings).unwrap();
    assert_eq!(layout.load().unwrap().invite(), settings.invite());
}

#[test]
fn local_worker_fills_missing_files_when_a_rule_exception_is_enabled() {
    use runtime::{Command, Report, Settings, Worker};
    use std::time::{Duration, Instant};

    fn wait_for(worker: &Worker, ready: impl Fn(&Report) -> bool) -> Report {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(report) = worker.reports.lock().unwrap().take() {
                assert!(report.error.is_none(), "{:?}", report.error);
                assert!(report.network_error.is_none(), "{:?}", report.network_error);
                assert!(report.peers.is_empty());
                if ready(&report) {
                    return report;
                }
            }
            assert!(Instant::now() < deadline, "no matching sync report");
            thread::sleep(Duration::from_millis(20));
        }
    }

    let temp = tempdir().unwrap();
    let layout = runtime::Layout {
        home: temp.path().into(),
        data: temp.path().join("state"),
        name: "Test".into(),
    };
    let roots = ["home", "work", "other"].map(|dir| temp.path().join(dir));
    for (root, count) in roots.iter().zip([83, 83, 75]) {
        fs::create_dir_all(root.join("review")).unwrap();
        fs::write(root.join(MARKER), "社外秘").unwrap();
        for i in 1..count {
            fs::write(root.join(format!("review/{i}.md")), i.to_string()).unwrap();
        }
    }
    let mut settings = Settings {
        enabled: true,
        local_only: true,
        folders: roots.to_vec(),
        excluded_skills: keyword_rules(),
        ..Default::default()
    };
    let mut worker = Worker::start(layout, settings.clone());
    let before = wait_for(&worker, |r| r.checked > 0);
    assert!(before.skills.is_empty());
    settings.excluded_skills = before.rule_matches.as_deref().unwrap().clone();
    assert!(settings.excluded_skills.matches(MARKER));
    assert!(!roots[2].join("review/82.md").exists());

    assert!(settings.excluded_skills.set("review", false));
    worker.send(Command::Configure(settings)).unwrap();
    let synced = wait_for(&worker, |r| !r.skills.is_empty());
    assert!(synced.inventory_changed_since(&before));
    assert_eq!(synced.changed, 8);
    assert_eq!(*synced.skills, [("review".to_string(), 83)]);
    let skills = storage::management::inventory(&roots, None).unwrap();
    assert_eq!(skills[0].locations.len(), 3);
    assert!(skills[0].locations.iter().all(|copy| copy.files == 83));

    fs::write(roots[2].join("review/82.md"), "updated").unwrap();
    worker.send(Command::Scan).unwrap();
    let after = wait_for(&worker, |r| r.changed > synced.changed);
    assert!(after.inventory_changed_since(&synced));
    for root in roots {
        assert_eq!(
            fs::read_to_string(root.join("review/82.md")).unwrap(),
            "updated"
        );
    }
    worker.stop();
}

#[test]
fn inventory_refresh_tracks_installs_and_catalog_changes_but_not_idle_checks() {
    let before = runtime::Report {
        checked: 1,
        ..Default::default()
    };
    let mut after = before.clone();
    after.checked += 1;
    assert!(!after.inventory_changed_since(&before));
    after.changed += 1;
    assert!(after.inventory_changed_since(&before));
    after.changed = before.changed;
    after.catalog = Arc::new(model::Catalog::new());
    assert!(after.inventory_changed_since(&before));
}

#[test]
fn rule_exceptions_sync_both_ways_and_resume_filtering_without_deleting() {
    for legacy in [false, true] {
        let (mut a, mut b) = (Pc::new(), Pc::new());
        a.write(0, MARKER, "社外秘");
        a.write(0, "review/asset", "shared");
        a.write(0, "review-extra/SKILL.md", "社外秘");
        a.write(0, "my-draft/SKILL.md", "社外秘");
        a.write(0, "my-draft/.hidden", "ignored");
        a.engine = Engine::open_filtered(&a.engine.data, &a.roots, keyword_rules()).unwrap();
        a.scan();
        assert!(a.engine.ledger.catalog.is_empty());
        let mut rules = a.engine.scanner.excluded.clone();
        assert!(rules.set("Review", false));
        assert!(rules.set("MY-DRAFT", false));
        a.engine = Engine::open_filtered(&a.engine.data, &a.roots, rules).unwrap();
        a.scan();
        a.check("review/asset", b"shared");
        a.check("my-draft/SKILL.md", "社外秘".as_bytes());
        assert!(!a.roots[1].join("review-extra").exists());
        assert!(!a.roots[1].join("my-draft/.hidden").exists());
        assert!(storage::watched_path(
            &a.roots,
            &a.roots[0].join(MARKER),
            &a.engine.scanner.excluded
        ));
        sync(&mut a, &mut b);
        b.check(MARKER, "社外秘".as_bytes());
        b.check("review/asset", b"shared");
        b.check("my-draft/SKILL.md", "社外秘".as_bytes());
        assert!(!b.roots[0].join("review-extra").exists());

        b.write(0, MARKER, "社外秘 2");
        b.write(0, "my-draft/SKILL.md", "社外秘 3");
        b.write(0, "other/SKILL.md", "社外秘");
        b.scan();
        let mut sender = b.snapshot();
        if legacy {
            sender.hello.marker_first = None;
        }
        let receiver = a.snapshot();
        assert!(
            !serde_json::to_string(&receiver.hello)
                .unwrap()
                .contains("Review")
        );
        let (left, right) = pair_snapshots(&a, &b, &receiver, Arc::new(sender), true);
        right.unwrap();
        a.engine
            .reconcile(left.unwrap().remote.as_slice(), None, None)
            .unwrap();
        a.check(MARKER, "社外秘 2".as_bytes());
        a.check("my-draft/SKILL.md", "社外秘 3".as_bytes());
        assert!(!a.roots[0].join("other").exists());

        let mut rules = a.engine.scanner.excluded.clone();
        assert!(rules.set("review", true));
        a.engine = Engine::open_filtered(&a.engine.data, &a.roots, rules).unwrap();
        a.scan();
        assert!(a.engine.ledger.suspended.contains_key(MARKER));
        b.write(0, MARKER, "社外秘 4");
        b.scan();
        sync(&mut a, &mut b);
        a.check(MARKER, "社外秘 2".as_bytes());
        b.check(MARKER, "社外秘 4".as_bytes());
    }
}

#[test]
#[cfg(windows)]
fn locked_marker_only_blocks_sync_when_the_body_needs_checking() {
    use std::os::windows::fs::OpenOptionsExt;

    let mut pc = Pc::new();
    pc.write(0, MARKER, "社外秘");
    pc.write(0, "review-extra/SKILL.md", "public");
    let _locked = File::options()
        .read(true)
        .share_mode(0)
        .open(pc.roots[0].join(MARKER))
        .unwrap();
    let mut rules = keyword_rules();
    assert!(rules.set("ReVieW", true));
    pc.engine = Engine::open_filtered(&pc.engine.data, &pc.roots, rules).unwrap();
    assert_eq!(pc.scan(), 1);
    pc.check("review-extra/SKILL.md", b"public");
    assert!(!pc.roots[1].join(MARKER).exists());
    assert!(!pc.engine.ledger.catalog.contains_key(MARKER));

    // 個別除外を外したら、本文を確認できるまで同期してはいけない。
    assert!(Engine::open_filtered(&pc.engine.data, &pc.roots, keyword_rules()).is_err());
}

#[test]
fn management_can_preview_body_rules_for_manually_excluded_skills() {
    let pc = Pc::new();
    pc.write(0, MARKER, "社外秘");
    let mut rules = keyword_rules();
    assert!(rules.set("review", true));
    storage::BodyCache::default()
        .resolve_rules(&pc.roots, &mut rules, None)
        .unwrap();
    assert_eq!(rules.rule_for("review"), Some(RuleMatch::Keyword(1)));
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
            // 本文の先行送信に対応した端末には、除外したスキルの補助ファイルを要求しない。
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
    rules.body_hits = Arc::new([("review".to_owned(), RuleMatch::Keyword(1))].into());
    assert!(rules.save_rule(Some(1), Target::Name, " DRAFT ").is_err());
    assert_eq!(rules.rule_for("review"), Some(RuleMatch::Keyword(1)));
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
    assert_eq!(
        rules.rule_for(&model::skill_key("my-CAFE\u{301}")),
        Some(RuleMatch::Keyword(1))
    );
    assert_eq!(
        rules.body_match("My CAFÉ guide".as_bytes()).unwrap(),
        Some(1)
    );
    assert!(!rules.matches("other/café"));
    rules.save_rule(Some(1), Target::Name, "café").unwrap();
    assert!(rules.has_body_rules());
    rules.exclude_invisible = false;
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
    assert_eq!(
        a.engine.scanner.excluded.body_hits["left-body"],
        RuleMatch::Keyword(0)
    );
    // 名前で除外できるスキルは本文も要求しない。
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

#[test]
fn sync_guard_late_join_cannot_relay_an_old_copy() {
    for future in [false, true] {
        let (mut a, mut b, mut c) = (Pc::automatic(), Pc::automatic(), Pc::automatic());
        a.write(0, MARKER, "old\n");
        a.scan();
        sync(&mut a, &mut c);
        a.write(0, MARKER, "new\n");
        a.scan();
        sync(&mut a, &mut c);
        b.write(0, MARKER, "old\n");
        let day = std::time::Duration::from_secs(86400);
        let now = std::time::SystemTime::now();
        fs::File::options()
            .write(true)
            .open(b.roots[0].join(MARKER))
            .unwrap()
            .set_modified(if future { now + day } else { now - day })
            .unwrap();
        b.scan();
        sync(&mut b, &mut a);
        sync(&mut b, &mut c);
        sync(&mut a, &mut c);
        for pc in [&a, &b, &c] {
            pc.check(MARKER, b"new\n");
            assert_eq!(pc.engine.ledger.catalog, a.engine.ledger.catalog);
        }
        assert!(!c.engine.ledger.history.iter().any(|entry| entry.conflict));
        let old = choose(&a, 1);
        a.engine.reconcile_sources([], Some(&old), None).unwrap();
        sync(&mut a, &mut c);
        c.check(MARKER, b"old\n");
    }
}

#[test]
fn sync_guard_offline_peer_keeps_the_body_edit() {
    for change_endings in [false, true] {
        let (mut a, mut b, mut c) = (Pc::new(), Pc::new(), Pc::new());
        a.write(0, MARKER, "old\r\n");
        a.scan();
        sync(&mut a, &mut b);
        sync(&mut a, &mut c);
        a.write(0, MARKER, "new\n");
        a.scan();
        sync(&mut a, &mut c);
        if change_endings {
            b.write(0, MARKER, "old\n");
            assert_eq!(b.scan(), 0);
        }
        sync(&mut a, &mut b);
        sync(&mut a, &mut c);
        for pc in [&a, &b, &c] {
            pc.check(MARKER, b"new\n");
            assert!(!pc.engine.ledger.history.iter().any(|entry| entry.conflict));
        }
    }
}

#[test]
fn sync_guard_line_endings_are_local_across_restart() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "one\ntwo\n");
    a.scan();
    sync(&mut a, &mut b);
    let before = a.snapshot().hello.digest;
    a.write(0, MARKER, "one\r\ntwo\r\n");
    for _ in 0..2 {
        assert_eq!(a.scan(), 0);
        assert_eq!(a.snapshot().hello.digest, before);
        assert!(a.engine.ledger.history.is_empty());
        assert!(pair(&a, &b, true).0.unwrap().remote.is_none());
        assert_eq!(
            fs::read(a.roots[0].join(MARKER)).unwrap(),
            b"one\r\ntwo\r\n"
        );
        a.engine = Engine::open(&a.engine.data, &a.roots).unwrap();
    }
    for text in ["one\r\ntwo", "one\n\ntwo", "one\n\ntwo\n", "edited\r\n"] {
        a.write(0, MARKER, text);
        a.scan();
        sync(&mut a, &mut b);
        b.check(MARKER, text.as_bytes());
    }
}

#[test]
fn sync_guard_confirmation_is_durable_and_private_until_chosen() {
    for index in [0, 1] {
        let (mut a, mut b, mut relay) = (Pc::new(), Pc::new(), Pc::new());
        a.engine.conflict_mode = ConflictMode::Always;
        a.write(0, MARKER, "local");
        a.write(0, "review/local.txt", "local file");
        b.write(0, MARKER, "remote");
        b.write(0, "review/remote.txt", "remote file");
        b.write(0, "another/SKILL.md", "unrelated");
        a.scan();
        b.scan();
        let local_time = a.engine.ledger.catalog[MARKER].modified.unwrap();
        let remote_time = b.engine.ledger.catalog[MARKER].modified.unwrap();
        sync(&mut a, &mut b);
        a.check(MARKER, b"local");
        b.check(MARKER, b"remote");
        a.check("another/SKILL.md", b"unrelated");
        assert!(!a.roots[0].join("review/remote.txt").exists());
        assert!(!b.roots[0].join("review/local.txt").exists());
        for pc in [&mut a, &mut b] {
            assert_eq!(pc.engine.ledger.pending().count(), 1);
            assert!(!pc.snapshot().catalog.contains_key(MARKER));
            assert_eq!(pc.scan(), 0);
            assert_eq!(pc.engine.ledger.history.len(), 1);
            sync(pc, &mut relay);
        }
        assert!(!relay.roots[0].join(MARKER).exists());
        relay.check("another/SKILL.md", b"unrelated");
        a.engine = Engine::open(&a.engine.data, &a.roots).unwrap();
        assert_eq!(a.scan(), 0);
        let event = a.engine.ledger.pending().next().unwrap();
        assert_eq!(event.copies[0].modified[MARKER], local_time);
        assert_eq!(event.copies[1].modified[MARKER], remote_time);
        let choice = choose(&a, index);
        a.engine.reconcile_sources([], Some(&choice), None).unwrap();
        sync(&mut a, &mut b);
        sync(&mut b, &mut relay);
        for pc in [&a, &b, &relay] {
            assert_eq!(pc.engine.ledger.pending().count(), 0);
            assert_eq!(pc.engine.ledger.catalog, a.engine.ledger.catalog);
            if index == 0 {
                pc.check(MARKER, b"local");
                assert!(!pc.roots[0].join("review/remote.txt").exists());
            } else {
                pc.check(MARKER, b"remote");
                assert!(!pc.roots[0].join("review/local.txt").exists());
            }
        }
    }
}

#[test]
fn sync_guard_pending_local_edits_invalidate_old_choices() {
    let mut pc = Pc::new();
    pc.engine.conflict_mode = ConflictMode::Always;
    pc.write(0, MARKER, "left");
    pc.write(1, MARKER, "right");
    assert_eq!(pc.scan(), 0);
    assert!(!pc.engine.ledger.catalog.contains_key(MARKER));
    let stale = choose(&pc, 0);
    pc.write(1, MARKER, "changed");
    assert!(pc.engine.reconcile_sources([], Some(&stale), None).is_err());
    assert_eq!(pc.scan(), 0);
    assert_eq!(pc.engine.ledger.pending().next().unwrap().copies.len(), 3);
    let fresh = choose(&pc, 2);
    pc.engine.reconcile_sources([], Some(&fresh), None).unwrap();
    pc.check(MARKER, b"changed");
    assert_eq!(pc.scan(), 0);
}

#[test]
fn sync_guard_first_contact_ignores_eol_but_not_binary_changes() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.engine.conflict_mode = ConflictMode::Always;
    a.write(0, MARKER, "text\n");
    b.write(0, MARKER, "text\r\n");
    a.scan();
    b.scan();
    sync(&mut a, &mut b);
    a.check(MARKER, b"text\n");
    b.check(MARKER, b"text\r\n");
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
    assert!(a.engine.ledger.history.is_empty() && b.engine.ledger.history.is_empty());
    let path = "review/test.bin";
    for data in [b"\0a\r\n".as_slice(), b"\0a\n", b"\xff\r\n", b"\xff\n"] {
        a.write(0, path, data);
        a.scan();
        sync(&mut a, &mut b);
        b.check(path, data);
    }
}

#[test]
fn sync_guard_settings_migrate_and_round_trip() {
    let pc = Pc::new();
    let layout = runtime::Layout {
        home: pc.dir.path().to_owned(),
        data: pc.engine.data.clone(),
        name: "test".into(),
    };
    assert_eq!(layout.load().unwrap().conflict_mode, ConflictMode::Safe);
    for (extra, expected) in [
        ("", ConflictMode::Safe),
        (r#","confirm_conflicts":false"#, ConflictMode::Safe),
        (r#","confirm_conflicts":true"#, ConflictMode::Always),
    ] {
        fs::write(
            layout.data.join("settings.json"),
            format!(r#"{{"enabled":false,"key":""{extra}}}"#),
        )
        .unwrap();
        assert_eq!(layout.load().unwrap().conflict_mode, expected);
    }
    let mut settings = layout.load().unwrap();
    for mode in [
        ConflictMode::Automatic,
        ConflictMode::Safe,
        ConflictMode::Always,
    ] {
        settings.conflict_mode = mode;
        layout.save(&settings).unwrap();
        assert_eq!(layout.load().unwrap().conflict_mode, mode);
    }
}

#[test]
fn sync_guard_crlf_and_utf8_across_read_boundaries() {
    let mut pc = Pc::new();
    let original = format!(
        "{}\n{}日\n{}\r",
        "a".repeat(32767),
        "b".repeat(32767),
        "例".repeat(100_000)
    );
    let converted = original.replace('\n', "\r\n");
    pc.write(0, MARKER, &original);
    pc.scan();
    let digest = pc.snapshot().hello.digest;
    pc.write(1, MARKER, &converted);
    assert_eq!(pc.scan(), 0);
    assert_eq!(pc.snapshot().hello.digest, digest);
    assert_eq!(
        fs::read(pc.roots[1].join(MARKER)).unwrap(),
        converted.as_bytes()
    );
    assert!(pc.engine.ledger.history.is_empty());
    pc.write(1, MARKER, converted.trim_end_matches('\r'));
    assert_eq!(pc.scan(), 1);
}

#[test]
fn sync_guard_honors_bulk_deletions_on_first_choice() {
    let mut pc = Pc::new();
    pc.engine.conflict_mode = ConflictMode::Always;
    pc.write(0, MARKER, "short");
    pc.write(1, MARKER, "long");
    for i in 0..10 {
        pc.write(1, &format!("review/{i}"), "keep until approved");
    }
    pc.scan();
    let request = choose(&pc, 0);
    assert!(
        pc.engine
            .reconcile_sources([], Some(&request), None)
            .is_err()
    );
    let (token, count) = pc.engine.pending_delete.clone().unwrap();
    assert_eq!(count, 10);
    assert!(pc.roots[1].join("review/9").exists());
    pc.engine
        .reconcile_sources([], Some(&request), Some(&token))
        .unwrap();
    pc.check(MARKER, b"short");
    assert!(!pc.roots[1].join("review/9").exists());
}

#[test]
fn sync_guard_legacy_eol_edit_keeps_the_other_body() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "old\r\n");
    pc.scan();
    let mut legacy = (*pc.engine.ledger.catalog).clone();
    let mut blob = legacy[MARKER].value.clone().unwrap();
    let bytes = b"old\n";
    blob.hash = blake3::hash(bytes).to_hex().to_string();
    blob.size = bytes.len() as u64;
    fs::write(pc.engine.objects.join(&blob.hash), bytes).unwrap();
    let edit = model::Version::edit(
        legacy.get(MARKER),
        &model::random_key().unwrap(),
        Some(blob),
        Some(MARKER),
    )
    .unwrap();
    legacy.insert(MARKER.to_owned(), edit);
    pc.write(0, MARKER, "new\n");
    pc.scan();
    pc.engine.reconcile([&legacy], None, None).unwrap();
    pc.check(MARKER, b"new\n");
    assert!(!pc.engine.ledger.history.iter().any(|entry| entry.conflict));
}

#[test]
fn sync_guard_legacy_peer_without_dates_converges() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "initial");
    a.scan();
    sync(&mut a, &mut b);
    let mut legacy = serde_json::to_value(&b.engine.ledger.catalog).unwrap();
    legacy[MARKER]
        .as_object_mut()
        .unwrap()
        .remove("modified")
        .unwrap();
    b.engine.ledger.catalog = Arc::new(serde_json::from_value(legacy).unwrap());
    sync(&mut a, &mut b);
    assert!(pair(&a, &b, true).0.unwrap().remote.is_none());
    assert!(a.engine.ledger.history.is_empty());
}

#[test]
fn sync_guard_duplicate_imports_cannot_roll_back_three_computers() {
    for (first, second) in [
        ("old\n", "old\n"),
        ("old\n", "old\r\n"),
        ("old\r\n", "old\n"),
    ] {
        for reverse in [false, true] {
            let (mut a, mut b, mut c) = (Pc::automatic(), Pc::automatic(), Pc::automatic());
            a.write(0, MARKER, "old\n");
            a.scan();
            sync(&mut a, &mut c);
            // C の編集で別の書き手の時計が一つ進む。C の編集版と B の未編集のコピーは
            // どちらも値が 1 のカウンターを二つ持つ。
            c.write(0, MARKER, "new\n");
            c.scan();
            sync(&mut a, &mut c);
            b.write(0, MARKER, first);
            b.write(1, MARKER, second);
            b.scan();
            assert!(b.engine.ledger.history.is_empty());
            b.engine = Engine::open(&b.engine.data, &b.roots).unwrap();
            b.engine.conflict_mode = ConflictMode::Automatic;
            for pc in [&a, &b] {
                let clock = &pc.engine.ledger.catalog[MARKER].clock;
                assert_eq!(clock.len(), 2);
                assert!(clock.values().all(|tick| *tick == 1));
            }
            for _ in 0..2 {
                if reverse {
                    sync(&mut b, &mut a);
                } else {
                    sync(&mut a, &mut b);
                }
                sync(&mut a, &mut c);
                a.check(MARKER, b"new\n");
                c.check(MARKER, b"new\n");
                b.check(MARKER, b"new\n");
            }
            assert!(!c.engine.ledger.history.iter().any(|entry| entry.conflict));
        }
    }
}

#[test]
fn sync_guard_incompatible_peer_never_exchanges_catalogs() {
    let (mut a, mut b, mut c) = (Pc::automatic(), Pc::automatic(), Pc::automatic());
    a.write(0, MARKER, "old\n");
    a.scan();
    sync(&mut a, &mut c);
    a.write(0, MARKER, "new\n");
    a.scan();
    sync(&mut a, &mut c);
    b.write(0, MARKER, "old\n");
    b.write(0, "private/SKILL.md", "must never transfer");
    b.scan();
    let legacy = || {
        let mut snapshot = b.snapshot();
        let mut hello = serde_json::to_value(&snapshot.hello).unwrap();
        let fields = hello.as_object_mut().unwrap();
        fields.remove("reconciliation");
        fields.remove("conflict_mode");
        snapshot.hello = serde_json::from_value(hello).unwrap();
        snapshot
    };
    let new_hash = a.engine.ledger.catalog[MARKER]
        .value
        .as_ref()
        .unwrap()
        .hash
        .clone();
    let private_hash = &b.engine.ledger.catalog["private/SKILL.md"]
        .value
        .as_ref()
        .unwrap()
        .hash;
    for _ in 0..2 {
        let (old, current) = pair_snapshots(&b, &a, &legacy(), Arc::new(a.snapshot()), true);
        assert!(old.is_err());
        let (other, old) = pair_snapshots(&a, &b, &a.snapshot(), Arc::new(legacy()), true);
        assert!(old.is_err());
        for update in [current.unwrap(), other.unwrap()] {
            assert!(!update.hello.compatible());
            assert_eq!(update.hello.id, b.engine.ledger.device);
            assert!(update.remote.is_none());
        }
        assert!(!b.engine.objects.join(&new_hash).exists());
        assert!(!a.engine.objects.join(private_hash).exists());
        sync(&mut a, &mut c);
        a.check(MARKER, b"new\n");
        c.check(MARKER, b"new\n");
    }
    // 互換性のある端末が再接続したら、すぐに転送を再開できる。
    sync(&mut a, &mut b);
    b.check(MARKER, b"new\n");
    a.check("private/SKILL.md", b"must never transfer");
}

fn pending_reason(pc: &Pc) -> ReviewReason {
    let pending = pc.engine.ledger.pending().next().unwrap();
    assert!(pending.copies.len() >= 2);
    assert!(!pc.snapshot().catalog.contains_key(MARKER));
    pc.engine
        .ledger
        .history
        .iter()
        .find(|entry| entry.skill.as_deref() == Some(pending))
        .unwrap()
        .reason
        .unwrap()
}

#[test]
fn sync_guard_upgraded_ledgers_require_a_choice_even_in_automatic_mode() {
    for same_clock in [false, true] {
        let (mut a, mut b, mut c) = (Pc::automatic(), Pc::automatic(), Pc::automatic());
        for (pc, value) in [(&mut a, "new"), (&mut b, "old")] {
            pc.write(0, MARKER, value);
            pc.write(1, MARKER, value);
            pc.scan();
        }
        // 変更元の情報がない旧形式の台帳を読み込む。旧版では統合後の時計が
        // 同じでも、異なる内容が残ることがある。
        let file = b.engine.data.join("ledger.json");
        let mut legacy: serde_json::Value =
            serde_json::from_reader(File::open(&file).unwrap()).unwrap();
        let record = &mut legacy["catalog"][MARKER];
        record.as_object_mut().unwrap().remove("origin").unwrap();
        if same_clock {
            record["clock"] = serde_json::to_value(&a.engine.ledger.catalog[MARKER].clock).unwrap();
        }
        storage::save_json(&file, &legacy).unwrap();
        b.engine = Engine::open(&b.engine.data, &b.roots).unwrap();
        b.engine.conflict_mode = ConflictMode::Automatic;
        sync(&mut a, &mut c);
        for _ in 0..2 {
            sync(&mut a, &mut b);
            sync(&mut b, &mut c);
            for pc in [&a, &b] {
                assert_eq!(
                    pending_reason(pc),
                    if same_clock {
                        ReviewReason::Divergent
                    } else {
                        ReviewReason::UnknownOrigin
                    }
                );
            }
            a.check(MARKER, b"new");
            b.check(MARKER, b"old");
            c.check(MARKER, b"new");
        }
        let choice = choose(&a, 0);
        a.engine.reconcile_sources([], Some(&choice), None).unwrap();
        sync(&mut a, &mut b);
        sync(&mut b, &mut c);
        for pc in [&a, &b, &c] {
            pc.check(MARKER, b"new");
            assert_eq!(pc.engine.ledger.pending().count(), 0);
            assert_eq!(pc.engine.ledger.catalog, a.engine.ledger.catalog);
        }
    }
}

#[test]
fn sync_guard_safe_mode_holds_initial_copies_and_unordered_edits_on_both_peers() {
    for first in [false, true] {
        let (mut a, mut b) = (Pc::new(), Pc::automatic());
        a.write(0, MARKER, "old\n");
        a.scan();
        if first {
            b.write(0, MARKER, "old\n");
            b.write(1, MARKER, "old\r\n");
        } else {
            sync(&mut a, &mut b);
            b.write(0, MARKER, "different edit\n");
        }
        b.scan();
        a.write(0, MARKER, "new\n");
        a.scan();
        sync(&mut a, &mut b);
        for pc in [&a, &b] {
            assert_eq!(pc.engine.ledger.pending().next().unwrap().copies.len(), 2);
            assert_eq!(
                pending_reason(pc),
                if first {
                    ReviewReason::Import
                } else {
                    ReviewReason::Concurrent
                }
            );
        }
        a.check(MARKER, b"new\n");
        let choice = choose(&a, 0);
        a.engine.reconcile_sources([], Some(&choice), None).unwrap();
        sync(&mut a, &mut b);
        b.check(MARKER, b"new\n");
    }
}

#[test]
fn pending_peer_skips_repeated_catalogs_after_reconciliation() {
    for invisible in [true, false] {
        let (mut a, mut b) = (Pc::new(), Pc::new());
        for pc in [&mut a, &mut b] {
            pc.engine.scanner.excluded.exclude_invisible = invisible;
        }
        a.write(0, MARKER, "original");
        a.write(0, "other/SKILL.md", "unchanged");
        a.scan();
        sync(&mut a, &mut b);
        a.write(0, MARKER, "left change");
        a.write(1, MARKER, "right change");
        a.scan();
        assert_eq!(a.engine.ledger.pending().count(), 1);
        let local = a.snapshot();
        let peer = Arc::new(b.snapshot());
        assert!(!local.catalog.contains_key(MARKER));
        let (left, right) = pair_snapshots(&a, &b, &local, peer.clone(), true);
        let update = left.unwrap();
        assert!(right.unwrap().remote.is_none());
        assert!(update.remote.is_some());
        let mut pending = std::collections::BTreeMap::from([(update.hello.id.clone(), update)]);
        assert_eq!(
            runtime::reconcile_updates(&mut a.engine, &mut pending, None, None).unwrap(),
            0
        );
        assert!(local.is_current(&a.engine));
        assert!(pending.is_empty());
        a.engine.scanner.activity.take_active();
        b.engine.scanner.activity.take_active();
        for _ in 0..2 {
            let (left, right) = pair_snapshots(&a, &b, &local, peer.clone(), true);
            assert!(left.unwrap().remote.is_none());
            assert!(right.unwrap().remote.is_none());
            assert!(!a.engine.scanner.activity.take_active());
            assert!(!b.engine.scanner.activity.take_active());
        }

        // 相手の編集を取り込む際、台帳を保存できなければ既知にしない。
        b.write(0, MARKER, "peer change");
        b.scan();
        let peer = Arc::new(b.snapshot());
        let (left, right) = pair_snapshots(&a, &b, &local, peer.clone(), true);
        right.unwrap();
        let update = left.unwrap();
        assert!(update.remote.is_some());
        pending.insert(update.hello.id.clone(), update);
        let ledger = a.engine.data.join("ledger.json");
        let saved = a.engine.data.join("saved.json");
        fs::rename(&ledger, &saved).unwrap();
        fs::create_dir(&ledger).unwrap();
        assert!(runtime::reconcile_updates(&mut a.engine, &mut pending, None, None).is_err());
        assert_eq!(pending.len(), 1);
        fs::remove_dir(&ledger).unwrap();
        fs::rename(&saved, &ledger).unwrap();
        let (left, right) = pair_snapshots(&a, &b, &local, peer, true);
        assert!(left.unwrap().remote.is_some());
        right.unwrap();
        runtime::reconcile_updates(&mut a.engine, &mut pending, None, None).unwrap();

        // 配信用の版が同じでも、保留候補に変化があれば再評価する。
        assert_eq!(local.hello.digest, a.snapshot().hello.digest);
        assert!(!local.is_current(&a.engine));
        let event = a.engine.ledger.pending().next().unwrap();
        let edit = b.engine.ledger.catalog[MARKER].value.as_ref();
        assert!(
            event
                .copies
                .iter()
                .any(|copy| copy.files.get(MARKER) == edit)
        );
        let choice = choose(&a, 0);
        a.engine.reconcile_sources([], Some(&choice), None).unwrap();
        sync(&mut a, &mut b);
        b.check(MARKER, b"left change");
    }
}

#[test]
fn sync_guard_ordered_rollback_is_private_until_selected() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    for text in ["old\n", "new\n"] {
        a.write(0, MARKER, text);
        a.scan();
        sync(&mut a, &mut b);
    }
    let previous = a.engine.ledger.catalog.clone();
    // 全保存先が同時に変わり、元の版は台帳にだけ残っている。
    for root in 0..2 {
        a.write(root, MARKER, "old\r\n");
    }
    a.write(0, "other/SKILL.md", "independent");
    a.scan();
    assert_eq!(pending_reason(&a), ReviewReason::Previous);
    assert_eq!(a.engine.ledger.catalog[MARKER], previous[MARKER]);
    sync(&mut a, &mut b);
    b.check(MARKER, b"new\n");
    b.check("other/SKILL.md", b"independent");
    a.engine = Engine::open(&a.engine.data, &a.roots).unwrap();
    assert_eq!(a.scan(), 0);
    let choice = choose(&a, 0);
    a.engine.reconcile_sources([], Some(&choice), None).unwrap();
    sync(&mut a, &mut b);
    b.check(MARKER, b"old\r\n");
    assert_eq!(b.engine.ledger.pending().count(), 0);
    assert_eq!(a.engine.ledger.catalog, b.engine.ledger.catalog);
}

#[test]
fn sync_guard_safe_peer_checks_ordered_changes_but_accepts_explicit_file_restores() {
    for explicit in [false, true] {
        let (mut a, mut b) = (Pc::automatic(), Pc::new());
        for text in ["old", "new"] {
            a.write(0, MARKER, text);
            a.scan();
            sync(&mut a, &mut b);
        }
        if explicit {
            let backup = a.engine.ledger.history[0].clone();
            a.engine.reconcile(&[], Some(&backup), None).unwrap();
        } else {
            a.write(0, MARKER, "old");
            a.scan();
        }
        a.check(MARKER, b"old");
        sync(&mut a, &mut b);
        if explicit {
            b.check(MARKER, b"old");
            assert_eq!(b.engine.ledger.pending().count(), 0);
        } else {
            b.check(MARKER, b"new");
            assert_eq!(pending_reason(&b), ReviewReason::Previous);
        }
    }
}

#[test]
fn sync_guard_safe_mode_checks_source_time_and_large_losses() {
    for reason in [
        ReviewReason::Older,
        ReviewReason::Shorter,
        ReviewReason::FewerFiles,
    ] {
        let mut pc = Pc::new();
        let base = "a".repeat(512);
        pc.write(0, MARKER, &base);
        for file in ["one", "two", "three"] {
            pc.write(0, &format!("review/{file}"), file);
        }
        pc.scan();
        match reason {
            ReviewReason::Older => {
                pc.write(0, MARKER, "b".repeat(512));
                let modified = pc.engine.ledger.catalog[MARKER].modified.unwrap();
                fs::File::options()
                    .write(true)
                    .open(pc.roots[0].join(MARKER))
                    .unwrap()
                    .set_modified(
                        std::time::UNIX_EPOCH + std::time::Duration::from_secs(modified - 86_400),
                    )
                    .unwrap();
            }
            ReviewReason::Shorter => pc.write(0, MARKER, "b".repeat(256)),
            ReviewReason::FewerFiles => {
                for file in ["one", "two"] {
                    fs::remove_file(pc.roots[0].join(format!("review/{file}"))).unwrap();
                }
            }
            _ => unreachable!(),
        }
        assert_eq!(pc.scan(), 0);
        assert_eq!(pending_reason(&pc), reason);
        assert_eq!(fs::read(pc.roots[1].join(MARKER)).unwrap(), base.as_bytes());
        assert!(pc.roots[1].join("review/two").is_file());
        let keep = choose(&pc, 1);
        pc.engine.reconcile_sources([], Some(&keep), None).unwrap();
        pc.check(MARKER, base.as_bytes());
        pc.check("review/two", b"two");
    }
}

#[test]
fn sync_guard_always_also_asks_when_an_edit_would_survive_a_deletion() {
    for mode in [ConflictMode::Safe, ConflictMode::Always] {
        let (mut a, mut b) = (Pc::new(), Pc::automatic());
        a.engine.conflict_mode = mode;
        a.write(0, MARKER, "base");
        a.scan();
        sync(&mut a, &mut b);
        fs::remove_file(a.roots[0].join(MARKER)).unwrap();
        a.scan();
        b.write(0, MARKER, "edited");
        b.scan();
        sync(&mut a, &mut b);
        for pc in [&a, &b] {
            if mode == ConflictMode::Always {
                assert_eq!(pending_reason(pc), ReviewReason::DeleteEdit);
            } else {
                assert_eq!(pc.engine.ledger.pending().count(), 0);
                pc.check(MARKER, b"edited");
            }
        }
    }
}

#[test]
fn sync_guard_legacy_repair_cannot_overwrite_a_newer_body_as_a_successor() {
    let (mut a, mut b) = (Pc::automatic(), Pc::automatic());
    a.write(0, MARKER, "current");
    a.scan();
    sync(&mut a, &mut b);
    b.write(0, MARKER, "stale");
    b.scan();
    let mut legacy = serde_json::to_value(&b.engine.ledger.catalog).unwrap();
    legacy[MARKER].as_object_mut().unwrap().remove("origin");
    b.engine.ledger.catalog = Arc::new(serde_json::from_value(legacy).unwrap());
    for _ in 0..2 {
        sync(&mut a, &mut b);
        a.check(MARKER, b"current");
        assert_eq!(pending_reason(&a), ReviewReason::UnknownOrigin);
    }
}

#[test]
fn sync_guard_initial_import_cannot_silently_restore_a_deleted_skill() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "old");
    a.scan();
    fs::remove_dir_all(a.roots[0].join("review")).unwrap();
    a.scan();
    b.write(1, MARKER, "old");
    b.scan();
    sync(&mut a, &mut b);
    for pc in [&a, &b] {
        assert_eq!(pending_reason(pc), ReviewReason::Import);
    }
    assert!(!a.roots[0].join(MARKER).exists());
    let keep_deleted = choose(&a, 1);
    a.engine
        .reconcile_sources([], Some(&keep_deleted), None)
        .unwrap();
    sync(&mut a, &mut b);
    assert!(b.roots.iter().all(|root| !root.join(MARKER).exists()));
}

#[test]
fn automatic_exclusion_covers_names_markers_and_helpers_before_copying() {
    for (name, path, content) in [
        ("rev\u{200b}iew", "SKILL.md", "ok"),
        ("review", "SKILL.md", "text\u{202e}"),
        ("review", "notes/guide.md", "text\u{e0061}"),
        ("review", "notes/ex\u{2060}ample", "ok"),
    ] {
        let mut pc = Pc::new();
        let marker = format!("{name}/SKILL.md");
        pc.write(0, &marker, "ok");
        let file = format!("{name}/{path}");
        pc.write(0, &file, content);
        pc.scan();
        assert!(!pc.roots[1].join(name).exists(), "{file:?}");
        assert!(pc.snapshot().catalog.is_empty());
        assert!(pc.roots[0].join(&marker).exists());
        let mut rules = pc.engine.scanner.excluded.clone();
        rules.allow_exception(name);
        pc.engine = Engine::open_filtered(&pc.engine.data, &pc.roots, rules.clone()).unwrap();
        pc.scan();
        pc.check(&file, content.as_bytes());
        rules.remove_exception(&model::skill_key(name));
        pc.engine = Engine::open_filtered(&pc.engine.data, &pc.roots, rules).unwrap();
        pc.scan();
        assert!(pc.snapshot().catalog.is_empty());
        pc.check(&file, content.as_bytes());
    }
}

#[test]
fn invisible_rule_defaults_on_and_is_separate_from_editable_keywords() {
    use model::exclusions::Target;
    let fresh = runtime::Settings::default();
    assert!(fresh.excluded_skills.exclude_invisible);
    let mut settings: runtime::Settings = serde_json::from_str(
        r#"{"enabled":false,"key":"","exclusion_rules":[{"target":"body","keyword":"draft"}]}"#,
    )
    .unwrap();
    let rules = &mut settings.excluded_skills;
    assert!(rules.exclude_invisible);
    assert_eq!(rules.rule_count(), 2);
    assert_eq!(rules.rules().len(), 1);
    assert_eq!(rules.rule_for("re\u{200b}view"), Some(RuleMatch::Invisible));
    rules.save_rule(Some(0), Target::Name, "private").unwrap();
    rules.exclude_invisible = false;
    let saved = serde_json::to_value(&settings).unwrap();
    assert_eq!(saved["exclusion_rules"].as_array().unwrap().len(), 1);
    let mut reopened: runtime::Settings = serde_json::from_value(saved).unwrap();
    let rules = &mut reopened.excluded_skills;
    assert!(!rules.exclude_invisible);
    assert_eq!(rules.rule_count(), 1);
    assert!(rules.matches("private/SKILL.md"));
    assert!(!rules.matches("re\u{200b}view/SKILL.md"));
    rules.exclude_invisible = true;
    rules.remove_rule(0);
    assert!(rules.rules().is_empty());
    assert_eq!(rules.rule_count(), 1);
    assert!(rules.matches("re\u{200b}view/SKILL.md"));
}

#[test]
fn invisible_rule_checks_unicode_across_reads_but_skips_plain_text_and_binary_assets() {
    use std::io::Cursor;
    let rules = model::Exclusions::default();
    for c in [
        '\u{ad}',
        '\u{200b}',
        '\u{200c}',
        '\u{200d}',
        '\u{202e}',
        '\u{2060}',
        '\u{2066}',
        '\u{feff}',
        '\u{fe0f}',
        '\u{e0061}',
        '\u{e01ef}',
    ] {
        for cut in 1..c.len_utf8() {
            let text = format!("{}{}end", " ".repeat(32768 - cut), c);
            assert_eq!(
                rules.file_match(MARKER, Cursor::new(text)).unwrap(),
                Some(RuleMatch::Invisible)
            );
        }
    }
    for text in [
        "\u{feff}# review",
        "日本語\tか\u{3099}\r\nEnglish \n",
        "test\\u200b",
    ] {
        assert_eq!(rules.file_match(MARKER, Cursor::new(text)).unwrap(), None);
    }
    for bytes in [b"\xff\xe2\x80\x8b", b"\xe2\x80\x8b\0"] {
        assert_eq!(
            rules
                .file_match("review/icon.png", Cursor::new(bytes))
                .unwrap(),
            None
        );
        assert_eq!(
            rules.file_match(MARKER, Cursor::new(bytes)).unwrap(),
            Some(RuleMatch::Invisible)
        );
    }
}

#[test]
fn invisible_helper_filters_the_whole_incoming_skill_in_both_transfer_modes() {
    for legacy in [false, true] {
        let (mut a, mut b) = (Pc::new(), Pc::new());
        b.engine.scanner.excluded.exclude_invisible = false;
        b.write(0, MARKER, "ordinary marker");
        b.write(0, "review/docs/guide.txt", "notes\u{e0021}");
        b.write(0, "example/SKILL.md", "hidden\u{200b}");
        b.write(0, "plain/SKILL.md", "keep");
        b.scan();
        let mut sender = b.snapshot();
        if legacy {
            sender.hello.marker_first = None;
        }
        let (left, right) = pair_snapshots(&a, &b, &a.snapshot(), Arc::new(sender), true);
        right.unwrap();
        a.engine
            .reconcile(left.unwrap().remote.as_slice(), None, None)
            .unwrap();
        a.check("plain/SKILL.md", b"keep");
        assert_eq!(fs::read_dir(&a.engine.objects).unwrap().count(), 1);
        assert!(
            a.roots
                .iter()
                .all(|r| !r.join("review").exists() && !r.join("example").exists())
        );
        let mut rules = a.engine.scanner.excluded.clone();
        rules.allow_exception("review");
        a.engine = Engine::open_filtered(&a.engine.data, &a.roots, rules).unwrap();
        sync(&mut a, &mut b);
        a.check("review/docs/guide.txt", "notes\u{e0021}".as_bytes());
        assert!(a.roots.iter().all(|r| !r.join("example").exists()));
    }
}

#[test]
fn incomplete_local_copy_cannot_restore_an_invisible_helper_from_the_ledger() {
    let mut pc = Pc::new();
    pc.engine.scanner.excluded.exclude_invisible = false;
    pc.write(0, MARKER, "ordinary marker");
    pc.write(0, "review/guide.txt", "hidden\u{200b}");
    pc.scan();
    let root = pc.dir.path().join("fresh");
    fs::create_dir_all(root.join("review")).unwrap();
    fs::write(root.join(MARKER), "ordinary marker").unwrap();
    pc.engine = Engine::open(&pc.engine.data, std::slice::from_ref(&root)).unwrap();
    pc.scan();
    assert!(!root.join("review/guide.txt").exists());
    assert!(pc.snapshot().catalog.is_empty());
}

#[test]
fn auto_excluded_copy_stays_local_through_pause_removal_and_restart() {
    let (mut a, mut b) = (Pc::new(), Pc::new());
    a.write(0, MARKER, "original");
    a.write(0, "review/guide", "plain");
    a.scan();
    sync(&mut a, &mut b);
    a.write(1, "review/guide", "plain\u{2066}");
    a.scan();
    assert!(a.engine.ledger.catalog.is_empty());
    assert_eq!(fs::read(a.roots[0].join("review/guide")).unwrap(), b"plain");
    let request = removal(&a, &["review"]);
    assert!(request.local_only.contains("review"));
    engine::remove_paused(&a.engine.data, &a.engine.scanner.excluded, &request).unwrap();
    a.engine = Engine::open(&a.engine.data, &a.roots).unwrap();
    a.scan();
    sync(&mut a, &mut b);
    assert!(a.roots.iter().all(|r| !r.join("review").exists()));
    b.check(MARKER, b"original");
    b.check("review/guide", b"plain");

    let mut rules = a.engine.scanner.excluded.clone();
    rules.exclude_invisible = false;
    a.engine = Engine::open_filtered(&a.engine.data, &a.roots, rules).unwrap();
    a.scan();
    a.check("review/guide", b"plain");
}

#[test]
fn restore_checks_hidden_characters_in_the_saved_version_before_writing() {
    let mut pc = Pc::new();
    pc.engine.scanner.excluded.exclude_invisible = false;
    pc.write(0, MARKER, "original");
    pc.write(0, "review/help", "old\u{200b}");
    pc.scan();
    pc.write(0, "review/help", "plain");
    pc.scan();
    let backup = pc.engine.ledger.history.last().unwrap().clone();
    pc.engine = Engine::open(&pc.engine.data, &pc.roots).unwrap();
    assert!(pc.engine.reconcile(&[], Some(&backup), None).is_err());
    pc.check("review/help", b"plain");
    let mut rules = pc.engine.scanner.excluded.clone();
    rules.allow_exception("review");
    pc.engine = Engine::open_filtered(&pc.engine.data, &pc.roots, rules).unwrap();
    pc.engine.reconcile(&[], Some(&backup), None).unwrap();
    pc.check("review/help", "old\u{200b}".as_bytes());
}

#[test]
fn removing_the_marker_does_not_send_an_invisible_edit_from_a_tracked_helper() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "original");
    pc.write(0, "review/help", "one");
    pc.scan();
    fs::remove_file(pc.roots[0].join(MARKER)).unwrap();
    pc.write(0, "review/help", "two\u{200b}");
    pc.scan();
    assert!(pc.engine.ledger.catalog.is_empty());
    assert_eq!(fs::read(pc.roots[1].join(MARKER)).unwrap(), b"original");
    assert_eq!(fs::read(pc.roots[1].join("review/help")).unwrap(), b"one");
}

#[test]
fn limited_scan_defers_unrelated_edits_and_preserves_exclusions() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "old");
    pc.write(0, "other/SKILL.md", "known");
    pc.write(0, "private/SKILL.md", "hidden\u{200b}");
    pc.write(1, "unmanaged/notes", "local");
    pc.scan();
    assert_eq!(pc.engine.skipped, 1);
    let before = pc.engine.ledger.catalog["other/SKILL.md"].clone();

    pc.write(0, MARKER, "updated");
    pc.write(0, "other/SKILL.md", "missed event");
    pc.write(0, "private/SKILL.md", "public");
    let selected = [model::skill_key("ReViEw")].into();
    assert_eq!(pc.engine.reconcile_changed(&selected).unwrap(), 1);
    pc.check(MARKER, b"updated");
    assert_eq!(pc.engine.skipped, 1);
    assert_eq!(pc.engine.ledger.catalog["other/SKILL.md"], before);
    assert_eq!(
        fs::read(pc.roots[1].join("other/SKILL.md")).unwrap(),
        b"known"
    );
    assert!(pc.engine.scanner.excluded.matches("private/SKILL.md"));
    assert!(!pc.roots[1].join("private").exists());
    assert_eq!(pc.engine.reconcile_changed(&selected).unwrap(), 0);
    pc.engine.reconcile(&[], None, None).unwrap();
    pc.check("other/SKILL.md", b"missed event");
    pc.check("private/SKILL.md", b"public");
}

#[test]
fn limited_scan_tracks_both_rename_ends_and_markerless_helpers() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "skill");
    pc.write(0, "review/docs/notes", "old");
    pc.scan();
    let new = "Café";
    fs::rename(pc.roots[0].join("review"), pc.roots[0].join(new)).unwrap();
    let renamed = [model::skill_key("review"), model::skill_key("CAFE\u{301}")].into();
    pc.engine.reconcile_changed(&renamed).unwrap();
    assert!(!pc.roots[1].join("review").exists());
    pc.check("Café/SKILL.md", b"skill");
    pc.check("Café/docs/notes", b"old");

    let selected = [model::skill_key(new)].into();
    fs::remove_file(pc.roots[0].join("Café/SKILL.md")).unwrap();
    pc.write(0, "Café/docs/notes", "first edit");
    pc.write(0, "Café/docs/local", "local only");
    pc.engine.reconcile_changed(&selected).unwrap();
    assert!(!pc.roots[1].join("Café/SKILL.md").exists());
    pc.check("Café/docs/notes", b"first edit");
    pc.write(0, "Café/docs/notes", "another change");
    pc.engine.reconcile_changed(&selected).unwrap();
    pc.check("Café/docs/notes", b"another change");
    assert!(!pc.roots[1].join("Café/docs/local").exists());
}

#[test]
fn limited_scan_checks_other_copies_before_installing() {
    let mut pc = Pc::new();
    pc.write(0, MARKER, "skill");
    pc.write(0, "review/help", "original");
    pc.scan();
    pc.write(0, MARKER, "new version");
    pc.write(1, "review/help", "private\u{200b}");
    let selected = ["review".to_owned()].into();
    assert_eq!(pc.engine.reconcile_changed(&selected).unwrap(), 0);
    assert!(pc.engine.scanner.excluded.matches(MARKER));
    assert!(pc.engine.ledger.suspended.contains_key(MARKER));
    assert_eq!(fs::read(pc.roots[1].join(MARKER)).unwrap(), b"skill");
    pc.write(1, "review/help", "original");
    pc.engine.reconcile_changed(&selected).unwrap();
    pc.check(MARKER, b"new version");
    assert!(!pc.engine.scanner.excluded.matches(MARKER));
}

#[cfg(unix)]
#[test]
fn limited_scan_rejects_substituted_links() {
    use std::os::unix::fs::symlink;
    let mut pc = Pc::new();
    pc.write(0, MARKER, "old");
    pc.write(0, "other/SKILL.md", "unchanged");
    pc.scan();
    symlink("missing", pc.roots[0].join("other/link")).unwrap();
    pc.write(0, MARKER, "new version");
    let selected = ["review".to_owned()].into();
    assert_eq!(pc.engine.reconcile_changed(&selected).unwrap(), 1);
    assert!(pc.engine.reconcile(&[], None, None).is_err());
    fs::remove_file(pc.roots[0].join("other/link")).unwrap();
    pc.scan();

    let folder = pc.roots[0].join("review");
    let outside = pc.dir.path().join("outside");
    fs::rename(&folder, &outside).unwrap();
    symlink(&outside, &folder).unwrap();
    assert!(pc.engine.reconcile_changed(&selected).is_err());
    assert_eq!(fs::read(pc.roots[1].join(MARKER)).unwrap(), b"new version");
}
