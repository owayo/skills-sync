use crate::i18n::msg;
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    activity::Activity,
    wire::{self, Snapshot, Update},
};

pub const PORT: u16 = 43761;
const INTERVAL: Duration = Duration::from_secs(4);
type Completed = (SocketAddr, bool, Result<Update>);

pub struct Network {
    tcp: TcpListener,
    udp: UdpSocket,
    key: [u8; 32],
    beacon: [u8; 64],
    advertise: Instant,
    connections: BTreeMap<SocketAddr, Instant>,
    workers: usize,
    tx: mpsc::Sender<Completed>,
    rx: mpsc::Receiver<Completed>,
    active: Arc<AtomicBool>,
    activity: Arc<Activity>,
    pub shared: Arc<Snapshot>,
}

impl Drop for Network {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

fn beacon(key: &[u8; 32], device: &str) -> [u8; 64] {
    let mut packet = [0; 64];
    let token = blake3::keyed_hash(key, device.as_bytes());
    packet[..32].copy_from_slice(token.as_bytes());
    packet[32..].copy_from_slice(blake3::keyed_hash(key, token.as_bytes()).as_bytes());
    packet
}

fn recognized(key: &[u8; 32], packet: &[u8]) -> bool {
    packet.len() == 64 && blake3::keyed_hash(key, &packet[..32]).as_bytes() == &packet[32..]
}

fn broadcast_addresses() -> BTreeSet<Ipv4Addr> {
    let mut addresses = BTreeSet::new();
    for iface in if_addrs::get_if_addrs().unwrap_or_default() {
        if let if_addrs::IfAddr::V4(v4) = iface.addr
            && !v4.ip.is_loopback()
            && !v4.ip.is_unspecified()
            && v4.prefixlen < 31
            && let Some(broadcast) = v4.broadcast
        {
            addresses.insert(broadcast);
        }
    }
    if addresses.is_empty() {
        addresses.insert(Ipv4Addr::BROADCAST);
    }
    addresses
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NetworkIssue {
    Unavailable(String),
    Discovery(String),
    Connect(std::net::IpAddr, String),
    Accept(String),
}

impl std::fmt::Display for NetworkIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Unavailable(error) => rust_i18n::t!("error.network_unavailable", error = error),
            Self::Discovery(error) => rust_i18n::t!("error.discovery", error = error),
            Self::Connect(address, error) => {
                rust_i18n::t!("error.connect", address = address, error = error)
            }
            Self::Accept(error) => rust_i18n::t!("error.accept", error = error),
        };
        f.write_str(&text)
    }
}

impl Network {
    pub fn bind(key: [u8; 32], shared: Snapshot, activity: Arc<Activity>) -> Result<Self> {
        let tcp = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)).context(msg("error.tcp"))?;
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).context(msg("error.udp"))?;
        tcp.set_nonblocking(true)?;
        udp.set_nonblocking(true)?;
        udp.set_broadcast(true)?;
        let (tx, rx) = mpsc::channel();
        Ok(Self {
            tcp,
            udp,
            key,
            beacon: beacon(&key, &shared.hello.id),
            shared: Arc::new(shared),
            advertise: Instant::now(),
            connections: BTreeMap::new(),
            workers: 0,
            tx,
            rx,
            active: Arc::new(AtomicBool::new(true)),
            activity,
        })
    }

    pub fn publish(&mut self, snapshot: Snapshot) {
        if self.shared.hello.digest != snapshot.hello.digest
            || self.shared.excluded.body_hits != snapshot.excluded.body_hits
        {
            self.shared = Arc::new(snapshot);
            self.advertise = Instant::now();
        }
    }

    fn spawn(&mut self, addr: SocketAddr, incoming: Option<TcpStream>) {
        let client = incoming.is_none();
        if self.workers >= 6 || (client && self.connections.contains_key(&addr)) {
            return;
        }
        if client {
            self.connections.insert(addr, Instant::now());
        }
        self.workers += 1;
        let tx = self.tx.clone();
        let key = self.key;
        let snapshot = self.shared.clone();
        let active = self.active.clone();
        let activity = self.activity.clone();
        thread::spawn(move || {
            let stream = match incoming {
                Some(socket) => Ok(socket),
                None => TcpStream::connect_timeout(&addr, Duration::from_secs(3)),
            };
            let result = stream
                .map_err(anyhow::Error::from)
                .and_then(|s| wire::exchange(s, client, &key, &snapshot, active, &activity));
            let _ = tx.send((addr, client, result));
        });
    }

    pub fn poll(
        &mut self,
        manual: Option<Ipv4Addr>,
        error: &mut Option<NetworkIssue>,
    ) -> Vec<(SocketAddr, Update)> {
        let mut updates = Vec::new();
        for (addr, client, result) in self.rx.try_iter() {
            self.workers -= 1;
            if client {
                self.connections.remove(&addr);
            }
            match result {
                Ok(update) => updates.push((addr, update)),
                Err(e) if client => *error = Some(NetworkIssue::Connect(addr.ip(), e.to_string())),
                Err(_) => {} // Unauthenticated traffic is not a peer.
            }
        }
        if Instant::now() >= self.advertise {
            self.advertise = Instant::now() + INTERVAL;
            // The limited broadcast may follow a VPN's default route and
            // miss the host's physical interfaces. Announce on each subnet.
            let mut announced = false;
            let mut failed = None;
            for ip in broadcast_addresses() {
                match self.udp.send_to(&self.beacon, (ip, PORT)) {
                    Ok(_) => announced = true,
                    Err(e) => failed = Some(e),
                }
            }
            if !announced && let Some(e) = failed {
                *error = Some(NetworkIssue::Discovery(e.to_string()));
            } else if announced && matches!(error, Some(NetworkIssue::Discovery(_))) {
                *error = None;
            }
            if let Some(ip) = manual {
                self.spawn((ip, PORT).into(), None);
            }
        }
        for _ in 0..16 {
            match self.tcp.accept() {
                Ok((socket, addr)) => self.spawn(addr, Some(socket)),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    *error = Some(NetworkIssue::Accept(e.to_string()));
                    break;
                }
            }
        }
        let mut packet = [0; 65];
        for _ in 0..32 {
            match self.udp.recv_from(&mut packet) {
                Ok((n, addr))
                    if addr.port() == PORT
                        && recognized(&self.key, &packet[..n])
                        && packet[..32] < self.beacon[..32] =>
                {
                    // Exactly one side dials. Both sides send changes.
                    self.spawn(addr, None);
                }
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    *error = Some(NetworkIssue::Discovery(e.to_string()));
                    break;
                }
            }
        }
        updates
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_is_group_specific() {
        let a = beacon(&[1; 32], "one");
        assert!(recognized(&[1; 32], &a));
        assert!(!recognized(&[2; 32], &a));
        assert!(!recognized(&[1; 32], &a[..63]));
        assert_ne!(a, beacon(&[1; 32], "two"));
    }
}
