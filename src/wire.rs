use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use snow::{Builder, TransportState};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempfile::NamedTempFile;

use crate::{
    activity::Activity,
    engine::Engine,
    model::{Backup, Blob, Catalog, ConflictMode, Exclusions, skill_key, valid_hash, validate},
    storage::{marker_name, remove_excluded, seal},
};

mod inspection;
pub(crate) use inspection::InspectionCache;

const CHUNK: usize = 60 * 1024;
const MAX_MESSAGE: usize = 16 << 20;
// 同じ入力から端末ごとに異なる結果が出る変更では、この番号を上げる。
// 表示上のバージョンが同じでも互換性があるとは限らない。
const RECONCILIATION: u32 = 1;

#[derive(Serialize, Deserialize)]
pub struct Hello {
    pub name: String,
    pub id: String,
    pub digest: String,
    #[serde(default)]
    pub(crate) reconciliation: u32,
    #[serde(default)]
    pub conflict_mode: ConflictMode,
    // 旧版にはこの項目がない。除外した名前は送らない。
    #[serde(default)]
    selective: Option<bool>,
    // 対応する端末は補助ファイルを要求する前に本文を取得できる。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) marker_first: Option<bool>,
}

impl Hello {
    pub fn compatible(&self) -> bool {
        self.reconciliation == RECONCILIATION
    }
}

pub struct Snapshot {
    pub hello: Hello,
    // 変更のないスナップショットを作り直さずに済むよう、絞り込み前の参照を保持する。
    source: Arc<Catalog>,
    // 保留中の版は配信用カタログに含まれず、履歴だけが変わることがある。
    history: Weak<Vec<Backup>>,
    pub catalog: Arc<Catalog>,
    catalog_len: usize,
    sending: Mutex<Weak<Vec<u8>>>,
    offered: OnceLock<BTreeSet<String>>,
    pub objects: PathBuf,
    pub(crate) excluded: Exclusions,
    inspections: Arc<InspectionCache>,
    seen: Arc<Mutex<BTreeMap<String, String>>>,
}

impl Snapshot {
    pub fn is_current(&self, engine: &Engine) -> bool {
        Arc::ptr_eq(&self.source, &engine.ledger.catalog)
            && self.history.ptr_eq(&Arc::downgrade(&engine.ledger.history))
            && self.hello.conflict_mode == engine.conflict_mode
            && self.excluded == engine.scanner.excluded
    }

    pub fn from_engine(engine: &Engine, name: String) -> Result<Self> {
        // 保留中の暫定結果は第三の端末を経由する場合も含め、配信しない。
        let mut catalog = engine.ledger.catalog.clone();
        let held: BTreeSet<_> = engine.ledger.pending().map(|s| s.name.as_str()).collect();
        if !held.is_empty() {
            Arc::make_mut(&mut catalog)
                .retain(|path, _| !held.contains(path.split('/').next().unwrap()));
        }
        let excluded = engine.scanner.excluded.clone();
        let selective = Some(!excluded.is_empty() || !held.is_empty());
        let mut hash = blake3::Hasher::new();
        serde_json::to_writer(&mut hash, &catalog)?;
        ensure!(
            hash.count() <= MAX_MESSAGE as u64,
            msg("error.catalog_size")
        );
        let digest = hash.finalize().to_hex().to_string();
        Ok(Self {
            hello: Hello {
                name,
                id: engine.ledger.device.clone(),
                digest,
                reconciliation: RECONCILIATION,
                conflict_mode: engine.conflict_mode,
                selective,
                marker_first: Some(excluded.has_body_rules()),
            },
            source: engine.ledger.catalog.clone(),
            history: Arc::downgrade(&engine.ledger.history),
            catalog,
            catalog_len: hash.count() as usize,
            sending: Mutex::default(),
            offered: OnceLock::new(),
            objects: engine.objects.clone(),
            excluded,
            inspections: engine.inspections.clone(),
            seen: Arc::default(),
        })
    }

    fn catalog_json(&self) -> Result<Arc<Vec<u8>>> {
        // 同時に送信する間だけ同じバイト列を使う。最後の送信後はバッファを手放す。
        let mut sending = self.sending.lock().unwrap();
        if let Some(bytes) = sending.upgrade() {
            return Ok(bytes);
        }
        let mut bytes = Vec::with_capacity(self.catalog_len);
        serde_json::to_writer(&mut bytes, &self.catalog)?;
        let bytes = Arc::new(bytes);
        *sending = Arc::downgrade(&bytes);
        Ok(bytes)
    }

