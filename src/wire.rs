use crate::i18n::msg;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use snow::{Builder, TransportState};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempfile::NamedTempFile;

use crate::{
    activity::Activity,
    engine::Engine,
    model::{Blob, Catalog, ConflictMode, Exclusions, skill_key, valid_hash, validate},
    storage::{marker_name, remove_excluded, seal},
};

const CHUNK: usize = 60 * 1024;
const MAX_MESSAGE: usize = 16 << 20;
// Increment whenever peers could choose different results for the same
// input. Display versions can be identical across incompatible builds.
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
    // Absent on older clients. Never advertise excluded names.
    #[serde(default)]
    selective: Option<bool>,
    // Some peers can request markers before deciding which assets to fetch.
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
    // Keep the pre-filter identity to avoid rebuilding an unchanged snapshot.
    pub source: Arc<Catalog>,
    pub catalog: Arc<Catalog>,
    pub objects: PathBuf,
    pub(crate) excluded: Exclusions,
    seen: Mutex<BTreeMap<String, String>>,
}

impl Snapshot {
    pub fn from_engine(engine: &Engine, name: String) -> Result<Self> {
        // Never advertise a provisional winner, even through a third peer.
        let mut catalog = engine.ledger.catalog.clone();
        let held: BTreeSet<_> = engine.ledger.pending().map(|s| s.name.as_str()).collect();
        if !held.is_empty() {
            Arc::make_mut(&mut catalog)
                .retain(|path, _| !held.contains(path.split('/').next().unwrap()));
        }
        let excluded = engine.scanner.excluded.clone();
        let selective = Some(!excluded.is_empty());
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
            catalog,
            objects: engine.objects.clone(),
            excluded,
            seen: Mutex::default(),
        })
    }
}

pub struct Update {
    pub hello: Hello,
    pub remote: Option<Catalog>,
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
        let encoded = serde_json::to_vec(data)?;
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
        self.send_json(&local.catalog)?;
        if marker_first {
            self.send_files(local)?;
        }
        self.send_files(local)
    }

    fn send_files(&mut self, local: &Snapshot) -> Result<()> {
        let requested: BTreeSet<String> = self.receive_json()?;
        let offered: BTreeSet<_> = local
            .catalog
            .values()
            .filter_map(|v| v.value.as_ref().map(|b| &b.hash))
            .collect();
        let mut chunk = vec![0; CHUNK];
        for hash in requested {
            ensure!(
                offered.contains(&hash) && valid_hash(&hash),
                msg("error.unknown_file")
            );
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
        // Older peers may still advertise managed files. Never request their contents.
        remove_excluded(&mut catalog);
        catalog.retain(|path, _| !local.excluded.matches(path));
        validate(&catalog)?;
        if local.excluded.has_body_rules() {
            // Older senders accept one request per exchange. Stage that request
            // in full, but only retain objects for skills that pass the rules.
            let staged = tempfile::tempdir_in(&local.objects)?;
            self.fetch(local, &catalog, staged.path(), marker_first)?;
            let mut blocked = BTreeSet::new();
            for (path, version) in &catalog {
                let (Some(name), Some(blob)) = (marker_name(path), &version.value) else {
                    continue;
                };
                if !local.excluded.checks_body(name) {
                    continue;
                }
                let file = staged.path().join(&blob.hash);
                let file = if file.try_exists()? {
                    file
                } else {
                    local.objects.join(&blob.hash)
                };
                if local.excluded.body_match(File::open(file)?)?.is_some() {
                    blocked.insert(skill_key(name));
                }
            }
            if !blocked.is_empty() {
                catalog.retain(|path, _| {
                    !blocked.contains(&skill_key(path.split('/').next().unwrap()))
                });
            }
            for (path, version) in &catalog {
                if let Some(blob) = &version.value
                    && (!marker_first || marker_name(path).is_some())
                {
                    let file = staged.path().join(&blob.hash);
                    if file.try_exists()? {
                        fs::rename(file, local.objects.join(&blob.hash))?;
                    }
                }
            }
            if !marker_first {
                return Ok(catalog);
            }
        }
        self.fetch(local, &catalog, &local.objects, false)?;
        Ok(catalog)
    }

    fn fetch(
        &mut self,
        local: &Snapshot,
        catalog: &Catalog,
        destination: &Path,
        markers_only: bool,
    ) -> Result<()> {
        let mut needed: BTreeMap<&str, &Blob> = BTreeMap::new();
        for blob in catalog
            .iter()
            .filter(|(path, _)| !markers_only || marker_name(path).is_some())
            .filter_map(|(_, v)| v.value.as_ref())
        {
            if !local.objects.join(&blob.hash).try_exists()? {
                needed.insert(&blob.hash, blob);
            }
        }
        self.send_json(&needed.keys().collect::<Vec<_>>())?;
        for blob in needed.values() {
            let mut temp = NamedTempFile::new_in(destination)?;
            // The peer waits for our next message after the final chunk.
            // Hash as we write so it never has to wait for a second full read.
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
            seal(temp, destination, blob, hash.finalize().to_hex().as_str())?;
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
    // The initiator proves possession of the live session before the responder
    // discloses even the device name.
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
    // A legacy initiator starts uploading immediately after our reply.
    // Close before replying, even for identical digests. Report the
    // authenticated peer separately from transient connection failures.
    if !hello.compatible() {
        return Ok(Update {
            hello,
            remote: None,
        });
    }
    if !client {
        conn.send_json(&local.hello)?;
    }
    if hello.digest == local.hello.digest {
        return Ok(Update {
            hello,
            remote: None,
        });
    }
    // With different filters the full digests may never converge. Check both
    // sides before skipping, since either peer may have changed its filters.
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
            return Ok(Update {
                hello,
                remote: None,
            });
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
        let mut seen = local.seen.lock().unwrap();
        if seen.len() >= 64 {
            seen.clear();
        }
        seen.insert(hello.id.clone(), hello.digest.clone());
        return Ok(Update {
            hello,
            remote: None,
        });
    }
    Ok(Update {
        hello,
        remote: Some(remote),
    })
}
