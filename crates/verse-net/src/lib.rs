//! Verse over the internet, without a server of our own.
//!
//! How two contacts find each other:
//! 1. Every device joins the public libp2p Kademlia DHT (the same one IPFS
//!    uses, so there are thousands of nodes and nobody has to run ours).
//! 2. It announces itself as the "provider" of its daily mailbox key. Only
//!    contacts can compute that key, and it changes every day, so strangers
//!    cannot look a person up or follow them over time.
//! 3. To reach a contact, a device looks up the contact's mailbox key, gets
//!    the contact's addresses and connects: directly when possible, through a
//!    relay node otherwise, upgrading to a direct connection by hole punching
//!    (DCUtR) when the NATs allow it.
//! 4. Each connection carries one byte stream (`/verse/link/1`). It is handed
//!    to the node as an ordinary link, exactly like Bluetooth or Wi‑Fi; the
//!    node runs its own Noise handshake over it and checks who is on the
//!    other end.
//!
//! The network runs on its own thread. [`Net::send`] and [`Net::try_recv`]
//! are cheap and never block, so the FFI layer can call them on every poll.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::{Duration, Instant};

use futures::{AsyncReadExt, AsyncWriteExt, StreamExt};
use libp2p::kad::{self, store::MemoryStore, GetProvidersOk, QueryResult, RecordKey};
use libp2p::multiaddr::Protocol;
use libp2p::swarm::{NetworkBehaviour, SwarmEvent};
use libp2p::{
    autonat, dcutr, identify, identity, noise, ping, relay, yamux, Multiaddr, PeerId,
    StreamProtocol, Swarm,
};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

pub use libp2p::Multiaddr as Address;

/// The protocol of a Verse link stream.
pub const LINK_PROTOCOL: StreamProtocol = StreamProtocol::new("/verse/link/1");
/// Largest frame on a link.
pub const MAX_FRAME: usize = 1 << 20;
/// Relay hop protocol: peers that speak it can relay for us.
const RELAY_HOP: &str = "/libp2p/circuit/relay/0.2.0/hop";
/// How often we look a missing contact up again, at most. Right after a
/// miss we retry sooner (10 s, 20 s, 40 s…): the contact may have just
/// come online and announced itself.
const LOOKUP_EVERY: Duration = Duration::from_secs(90);
const LOOKUP_FIRST_RETRY: Duration = Duration::from_secs(10);
/// How often we announce our mailbox keys again.
const ANNOUNCE_EVERY: Duration = Duration::from_secs(30 * 60);
/// Relay reservations we try to hold.
const WANT_RELAYS: usize = 2;
/// Most links at once.
const MAX_LINKS: usize = 64;

/// The public bootstrap nodes of the libp2p / IPFS DHT.
pub const DEFAULT_BOOTSTRAP: &[&str] = &[
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmNnooDu7bfjPFoTZYxMNLWUQJyrVwtbZg5gBMjTezGAJN",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmQCU2EcMqAqQPR2i9bChDtGNJchTbq5TbXJJ16u19uLTa",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmbLHAnMoJPWSCR5Zhtx6BHJX9KiKNN6tpvbUcqanj75Nb",
    "/dnsaddr/bootstrap.libp2p.io/p2p/QmcZf59bWwK5XFi76CZX8cbJ4BhTzzA3gU1ZjYZcYW3dwt",
    "/ip4/104.131.131.82/tcp/4001/p2p/QmaCpDMGvV2BGHeYERUEnRQAwe3N8SzbUtfsmvsqQLuvuJ",
    "/ip4/104.131.131.82/udp/4001/quic-v1/p2p/QmaCpDMGvV2BGHeYERUEnRQAwe3N8SzbUtfsmvsqQLuvuJ",
];

pub type Mailbox = [u8; 16];

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("bad address: {0}")]
    Address(String),
    #[error("network start failed: {0}")]
    Start(String),
}