    fn file_request(&self, requested: BTreeSet<String>) -> Result<Option<BTreeSet<String>>> {
        if requested.is_empty() {
            return Ok(None);
        }
        // 保留中の版や履歴のハッシュは要求できない。本文と補助ファイルで索引を共有する。
        let offered = self.offered.get_or_init(|| {
            self.catalog
                .values()
                .filter_map(|v| v.value.as_ref().map(|b| b.hash.clone()))
                .collect()
        });
        ensure!(
            requested
                .iter()
                .all(|hash| valid_hash(hash) && offered.contains(hash)),
            msg("error.unknown_file")
        );
        Ok(Some(requested))
    }
}

pub struct Update {
    pub hello: Hello,
    pub remote: Option<Catalog>,
    // 配信中の版が切り替わっても、受信に使った版だけを更新する。
    seen: Arc<Mutex<BTreeMap<String, String>>>,
}

impl Update {
    pub fn remember(&self) {
        let mut seen = self.seen.lock().unwrap();
        if seen.len() >= 64 {
            seen.clear();
        }
        seen.insert(self.hello.id.clone(), self.hello.digest.clone());
    }
}

struct Connection {
    stream: TcpStream,
    cipher: TransportState,
    active: Arc<AtomicBool>,
    buffer: Vec<u8>,
    plain: Vec<u8>,
}

fn write_packet(stream: &mut TcpStream, bytes: &[u8]) -> Result<()> {
    stream.write_all(&u16::try_from(bytes.len())?.to_be_bytes())?;
    stream.write_all(bytes)?;
    Ok(())
}

fn read_packet<'a>(stream: &mut TcpStream, buffer: &'a mut [u8]) -> Result<&'a [u8]> {
    let mut len = [0; 2];
    stream.read_exact(&mut len)?;
    let bytes = &mut buffer[..u16::from_be_bytes(len) as usize];
    stream.read_exact(bytes)?;
    Ok(bytes)
}

impl Connection {
    fn open(
        mut stream: TcpStream,
        client: bool,
        key: &[u8; 32],
        active: Arc<AtomicBool>,
    ) -> Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(12)))?;
        stream.set_write_timeout(Some(Duration::from_secs(12)))?;
        stream.set_nodelay(true)?;
        let builder = Builder::new("Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s".parse()?)
            .prologue(b"skills-sync/1")?
            .psk(0, key)?;
        let mut handshake = if client {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        let mut buffer = vec![0; u16::MAX as usize];
        let mut plain = buffer.clone();
        for send in [client, !client] {
            if send {
                let len = handshake.write_message(&[], &mut buffer)?;
                write_packet(&mut stream, &buffer[..len])?;
            } else {
                let packet = read_packet(&mut stream, &mut buffer)?;
                ensure!(
                    handshake.read_message(packet, &mut plain)? == 0,
                    msg("error.protocol")
                );
            }
        }
        Ok(Self {
            stream,
            cipher: handshake.into_transport_mode()?,
            active,
            buffer,
            plain,
        })
    }

    fn send(&mut self, data: &[u8]) -> Result<()> {
        ensure!(
            self.active.load(Ordering::Acquire),
            msg("error.sync_stopped")
        );
        let n = self.cipher.write_message(data, &mut self.buffer)?;
        write_packet(&mut self.stream, &self.buffer[..n])
    }

    fn receive(&mut self) -> Result<&[u8]> {
        ensure!(
            self.active.load(Ordering::Acquire),
            msg("error.sync_stopped")
        );
        let packet = read_packet(&mut self.stream, &mut self.buffer)?;
        let n = self.cipher.read_message(packet, &mut self.plain)?;
        Ok(&self.plain[..n])
    }

    fn send_json(&mut self, data: &impl Serialize) -> Result<()> {
        self.send_encoded(&serde_json::to_vec(data)?)
    }

    fn send_encoded(&mut self, encoded: &[u8]) -> Result<()> {
        ensure!(encoded.len() <= MAX_MESSAGE, msg("error.send_limit"));
        for chunk in encoded.chunks(CHUNK) {
            self.send(chunk)?;
        }
        self.send(&[])
    }

    fn receive_json<T: DeserializeOwned>(&mut self) -> Result<T> {
        let mut bytes = Vec::new();
        loop {
            let data = self.receive()?;
            if data.is_empty() {
                break;
            }
            ensure!(
                bytes.len() + data.len() <= MAX_MESSAGE,
                msg("error.receive_limit")
            );
            bytes.extend_from_slice(data);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn upload(&mut self, local: &Snapshot, marker_first: bool) -> Result<()> {
        self.send_encoded(&local.catalog_json()?)?;
        if marker_first {
            self.send_files(local)?;
        }
        self.send_files(local)
    }

    fn send_files(&mut self, local: &Snapshot) -> Result<()> {
        let Some(requested) = local.file_request(self.receive_json()?)? else {
            return Ok(());
        };
        let mut chunk = vec![0; CHUNK];
        for hash in requested {
            let mut file = File::open(local.objects.join(hash))?;
            loop {
                let n = file.read(&mut chunk)?;
                self.send(&chunk[..n])?;
                if n == 0 {
                    break;
                }
            }
        }
        Ok(())
    }

    fn download(&mut self, local: &Snapshot, marker_first: bool) -> Result<Catalog> {
        let mut catalog: Catalog = self.receive_json()?;
        // 旧版が管理領域のファイルを通知してきても、その内容は要求しない。
        remove_excluded(&mut catalog);
        catalog.retain(|path, _| !local.excluded.matches(path));
        validate(&catalog)?;
        if !local.excluded.has_body_rules() {
            self.fetch(local, &catalog, &local.objects, None, None)?;
            return Ok(catalog);
        }
        // 対応する相手からは先に本文を取得し、除外したスキルの補助ファイルは要求しない。
        // 旧版との一括転送でも、検査が終わるまでどのファイルも保存領域へ移さない。
        let staged = tempfile::tempdir_in(&local.objects)?;
        let mut inspection = local.inspections.begin(&local.excluded, &local.objects);
        for markers_only in [true, false].into_iter().skip(usize::from(!marker_first)) {
            self.fetch(
                local,
                &catalog,
                staged.path(),
                marker_first.then_some(markers_only),
                Some(&mut inspection),
            )?;
            let mut blocked = BTreeSet::new();
            for (path, version) in &catalog {
                let (Some((name, _)), Some(blob)) = (path.split_once('/'), &version.value) else {
                    continue;
                };
                let marker = marker_name(path).is_some();
                if (marker_first && marker != markers_only)
                    || (!marker && !local.excluded.exclude_invisible)
                    || !local.excluded.checks_body(name)
                {
                    continue;
                }
                let dir = if inspection.is_staged(blob) {
                    staged.path()
                } else {
                    &local.objects
                };
                if inspection.blocked(dir, path, blob)? {
                    blocked.insert(skill_key(name));
                }
            }
            if !blocked.is_empty() {
                catalog.retain(|path, _| {
                    !blocked.contains(&skill_key(path.split('/').next().unwrap()))
                });
            }
        }
        // 除外後も残る参照だけを反映する。同じ内容の別名は一度だけ移動する。
        for version in catalog.values() {
            if let Some(blob) = &version.value
                && inspection.is_staged(blob)
            {
                inspection.install(staged.path(), blob)?;
            }
        }
        Ok(catalog)
    }

    fn fetch(
        &mut self,
        local: &Snapshot,
        catalog: &Catalog,
        destination: &Path,
        marker: Option<bool>,
        mut inspection: Option<&mut inspection::Inspection<'_>>,
    ) -> Result<()> {
        let mut needed: BTreeMap<&str, &Blob> = BTreeMap::new();
        for blob in catalog
            .iter()
            .filter(|(path, _)| marker.is_none_or(|wanted| marker_name(path).is_some() == wanted))
            .filter_map(|(_, v)| v.value.as_ref())
        {
            if !inspection
                .as_ref()
                .is_some_and(|check| check.is_staged(blob))
                && !local.objects.join(&blob.hash).try_exists()?
            {
                needed.insert(&blob.hash, blob);
            }
        }
        self.send_json(&needed.keys().collect::<Vec<_>>())?;
        for blob in needed.values() {
            let mut temp = NamedTempFile::new_in(destination)?;
            // 最後のデータを送った相手は次の応答を待っている。
            // 再読み込みで待たせないよう、書き込みと同時にハッシュを計算する。
            let mut hash = blake3::Hasher::new();
            let mut remaining = blob.size;
            loop {
                let bytes = self.receive()?;
                if bytes.is_empty() {
                    break;
                }
                ensure!(bytes.len() as u64 <= remaining, msg("error.oversized"));
                temp.write_all(bytes)?;
                hash.update(bytes);
                remaining -= bytes.len() as u64;
            }
            let file = seal(temp, destination, blob, hash.finalize().to_hex().as_str())?;
            if let Some(check) = &mut inspection {
                check.received(&file, blob)?;
            }
        }
        Ok(())
    }
}

pub fn exchange(
    stream: TcpStream,
    client: bool,
    key: &[u8; 32],
    local: &Snapshot,
    active: Arc<AtomicBool>,
    activity: &Arc<Activity>,
) -> Result<Update> {
    let mut conn = Connection::open(stream, client, key, active)?;
    // 接続元がこのセッションで認証に成功するまで、応答側は
    // 端末名も開示しない。
    if client {
        conn.send_json(&local.hello)?;
    }
    let hello: Hello = conn.receive_json()?;
    ensure!(
        valid_hash(&hello.id)
            && hello.id != local.hello.id
            && hello.name.len() <= 256
            && !hello.name.chars().any(char::is_control),
        msg("error.device")
    );
    ensure!(valid_hash(&hello.digest), msg("error.digest"));
    // 旧版の接続元は応答直後に送信を始めるため、ダイジェストが
    // 一致しても応答前に切断する。認証済み端末の互換性の問題は
    // 一時的な接続障害と区別して報告する。
    let mut update = Update {
        hello,
        remote: None,
        seen: local.seen.clone(),
    };
    let hello = &update.hello;
    if !hello.compatible() {
        return Ok(update);
    }
    if !client {
        conn.send_json(&local.hello)?;
    }
    if hello.digest == local.hello.digest {
        return Ok(update);
    }
    // 除外条件が違うとダイジェストが一致しない。どちらの端末でも条件を
    // 変更できるので、転送を省く前に双方の状態を確認する。
    let selective = hello
        .selective
        .is_some_and(|other| other || local.hello.selective == Some(true));
    if selective {
        let known = local.seen.lock().unwrap().get(&hello.id) == Some(&hello.digest);
        let peer_knows: bool = if client {
            conn.send_json(&known)?;
            conn.receive_json()?
        } else {
            let reply = conn.receive_json()?;
            conn.send_json(&known)?;
            reply
        };
        if known && peer_knows {
            return Ok(update);
        }
    }
    let _transfer = activity.begin();
    let split = local.hello.marker_first.is_some() && hello.marker_first.is_some();
    let send_markers = split && hello.marker_first == Some(true);
    let request_markers = split && local.hello.marker_first == Some(true);
    let remote = if client {
        conn.upload(local, send_markers)?;
        conn.download(local, request_markers)?
    } else {
        let remote = conn.download(local, request_markers)?;
        conn.upload(local, send_markers)?;
        remote
    };
    if selective
        && remote
            .iter()
            .all(|(path, v)| local.catalog.get(path) == Some(v))
    {
        update.remember();
    } else {
        update.remote = Some(remote);
    }
    Ok(update)
}

#[cfg(test)]
mod upload_tests {
    use super::*;

    #[test]
    fn concurrent_catalog_sends_share_json_only_while_in_use() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("local");
        let mut engine = Engine::open(&root.path().join("state"), std::slice::from_ref(&folder))?;
        std::fs::create_dir_all(folder.join("shared"))?;
        std::fs::write(folder.join("shared/SKILL.md"), "body")?;
        engine.reconcile([], None, None)?;
        let snapshot = Snapshot::from_engine(&engine, "Test".into())?;

        let first = snapshot.catalog_json()?;
        let second =
            std::thread::scope(|scope| scope.spawn(|| snapshot.catalog_json()).join().unwrap())?;
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(*first, serde_json::to_vec(&snapshot.catalog)?);
        assert_eq!(
            blake3::hash(&first).to_hex().as_str(),
            snapshot.hello.digest
        );
        let weak = Arc::downgrade(&first);
        drop((first, second));
        assert!(weak.upgrade().is_none());
        Ok(())
    }

    #[test]
    fn file_requests_share_only_the_published_hashes_and_skip_empty_rounds() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folders = [root.path().join("one"), root.path().join("two")];
        let mut engine = Engine::open(&root.path().join("state"), &folders)?;
        engine.conflict_mode = ConflictMode::Always;
        for skill in ["shared", "held"] {
            std::fs::create_dir_all(folders[0].join(skill))?;
            std::fs::write(folders[0].join(skill).join("SKILL.md"), skill)?;
        }
        std::fs::write(folders[0].join("shared/helper"), "helper")?;
        engine.reconcile([], None, None)?;
        for (folder, text) in folders.iter().zip(["first", "second"]) {
            std::fs::write(folder.join("held/SKILL.md"), text)?;
        }
        engine.scanner.invalidate();
        engine.reconcile([], None, None)?;
        let snapshot = Snapshot::from_engine(&engine, "Test".into())?;
        let hash = |path: &str| snapshot.source[path].value.as_ref().unwrap().hash.clone();
        assert!(!snapshot.catalog.contains_key("held/SKILL.md"));

        assert!(snapshot.file_request(BTreeSet::new())?.is_none());
        assert!(snapshot.offered.get().is_none());
        let marker = hash("shared/SKILL.md");
        let helper = hash("shared/helper");
        assert!(snapshot.file_request([marker.clone()].into())?.is_some());
        let index = snapshot.offered.get().unwrap();
        assert_eq!(index, &BTreeSet::from([marker, helper.clone()]));
        assert!(snapshot.file_request([helper.clone()].into())?.is_some());
        assert!(std::ptr::eq(index, snapshot.offered.get().unwrap()));
        assert!(
            snapshot
                .file_request([helper, hash("held/SKILL.md")].into())
                .is_err()
        );
        assert!(snapshot.file_request(["invalid".into()].into()).is_err());
        Ok(())
    }
}