pub struct Config {
    /// Addresses to listen on. Empty means every interface (TCP and QUIC,
    /// IPv4 and IPv6, random ports).
    pub listen: Vec<Multiaddr>,
    /// Where to join the DHT. Empty means [`DEFAULT_BOOTSTRAP`].
    pub bootstrap: Vec<Multiaddr>,
    /// Link ids handed out start here, so they never clash with the ids of
    /// other transports.
    pub first_link: u64,
    /// Act as a DHT server (always on, reachable machines such as relays
    /// and tests). Phones leave this off and let AutoNAT decide.
    pub dht_server: bool,
    /// Run a relay for others (relay binary).
    pub relay_server: bool,
    /// Treat private and loopback addresses as reachable (tests, LAN).
    pub trust_local: bool,
    /// DNS servers to use. Empty: the system's (desktop) or public ones.
    /// Phones pass the servers Android/iOS report for the active network.
    pub dns: Vec<std::net::IpAddr>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: Vec::new(),
            bootstrap: Vec::new(),
            first_link: 1 << 40,
            dht_server: false,
            relay_server: false,
            trust_local: false,
            dns: Vec::new(),
        }
    }
}

/// A snapshot for the diagnostics screen.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub peer_id: String,
    pub listen: Vec<String>,
    pub external: Vec<String>,
    pub connected: usize,
    pub relays: usize,
    pub dns: Vec<String>,
    /// Recent events, newest last: dial errors, listen errors, lookups.
    pub log: Vec<String>,
}

/// Most lines kept in the diagnostics log.
const LOG_LINES: usize = 60;

/// What the network reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetEvent {
    LinkUp { link: u64, initiator: bool },
    LinkData { link: u64, data: Vec<u8> },
    LinkDown { link: u64 },
    Status(Status),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// Peers we have a connection to.
    pub connected: usize,
    /// Relays holding a reservation for us.
    pub relays: usize,
    /// Whether we know of an address others can reach us at.
    pub reachable: bool,
}

enum Command {
    Send { link: u64, data: Vec<u8> },
    Close { link: u64 },
    Announce(Vec<Mailbox>),
    Want(Vec<Mailbox>),
    ListenAddrs(oneshot::Sender<Vec<Multiaddr>>),
    Info(oneshot::Sender<Info>),
    PeerId(oneshot::Sender<PeerId>),
}

mod oneshot {
    pub use tokio::sync::oneshot::*;
}

/// A running network. Dropping it stops the thread.
pub struct Net {
    cmd: mpsc::UnboundedSender<Command>,
    events: std_mpsc::Receiver<NetEvent>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Net {
    pub fn start(config: Config) -> Result<Net, NetError> {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = std_mpsc::channel();
        let (ready_tx, ready_rx) = std_mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("verse-net".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(NetError::Start(e.to_string())));
                        return;
                    }
                };
                rt.block_on(async move {
                    // A panic while building the swarm must come back as an
                    // error with its message, not as a dead thread.
                    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        Worker::new(config, ev_tx)
                    }))
                    .unwrap_or_else(|p| {
                        let msg = p
                            .downcast_ref::<&str>()
                            .map(|s| s.to_string())
                            .or_else(|| p.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "panic".into());
                        Err(NetError::Start(msg))
                    });
                    let worker = match built {
                        Ok(w) => {
                            let _ = ready_tx.send(Ok(()));
                            w
                        }
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    };
                    worker.run(cmd_rx).await;
                });
            })
            .map_err(|e| NetError::Start(e.to_string()))?;
        ready_rx
            .recv()
            .map_err(|_| NetError::Start("network thread died".into()))??;
        Ok(Net {
            cmd: cmd_tx,
            events: ev_rx,
            thread: Some(thread),
        })
    }

    /// Write bytes to a link.
    pub fn send(&self, link: u64, data: Vec<u8>) {
        let _ = self.cmd.send(Command::Send { link, data });
    }

    pub fn close(&self, link: u64) {
        let _ = self.cmd.send(Command::Close { link });
    }

    /// Our own mailbox keys: others find us by them.
    pub fn announce(&self, mailboxes: Vec<Mailbox>) {
        let _ = self.cmd.send(Command::Announce(mailboxes));
    }

    /// Mailbox keys of contacts we want a link to. Replaces the last list.
    pub fn want(&self, mailboxes: Vec<Mailbox>) {
        let _ = self.cmd.send(Command::Want(mailboxes));
    }

    pub fn try_recv(&self) -> Option<NetEvent> {
        self.events.try_recv().ok()
    }

    /// Wait up to `timeout` for the next event (tests, relay binary).
    pub fn recv_timeout(&self, timeout: Duration) -> Option<NetEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    pub fn listen_addrs(&self) -> Vec<Multiaddr> {
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send(Command::ListenAddrs(tx));
        rx.blocking_recv().unwrap_or_default()
    }

    /// Diagnostics: what the network is doing and what went wrong.
    pub fn info(&self) -> Info {
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send(Command::Info(tx));
        rx.blocking_recv().unwrap_or_default()
    }

    pub fn peer_id(&self) -> Option<PeerId> {
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send(Command::PeerId(tx));
        rx.blocking_recv().ok()
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        // Closing the command channel ends the worker loop.
        let (tx, _) = mpsc::unbounded_channel();
        drop(std::mem::replace(&mut self.cmd, tx));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The DHT key for a mailbox: a sha2-256 multihash, which is what IPFS
/// nodes expect provider keys to look like.
pub fn mailbox_key(mailbox: &Mailbox) -> RecordKey {
    let mut h = Sha256::new();
    h.update(b"verse-mailbox-v1");
    h.update(mailbox);
    let mut key = vec![0x12, 0x20];
    key.extend_from_slice(&h.finalize());
    RecordKey::new(&key)
}

/// Kept in its own module: newer compilers flag code that the derive
/// generates for infallible handlers, and the allow must cover those impls.
mod behaviour {
    #![allow(unreachable_code)]
    use super::*;

    #[derive(NetworkBehaviour)]
    pub(crate) struct Behaviour {
        pub(crate) relay_client: relay::client::Behaviour,
        pub(crate) relay_server: libp2p::swarm::behaviour::toggle::Toggle<relay::Behaviour>,
        pub(crate) ping: ping::Behaviour,
        pub(crate) identify: identify::Behaviour,
        pub(crate) kad: kad::Behaviour<MemoryStore>,
        pub(crate) autonat: autonat::Behaviour,
        pub(crate) dcutr: dcutr::Behaviour,
        pub(crate) stream: libp2p_stream::Behaviour,
    }
}
use behaviour::{Behaviour, BehaviourEvent};

struct Worker {
    swarm: Swarm<Behaviour>,
    control: libp2p_stream::Control,
    events: std_mpsc::Sender<NetEvent>,
    next_link: Arc<AtomicU64>,
    /// Writers of open links.
    links: HashMap<u64, mpsc::UnboundedSender<Vec<u8>>>,
    /// Peer of every open link we opened, and peers we are opening one to.
    out_peers: HashMap<PeerId, Option<u64>>,
    announce: Vec<RecordKey>,
    announced_at: Option<Instant>,
    announce_dirty: bool,
    wants: HashMap<RecordKey, Option<Instant>>,
    /// Lookups in a row that found nobody, per key (for the retry backoff).
    misses: HashMap<RecordKey, u32>,
    /// Our last announcement went out while we knew no peers, so it reached
    /// nobody: repeat it once we are connected.
    announced_alone: bool,
    lookups: HashMap<kad::QueryId, RecordKey>,
    found: HashMap<RecordKey, PeerId>,
    relays: HashSet<PeerId>,
    relay_tries: HashSet<PeerId>,
    bootstrap: Vec<Multiaddr>,
    bootstrapped_at: Option<Instant>,
    status: Status,
    log: VecDeque<String>,
    dns: Vec<String>,
    started: Instant,
    dht_server: bool,
    trust_local: bool,
    link_events: mpsc::UnboundedReceiver<LinkEvent>,
    link_events_tx: mpsc::UnboundedSender<LinkEvent>,
}

enum LinkEvent {
    Opened {
        peer: PeerId,
        stream: libp2p::Stream,
        initiator: bool,
    },
    OpenFailed {
        peer: PeerId,
    },
    Closed {
        link: u64,
        peer: PeerId,
    },
}

impl Worker {
    fn new(config: Config, events: std_mpsc::Sender<NetEvent>) -> Result<Worker, NetError> {
        let key = identity::Keypair::generate_ed25519();
        let start = |e: &dyn std::fmt::Display| NetError::Start(e.to_string());
        let builder = libp2p::SwarmBuilder::with_existing_identity(key)
            .with_tokio()
            .with_tcp(
                libp2p::tcp::Config::default().nodelay(true),
                noise::Config::new,
                yamux::Config::default,
            )
            .map_err(|e| start(&e))?
            .with_quic();
        let (dns, dns_opts) = dns_config(&config.dns);
        let dns_desc: Vec<String> = dns
            .name_servers()
            .iter()
            .map(|n| n.ip.to_string())
            .collect();
        let builder = builder.with_dns_config(dns, dns_opts);
        let relay_server = config.relay_server;
        let mut swarm = builder
            .with_relay_client(noise::Config::new, yamux::Config::default)
            .map_err(|e| start(&e))?
            .with_behaviour(|key, relay_client| {
                let id = key.public().to_peer_id();
                let mut kad_cfg = kad::Config::new(kad::PROTOCOL_NAME);
                kad_cfg.set_query_timeout(Duration::from_secs(60));
                // Provider records live 48h on IPFS nodes; we republish
                // ourselves, so keep the library's timer out of it.
                kad_cfg.set_provider_publication_interval(None);
                Behaviour {
                    relay_client,
                    relay_server: relay_server
                        .then(|| relay::Behaviour::new(id, relay::Config::default()))
                        .into(),
                    ping: ping::Behaviour::new(ping::Config::new()),
                    identify: identify::Behaviour::new(
                        identify::Config::new("/verse/0.1.0".into(), key.public())
                            .with_agent_version(format!("verse/{}", env!("CARGO_PKG_VERSION"))),
                    ),
                    kad: kad::Behaviour::with_config(id, MemoryStore::new(id), kad_cfg),
                    autonat: autonat::Behaviour::new(id, autonat::Config::default()),
                    dcutr: dcutr::Behaviour::new(id),
                    stream: libp2p_stream::Behaviour::new(),
                }
            })
            .map_err(|e| start(&e))?
            .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(120)))
            .build();

        if config.dht_server {
            swarm.behaviour_mut().kad.set_mode(Some(kad::Mode::Server));
        }

        let listen = if config.listen.is_empty() {
            [
                "/ip4/0.0.0.0/tcp/0",
                "/ip4/0.0.0.0/udp/0/quic-v1",
                "/ip6/::/tcp/0",
                "/ip6/::/udp/0/quic-v1",
            ]
            .iter()
            .map(|a| a.parse().expect("valid"))
            .collect()
        } else {
            config.listen
        };
        let mut listen_errors = Vec::new();
        for a in listen {
            if let Err(e) = swarm.listen_on(a.clone()) {
                listen_errors.push(format!("listen {a}: {e}"));
            }
        }

        let mut control = swarm.behaviour().stream.new_control();
        let mut incoming = control
            .accept(LINK_PROTOCOL)
            .map_err(|e| NetError::Start(e.to_string()))?;
        let (link_tx, link_rx) = mpsc::unbounded_channel();
        let tx = link_tx.clone();
        tokio::spawn(async move {
            while let Some((peer, stream)) = incoming.next().await {
                if tx
                    .send(LinkEvent::Opened {
                        peer,
                        stream,
                        initiator: false,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });

        let bootstrap = if config.bootstrap.is_empty() {
            DEFAULT_BOOTSTRAP
                .iter()
                .map(|a| a.parse().expect("valid"))
                .collect()
        } else {
            config.bootstrap
        };

        let mut worker = Worker {
            swarm,
            control,
            events,
            next_link: Arc::new(AtomicU64::new(config.first_link)),
            links: HashMap::new(),
            out_peers: HashMap::new(),
            announce: Vec::new(),
            announced_at: None,
            announce_dirty: false,
            wants: HashMap::new(),
            misses: HashMap::new(),
            announced_alone: false,
            lookups: HashMap::new(),
            found: HashMap::new(),
            relays: HashSet::new(),
            relay_tries: HashSet::new(),
            bootstrap,
            bootstrapped_at: None,
            status: Status::default(),
            log: VecDeque::new(),
            dns: dns_desc,
            started: Instant::now(),
            dht_server: config.dht_server,
            trust_local: config.trust_local,
            link_events: link_rx,
            link_events_tx: link_tx,
        };
        for e in listen_errors {
            worker.note(e);
        }
        Ok(worker)
    }

    /// Add a line to the diagnostics log.
    fn note(&mut self, line: String) {
        let t = self.started.elapsed().as_secs();
        tracing::debug!("{line}");
        if self.log.len() >= LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(format!("{t:>4}s {line}"));
    }

    async fn run(mut self, mut cmds: mpsc::UnboundedReceiver<Command>) {
        self.join_dht();
        let mut timer = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                ev = self.swarm.select_next_some() => self.on_swarm(ev),
                cmd = cmds.recv() => match cmd {
                    Some(c) => self.on_command(c),
                    None => break,
                },
                Some(ev) = self.link_events.recv() => self.on_link(ev),
                _ = timer.tick() => self.on_timer(),
            }
        }
    }

    fn join_dht(&mut self) {
        for a in self.bootstrap.clone() {
            let Some(Protocol::P2p(peer)) = a.iter().last() else {
                continue;
            };
            let addr: Multiaddr = a
                .iter()
                .filter(|p| !matches!(p, Protocol::P2p(_)))
                .collect();
            self.swarm.behaviour_mut().kad.add_address(&peer, addr);
        }
        self.bootstrapped_at = Some(Instant::now());
        match self.swarm.behaviour_mut().kad.bootstrap() {
            Ok(_) => self.note(format!(
                "joining DHT via {} bootstrap nodes",
                self.bootstrap.len()
            )),
            Err(e) => self.note(format!("DHT bootstrap: {e}")),
        }
    }

    fn emit(&self, ev: NetEvent) {
        let _ = self.events.send(ev);
    }

    fn on_command(&mut self, cmd: Command) {
        match cmd {
            Command::Send { link, data } => {
                if let Some(w) = self.links.get(&link) {
                    let _ = w.send(data);
                }
            }
            Command::Close { link } => {
                // Dropping the writer ends the link task, which reports it.
                self.links.remove(&link);
            }
            Command::Announce(m) => {
                let keys: Vec<RecordKey> = m.iter().map(mailbox_key).collect();
                if keys != self.announce {
                    self.announce = keys;
                    self.announce_dirty = true;
                }
            }
            Command::Want(m) => {
                let keys: HashSet<RecordKey> = m.iter().map(mailbox_key).collect();
                self.wants.retain(|k, _| keys.contains(k));
                for k in keys {
                    self.wants.entry(k).or_insert(None);
                }
                self.lookup_due();
            }
            Command::ListenAddrs(tx) => {
                let _ = tx.send(self.swarm.listeners().cloned().collect());
            }
            Command::Info(tx) => {
                let _ = tx.send(Info {
                    peer_id: self.swarm.local_peer_id().to_string(),
                    listen: self.swarm.listeners().map(|a| a.to_string()).collect(),
                    external: self
                        .swarm
                        .external_addresses()
                        .map(|a| a.to_string())
                        .collect(),
                    connected: self.swarm.connected_peers().count(),
                    relays: self.relays.len(),
                    dns: self.dns.clone(),
                    log: self.log.iter().cloned().collect(),
                });
            }
            Command::PeerId(tx) => {
                let _ = tx.send(*self.swarm.local_peer_id());
            }
        }
    }

    fn on_timer(&mut self) {
        if self.swarm.connected_peers().next().is_none()
            && self
                .bootstrapped_at
                .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
        {
            self.join_dht();
        }
        let connected = self.swarm.connected_peers().next().is_some();
        let due = self
            .announced_at
            .is_none_or(|t| t.elapsed() > ANNOUNCE_EVERY);
        let redo = self.announced_alone && connected;
        if (self.announce_dirty || due || redo) && !self.announce.is_empty() {
            self.announce_dirty = false;
            self.announced_alone = !connected;
            self.announced_at = Some(Instant::now());
            for k in self.announce.clone() {
                let _ = self.swarm.behaviour_mut().kad.start_providing(k);
            }
        }
        self.lookup_due();
        let status = Status {
            connected: self.swarm.connected_peers().count(),
            relays: self.relays.len(),
            reachable: self.swarm.external_addresses().next().is_some(),
        };
        if status != self.status {
            self.status = status.clone();
            self.emit(NetEvent::Status(status));
        }
    }

    /// Start DHT lookups for wanted contacts that are not linked.
    fn lookup_due(&mut self) {
        if self.swarm.connected_peers().next().is_none() {
            return;
        }
        let keys: Vec<RecordKey> = self
            .wants
            .iter()
            .filter(|(k, last)| {
                let linked = self
                    .found
                    .get(*k)
                    .is_some_and(|p| matches!(self.out_peers.get(p), Some(Some(_))));
                let misses = self.misses.get(*k).copied().unwrap_or(0).min(4);
                let wait = (LOOKUP_FIRST_RETRY * (1 << misses)).min(LOOKUP_EVERY);
                !linked && last.is_none_or(|t| t.elapsed() > wait)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            self.wants.insert(k.clone(), Some(Instant::now()));
            let id = self.swarm.behaviour_mut().kad.get_providers(k.clone());
            self.lookups.insert(id, k);
        }
    }

    fn on_swarm(&mut self, ev: SwarmEvent<BehaviourEvent>) {
        match ev {
            SwarmEvent::Behaviour(BehaviourEvent::Kad(kad::Event::OutboundQueryProgressed {
                id,
                result,
                step,
                ..
            })) => {
                if let QueryResult::Bootstrap(Err(e)) = &result {
                    self.note(format!("DHT bootstrap failed: {e}"));
                }
                if let QueryResult::GetProviders(Ok(GetProvidersOk::FoundProviders {
                    key,
                    providers,
                })) = result
                {
                    let me = *self.swarm.local_peer_id();
                    if let Some(peer) = providers.into_iter().find(|p| *p != me) {
                        self.misses.remove(&key);
                        self.found.insert(key, peer);
                        self.open_link(peer);
                        if let Some(mut q) = self.swarm.behaviour_mut().kad.query_mut(&id) {
                            q.finish();
                        }
                    }
                }
                if step.last {
                    if let Some(key) = self.lookups.remove(&id) {
                        let hit = self
                            .found
                            .get(&key)
                            .is_some_and(|p| self.out_peers.contains_key(p));
                        if !hit {
                            *self.misses.entry(key).or_insert(0) += 1;
                            self.note("lookup: contact not online yet".into());
                        }
                    }
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Received {
                peer_id,
                info,
                ..
            })) => {
                if info.protocols.contains(&kad::PROTOCOL_NAME) {
                    for a in &info.listen_addrs {
                        if is_public(a) || self.trust_local {
                            self.swarm
                                .behaviour_mut()
                                .kad
                                .add_address(&peer_id, a.clone());
                        }
                    }
                }
                let hop = StreamProtocol::new(RELAY_HOP);
                if info.protocols.contains(&hop)
                    && self.relays.len() + self.relay_tries.len() < WANT_RELAYS
                    && !self.relays.contains(&peer_id)
                {
                    if let Some(a) = info
                        .listen_addrs
                        .iter()
                        .find(|a| (is_public(a) || self.trust_local) && is_direct(a))
                    {
                        let circuit = a
                            .clone()
                            .with(Protocol::P2p(peer_id))
                            .with(Protocol::P2pCircuit);
                        if self.swarm.listen_on(circuit).is_ok() {
                            self.relay_tries.insert(peer_id);
                        }
                    }
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::RelayClient(
                relay::client::Event::ReservationReqAccepted { relay_peer_id, .. },
            )) => {
                self.note(format!("relay {} accepted us", short(&relay_peer_id)));
                self.relay_tries.remove(&relay_peer_id);
                self.relays.insert(relay_peer_id);
                self.announce_dirty = true;
            }
            SwarmEvent::NewListenAddr { address, .. } => {
                if address.iter().any(|p| p == Protocol::P2pCircuit) {
                    // Our relayed address: publish it so contacts behind
                    // NAT can still reach us.
                    self.swarm.add_external_address(address);
                    self.announce_dirty = true;
                } else if self.dht_server && (is_public(&address) || self.trust_local) {
                    self.swarm.add_external_address(address);
                }
            }
            SwarmEvent::ListenerClosed { addresses, .. } => {
                for a in addresses {
                    if let Some(relay) = relay_of(&a) {
                        self.relays.remove(&relay);
                        self.relay_tries.remove(&relay);
                        self.swarm.remove_external_address(&a);
                    }
                }
            }
            SwarmEvent::ListenerError { error, .. } => {
                self.note(format!("listener error: {error}"));
            }
            SwarmEvent::OutgoingConnectionError { peer_id, error, .. } => {
                // Only the first few failures matter to a person reading the
                // log; the DHT dials many peers that are simply gone.
                if self.swarm.connected_peers().next().is_none() {
                    let who = peer_id.map(|p| short(&p)).unwrap_or_default();
                    let mut msg = error.to_string();
                    msg.truncate(300);
                    self.note(format!("dial {who} failed: {msg}"));
                }
            }
            SwarmEvent::ConnectionEstablished {
                peer_id,
                endpoint,
                num_established,
                ..
            } => {
                if num_established.get() == 1 && self.swarm.connected_peers().count() <= 3 {
                    let addr = endpoint.get_remote_address().clone();
                    self.note(format!("connected {} via {addr}", short(&peer_id)));
                }
            }
            SwarmEvent::ExternalAddrConfirmed { .. } => {
                self.announce_dirty = true;
            }
            SwarmEvent::ConnectionClosed {
                peer_id,
                num_established: 0,
                ..
            } => {
                self.relay_tries.remove(&peer_id);
                self.relays.remove(&peer_id);
            }
            _ => {}
        }
    }

    fn open_link(&mut self, peer: PeerId) {
        if self.out_peers.contains_key(&peer) || self.links.len() >= MAX_LINKS {
            return;
        }
        self.out_peers.insert(peer, None);
        let mut control = self.control.clone();
        let tx = self.link_events_tx.clone();
        tokio::spawn(async move {
            let ev = match tokio::time::timeout(
                Duration::from_secs(45),
                control.open_stream(peer, LINK_PROTOCOL),
            )
            .await
            {
                Ok(Ok(stream)) => LinkEvent::Opened {
                    peer,
                    stream,
                    initiator: true,
                },
                _ => LinkEvent::OpenFailed { peer },
            };
            let _ = tx.send(ev);
        });
    }

    fn on_link(&mut self, ev: LinkEvent) {
        match ev {
            LinkEvent::Opened {
                peer,
                stream,
                initiator,
            } => {
                if self.links.len() >= MAX_LINKS {
                    return;
                }
                let link = self.next_link.fetch_add(1, Ordering::Relaxed);
                if initiator {
                    self.out_peers.insert(peer, Some(link));
                }
                let (w_tx, w_rx) = mpsc::unbounded_channel();
                self.links.insert(link, w_tx);
                self.emit(NetEvent::LinkUp { link, initiator });
                tokio::spawn(run_link(
                    link,
                    peer,
                    stream,
                    w_rx,
                    self.events.clone(),
                    self.link_events_tx.clone(),
                ));
            }
            LinkEvent::OpenFailed { peer } => {
                self.out_peers.remove(&peer);
                // Try again on the next lookup.
                for (k, p) in &self.found {
                    if *p == peer {
                        if let Some(t) = self.wants.get_mut(k) {
                            *t = None;
                        }
                    }
                }
                self.found.retain(|_, p| *p != peer);
            }
            LinkEvent::Closed { link, peer } => {
                self.links.remove(&link);
                if self.out_peers.get(&peer) == Some(&Some(link)) {
                    self.out_peers.remove(&peer);
                }
                self.emit(NetEvent::LinkDown { link });
            }
        }
    }
}

/// Move bytes between one stream and the node until either side stops.
async fn run_link(
    link: u64,
    peer: PeerId,
    stream: libp2p::Stream,
    mut writes: mpsc::UnboundedReceiver<Vec<u8>>,
    events: std_mpsc::Sender<NetEvent>,
    done: mpsc::UnboundedSender<LinkEvent>,
) {
    let (mut rd, mut wr) = stream.split();
    let reader = async {
        loop {
            let mut len = [0u8; 4];
            rd.read_exact(&mut len).await?;
            let len = u32::from_be_bytes(len) as usize;
            if len > MAX_FRAME {
                return Err::<(), std::io::Error>(std::io::ErrorKind::InvalidData.into());
            }
            let mut data = vec![0u8; len];
            rd.read_exact(&mut data).await?;
            if events.send(NetEvent::LinkData { link, data }).is_err() {
                return Ok(());
            }
        }
    };
    let writer = async {
        while let Some(data) = writes.recv().await {
            wr.write_all(&(data.len() as u32).to_be_bytes()).await?;
            wr.write_all(&data).await?;
            wr.flush().await?;
        }
        wr.close().await
    };
    tokio::select! {
        _ = reader => {},
        _ = writer => {},
    }
    let _ = done.send(LinkEvent::Closed { link, peer });
}

/// The system's DNS servers, or public ones if they cannot be read.
fn dns_config(
    given: &[std::net::IpAddr],
) -> (libp2p::dns::ResolverConfig, libp2p::dns::ResolverOpts) {
    use hickory_resolver::config::NameServerConfig;
    if !given.is_empty() {
        // The network's own servers first, public ones as a fallback.
        let mut servers: Vec<NameServerConfig> = given
            .iter()
            .map(|ip| NameServerConfig::udp_and_tcp(*ip))
            .collect();
        for ip in ["1.1.1.1", "77.88.8.8"] {
            servers.push(NameServerConfig::udp_and_tcp(ip.parse().expect("valid")));
        }
        return (
            libp2p::dns::ResolverConfig::from_name_servers(servers),
            Default::default(),
        );
    }
    // On Android hickory reads the DNS servers through JNI and needs an
    // ndk-context that Flutter apps never set up: it panics. Phones use
    // public resolvers instead.
    let system = if cfg!(any(target_os = "android", target_os = "ios")) {
        None
    } else {
        hickory_resolver::system_conf::read_system_conf().ok()
    };
    match system {
        Some((c, o)) if !c.name_servers().is_empty() => (c, o),
        _ => {
            let servers = ["1.1.1.1", "8.8.8.8", "77.88.8.8"]
                .iter()
                .map(|ip| NameServerConfig::udp_and_tcp(ip.parse().expect("valid")))
                .collect();
            (
                libp2p::dns::ResolverConfig::from_name_servers(servers),
                Default::default(),
            )
        }
    }
}

/// The tail of a peer id, enough to tell peers apart in a log.
fn short(p: &PeerId) -> String {
    let s = p.to_string();
    format!("…{}", &s[s.len().saturating_sub(6)..])
}

fn relay_of(a: &Multiaddr) -> Option<PeerId> {
    let mut last_peer = None;
    for p in a.iter() {
        match p {
            Protocol::P2p(id) => last_peer = Some(id),
            Protocol::P2pCircuit => return last_peer,
            _ => {}
        }
    }
    None
}

/// A direct (not relayed) address.
fn is_direct(a: &Multiaddr) -> bool {
    !a.iter().any(|p| p == Protocol::P2pCircuit)
}

/// Not loopback, private or link-local: worth telling others about.
fn is_public(a: &Multiaddr) -> bool {
    a.iter().all(|p| match p {
        Protocol::Ip4(ip) => {
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified())
                && !(ip.octets()[0] == 100 && (ip.octets()[1] & 0xc0) == 64)
        }
        Protocol::Ip6(ip) => {
            !(ip.is_loopback()
                || ip.is_unspecified()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80)
        }
        _ => true,
    })
}

#[cfg(test)]
mod tests;
