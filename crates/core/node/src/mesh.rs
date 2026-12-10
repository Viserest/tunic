//! The node: identity, peers, abilities, services and calls, on top of libnoders.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use libnoders::Node as LibNode;
use utils::{Shutdown, Value, lock};

use crate::payload::{Call, FileTransfer, Hello, PeerEntry, RouterRequest, RouterResponse, Welcome};
use crate::{Identity, NodeId, Payload, Secure, Transport};

pub type Service = Arc<dyn Fn(&str, Value) -> Result<Value, String> + Send + Sync>;
pub type RouterHandler = Arc<dyn Fn(RouterRequest) -> RouterResponse + Send + Sync>;
pub type FileHandler = Arc<dyn Fn(FileTransfer) -> Result<Payload, String> + Send + Sync>;

#[derive(Clone, Debug)]
pub struct NodeConfig {
    pub name: String,
    /// Address to listen on (`0.0.0.0:7000`, port 0 = any). `None`: a node without an open port.
    pub listen: Option<String>,
    /// Address other nodes should use to reach this node (default: guessed from `listen`).
    pub advertise: Option<String>,
    /// Addresses of nodes to join.
    pub join: Vec<String>,
    /// Abilities announced to every peer (`database`, `hpc-scheduler`, ...).
    pub roles: Vec<String>,
    /// Shared mesh secret. Nodes without it cannot join.
    pub token: Option<String>,
    /// Keep the same identity across restarts.
    pub identity: Option<(NodeId, [u8; 32])>,
    /// Where the current peers are written as json.
    pub peers_file: Option<PathBuf>,
    pub request_timeout: Duration,
    /// A direct peer that fails this many pings in a row is dropped.
    pub max_failures: u32,
    pub ping_interval: Duration,
}

impl Default for NodeConfig {
    fn default() -> Self {
        NodeConfig {
            name: "node".into(),
            listen: None,
            advertise: None,
            join: vec![],
            roles: vec![],
            token: None,
            identity: None,
            peers_file: None,
            request_timeout: Duration::from_secs(30),
            max_failures: 3,
            ping_interval: Duration::from_secs(5),
        }
    }
}

/// A known peer as shown to dashboards, the CLI and the peers file.
#[derive(Clone, Debug)]
pub struct PeerInfo {
    pub id: String,
    pub name: String,
    pub addr: Option<String>,
    pub capabilities: Vec<String>,
    /// Connected to this node itself (as opposed to known through another node).
    pub direct: bool,
    pub via: Option<String>,
    pub last_seen_secs: u64,
}

impl PeerInfo {
    /// What to pass to [`Node::call`]: the address when there is one, else the id.
    pub fn target(&self) -> String {
        self.addr.clone().unwrap_or_else(|| self.id.clone())
    }
    pub fn has(&self, ability: &str) -> bool {
        self.capabilities.iter().any(|c| c == ability)
    }
    pub fn to_value(&self) -> Value {
        utils::json_obj! {
            "id" => self.id.as_str(),
            "name" => self.name.as_str(),
            "address" => self.addr.clone().map(Value::Str).unwrap_or(Value::Null),
            "capabilities" => Value::Array(self.capabilities.iter().map(|c| Value::Str(c.clone())).collect()),
            "direct" => self.direct,
            "via" => self.via.clone().map(Value::Str).unwrap_or(Value::Null),
            "last_seen_secs" => self.last_seen_secs,
        }
    }
}

struct Peer {
    identity: Identity,
    capabilities: Vec<String>,
    seen: u64,
    direct: bool,
    via: Option<NodeId>,
    failures: u32,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

struct State {
    me: Identity,
    secure: Arc<Secure>,
    transport: Transport,
    peers: RwLock<BTreeMap<NodeId, Peer>>,
    caps: RwLock<BTreeSet<String>>,
    services: RwLock<HashMap<String, Service>>,
    router_handler: RwLock<Option<RouterHandler>>,
    file_handler: RwLock<Option<FileHandler>>,
    announce: AtomicBool,
    dirty: AtomicBool,
    cfg: NodeConfig,
}

impl State {
    fn hello(&self) -> Hello {
        Hello {
            identity: self.me.public_part(),
            capabilities: self.caps.read().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect(),
        }
    }

    fn entries(&self) -> Vec<PeerEntry> {
        self.peers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|p| PeerEntry {
                identity: p.identity.clone(),
                capabilities: p.capabilities.clone(),
            })
            .collect()
    }

    /// Record a peer. A known id with another key is ignored: the first key seen stays.
    fn learn(&self, identity: &Identity, caps: Vec<String>, direct: bool, via: Option<NodeId>) -> bool {
        if identity.id == self.me.id || identity.is_wildcard() {
            return false;
        }
        if !self.secure.key_ok(&identity.id, &identity.public) {
            return false;
        }
        let mut peers = self.peers.write().unwrap_or_else(|e| e.into_inner());
        match peers.get_mut(&identity.id) {
            Some(p) => {
                if p.identity.public != identity.public {
                    return false;
                }
                p.identity.name = identity.name.clone();
                if identity.addr.is_some() {
                    p.identity.addr = identity.addr.clone();
                }
                p.capabilities = caps;
                p.seen = now();
                if direct {
                    p.direct = true;
                    p.via = None;
                    p.failures = 0;
                    self.transport.clear_route(&identity.id);
                }
            }
            None => {
                if let (false, Some(v)) = (direct, via) {
                    self.transport.set_route(identity.id, v);
                }
                peers.insert(
                    identity.id,
                    Peer {
                        identity: identity.public_part(),
                        capabilities: caps,
                        seen: now(),
                        direct,
                        via: if direct { None } else { via },
                        failures: 0,
                    },
                );
            }
        }
        self.dirty.store(true, Ordering::Relaxed);
        true
    }

    fn touch(&self, id: &NodeId) {
        if let Some(p) = self.peers.write().unwrap_or_else(|e| e.into_inner()).get_mut(id) {
            p.seen = now();
            p.failures = 0;
        }
    }

    fn known(&self, id: &NodeId) -> bool {
        self.peers.read().unwrap_or_else(|e| e.into_inner()).contains_key(id)
    }

    fn dispatch(&self, from: &Identity, payload: Payload) -> Payload {
        match payload {
            Payload::Hello(h) => {
                if h.identity.id != from.id || h.identity.public != from.public {
                    return Payload::Error("hello does not match its sender".into());
                }
                if !self.learn(&h.identity, h.capabilities, true, None) {
                    return Payload::Error("this id is already known with another key".into());
                }
                Payload::Welcome(Welcome {
                    hello: self.hello(),
                    peers: self.entries(),
                })
            }
            _ if !self.known(&from.id) => Payload::Error("unknown peer: say hello first".into()),
            Payload::Ping => {
                self.touch(&from.id);
                Payload::Pong
            }
            Payload::GetPeers => Payload::Peers(self.entries()),
            Payload::Announce(caps) => {
                self.learn(from, caps, true, None);
                Payload::Ok
            }
            Payload::Router(req) => {
                let h = self.router_handler.read().unwrap_or_else(|e| e.into_inner()).clone();
                match h {
                    Some(h) => Payload::RouterReply(h(req)),
                    None => Payload::Error("this node does not serve routes".into()),
                }
            }
            Payload::Drive(t) => {
                let h = self.file_handler.read().unwrap_or_else(|e| e.into_inner()).clone();
                match h {
                    Some(h) => h(t).unwrap_or_else(Payload::Error),
                    None => Payload::Error("this node does not serve files".into()),
                }
            }
            other => {
                let Some(name) = other.service_name().map(str::to_string) else {
                    return Payload::Error("unexpected payload".into());
                };
                let Some(call) = other.as_call().cloned() else {
                    return Payload::Error("unexpected payload".into());
                };
                let svc = self.services.read().unwrap_or_else(|e| e.into_inner()).get(&name).cloned();
                match svc {
                    Some(f) => match f(&call.method, call.body) {
                        Ok(v) => Payload::Reply(v),
                        Err(e) => Payload::Error(e),
                    },
                    None => Payload::Error(format!("this node has no `{name}` service")),
                }
            }
        }
    }
}

pub struct Node {
    state: Arc<State>,
    ln: LibNode<Identity, Payload>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    started: AtomicBool,
}

fn guess_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").map(|_| s))
        .and_then(|s| s.local_addr())
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

impl Node {
    pub fn new(cfg: NodeConfig) -> Result<Arc<Node>, String> {
        let (id, secret) = match cfg.identity {
            Some(x) => x,
            None => (NodeId::random(), libnoders::crypto::x25519_keypair().map_err(|e| format!("{e:?}"))?.0),
        };
        let bind: Option<SocketAddr> = match &cfg.listen {
            Some(l) => Some(
                l.to_socket_addrs()
                    .map_err(|e| format!("node.listen {l}: {e}"))?
                    .next()
                    .ok_or(format!("node.listen {l}: no address"))?,
            ),
            None => None,
        };
        let transport = Transport::new(id, bind).map_err(|e| format!("node port: {e}"))?;
        let advertise = match (&cfg.advertise, transport.local_addr()) {
            (Some(a), _) => Some(a.clone()),
            (None, Some(l)) if l.ip().is_unspecified() => Some(format!("{}:{}", guess_ip(), l.port())),
            (None, Some(l)) => Some(l.to_string()),
            (None, None) => None,
        };
        let me = Identity::local(id, &cfg.name, advertise, secret);
        let secure = Arc::new(Secure::new(cfg.token.as_deref()));
        let state = Arc::new(State {
            me: me.clone(),
            secure: secure.clone(),
            transport: transport.clone(),
            peers: RwLock::new(BTreeMap::new()),
            caps: RwLock::new(cfg.roles.iter().cloned().collect()),
            services: RwLock::new(HashMap::new()),
            router_handler: RwLock::new(None),
            file_handler: RwLock::new(None),
            announce: AtomicBool::new(false),
            dirty: AtomicBool::new(true),
            cfg: cfg.clone(),
        });
        let (enc, dec, send_t, recv_t) = (secure.clone(), secure, transport.clone(), transport);
        let st = state.clone();
        let ln = LibNode::<Identity, Payload>::new(me)
            .encryption(
                move |f: &Identity, t: &Identity, p: Payload| enc.encrypt(f, t, p),
                move |f: &Identity, t: &Identity, b: Vec<u8>| dec.decrypt(f, t, b),
            )
            .handler(
                move |_from: &Identity, to: &Identity, bytes: Vec<u8>| send_t.send(to, &bytes),
                move || recv_t.receive(),
            )
            .request_timeout(cfg.request_timeout)
            .peer_timeout(Duration::from_secs(3600))
            .on_request(move |from: &Identity, p: Payload| Some(st.dispatch(from, p)));
        Ok(Arc::new(Node {
            state,
            ln,
            threads: Mutex::new(vec![]),
            started: AtomicBool::new(false),
        }))
    }

    // ---------------------------------------------------------------- identity & abilities

    pub fn id(&self) -> NodeId {
        self.state.me.id
    }
    pub fn name(&self) -> &str {
        &self.state.me.name
    }
    /// The identity other nodes see (no secret key).
    pub fn identity(&self) -> Identity {
        self.state.me.public_part()
    }
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.state.transport.local_addr()
    }
    pub fn token_set(&self) -> bool {
        self.state.secure.has_token()
    }

    /// Announce an ability (`database`, `hpc-worker`, `route:calendar/public`, `feature:drive`).
    pub fn add_role(&self, role: &str) {
        if self.state.caps.write().unwrap_or_else(|e| e.into_inner()).insert(role.to_string()) {
            self.state.announce.store(true, Ordering::Relaxed);
        }
    }
    pub fn remove_role(&self, role: &str) {
        if self.state.caps.write().unwrap_or_else(|e| e.into_inner()).remove(role) {
            self.state.announce.store(true, Ordering::Relaxed);
        }
    }
    pub fn roles(&self) -> Vec<String> {
        self.state.caps.read().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }

    /// Answer calls for `name` (`Payload::call(name, ..)` and `Payload::Service`).
    pub fn register_service<F>(&self, name: &str, f: F)
    where
        F: Fn(&str, Value) -> Result<Value, String> + Send + Sync + 'static,
    {
        self.state
            .services
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_string(), Arc::new(f));
    }

    /// Serve tunnelled http requests (see the router's `Tunnel`).
    pub fn set_router_handler(&self, h: RouterHandler) {
        *self.state.router_handler.write().unwrap_or_else(|e| e.into_inner()) = Some(h);
    }

    /// Serve file chunks for Drive.
    pub fn set_file_handler(&self, h: FileHandler) {
        *self.state.file_handler.write().unwrap_or_else(|e| e.into_inner()) = Some(h);
    }

    // ---------------------------------------------------------------- peers

    pub fn peers(&self) -> Vec<PeerInfo> {
        let t = now();
        let peers = self.state.peers.read().unwrap_or_else(|e| e.into_inner());
        peers
            .values()
            .map(|p| PeerInfo {
                id: p.identity.id.to_string(),
                name: p.identity.name.clone(),
                addr: p.identity.addr.clone(),
                capabilities: p.capabilities.clone(),
                direct: p.direct,
                via: p.via.map(|v| v.to_string()),
                last_seen_secs: t.saturating_sub(p.seen),
            })
            .collect()
    }

    pub fn peers_with_role(&self, role: &str) -> Vec<PeerInfo> {
        self.peers().into_iter().filter(|p| p.has(role)).collect()
    }

    /// The peers as json: what `tunic peers`, `GET /node/api/peers` and the peers file show.
    pub fn peers_json(&self) -> Value {
        let me = utils::json_obj! {
            "id" => self.id().to_string(),
            "name" => self.name(),
            "address" => self.state.me.addr.clone().map(Value::Str).unwrap_or(Value::Null),
            "capabilities" => Value::Array(self.roles().into_iter().map(Value::Str).collect()),
        };
        utils::json_obj! {
            "self" => me,
            "peers" => Value::Array(self.peers().iter().map(PeerInfo::to_value).collect()),
            "updated" => now(),
        }
    }

    pub fn write_peers_file(&self) {
        if let Some(path) = &self.state.cfg.peers_file {
            let tmp = path.with_extension("tmp");
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if std::fs::write(&tmp, self.peers_json().to_json()).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }

    // ---------------------------------------------------------------- calls

    fn resolve(&self, target: &str) -> Result<Identity, String> {
        if let Some(id) = NodeId::parse(target) {
            return self
                .state
                .peers
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .map(|p| p.identity.clone())
                .ok_or_else(|| format!("no peer {target}"));
        }
        let by_addr = |t: &str| {
            self.state
                .peers
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .find(|p| p.identity.addr.as_deref() == Some(t))
                .map(|p| p.identity.clone())
        };
        if let Some(i) = by_addr(target) {
            return Ok(i);
        }
        self.hello(target)
    }

    /// First contact with the node at `addr`; returns its identity.
    pub fn hello(&self, addr: &str) -> Result<Identity, String> {
        match self.ln.send(&Identity::wildcard(addr), Payload::Hello(self.state.hello())) {
            Ok(pkt) => match pkt.payload {
            Payload::Welcome(w) => {
                let who = w.hello.identity.clone();
                if who.id == self.state.me.id {
                    return Err("that is this node".into());
                }
                let mut who_addr = who.clone();
                if who_addr.addr.is_none() {
                    who_addr.addr = Some(addr.to_string());
                }
                if !self.state.learn(&who_addr, w.hello.capabilities, true, None) {
                    return Err("peer key does not match the one known for its id".into());
                }
                for p in w.peers {
                    self.state.learn(&p.identity, p.capabilities, false, Some(who.id));
                }
                Ok(who_addr)
            }
            Payload::Error(e) => Err(e),
            _ => Err("unexpected answer to hello".into()),
            },
            Err(e) => Err(format!("hello {addr}: {e:?}")),
        }
    }

    /// Send a payload to a peer (id or address) and wait for the answer.
    pub fn request(&self, target: &str, payload: Payload) -> Result<Payload, String> {
        let to = self.resolve(target)?;
        let r = self
            .ln
            .send(&to, payload)
            .map(|p| p.payload)
            .map_err(|e| format!("{target}: {e:?}"));
        match &r {
            Ok(_) => self.state.touch(&to.id),
            Err(_) => {}
        }
        r
    }

    /// [`request`](Node::request) that gives up after `timeout`.
    pub fn request_timeout(self: &Arc<Self>, target: &str, payload: Payload, timeout: Duration) -> Result<Payload, String> {
        if timeout >= self.state.cfg.request_timeout {
            return self.request(target, payload);
        }
        let (tx, rx) = channel();
        let me = self.clone();
        let target = target.to_string();
        thread::spawn(move || {
            let _ = tx.send(me.request(&target, payload));
        });
        rx.recv_timeout(timeout).map_err(|_| "timed out".to_string())?
    }

    /// Call `service.method(body)` on a peer.
    pub fn call(&self, target: &str, service: &str, method: &str, body: Value) -> Result<Value, String> {
        match self.request(target, Payload::call(service, Call::new(method, body)))? {
            Payload::Reply(v) => Ok(v),
            Payload::Error(e) => Err(e),
            _ => Err("unexpected answer".into()),
        }
    }

    pub fn call_timeout(self: &Arc<Self>, target: &str, service: &str, method: &str, body: Value, timeout: Duration) -> Result<Value, String> {
        match self.request_timeout(target, Payload::call(service, Call::new(method, body)), timeout)? {
            Payload::Reply(v) => Ok(v),
            Payload::Error(e) => Err(e),
            _ => Err("unexpected answer".into()),
        }
    }

    /// Call a peer that announced `role`; tries each until one answers.
    pub fn call_role(&self, role: &str, service: &str, method: &str, body: Value) -> Result<Value, String> {
        let mut peers = self.peers_with_role(role);
        peers.sort_by_key(|p| (!p.direct, p.last_seen_secs));
        if peers.is_empty() {
            return Err(format!("no peer with the `{role}` role"));
        }
        let mut last = String::new();
        for p in peers {
            match self.call(&p.target(), service, method, body.clone()) {
                Ok(v) => return Ok(v),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    // ---------------------------------------------------------------- life cycle

    /// Start listening and keeping the mesh alive. Stops when `shutdown` triggers.
    pub fn start(self: &Arc<Self>, shutdown: &Shutdown) -> Result<(), String> {
        if self.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.ln.start().map_err(|e| format!("node: {e:?}"))?;
        let me = self.clone();
        let sd = shutdown.clone();
        let h = thread::Builder::new()
            .name("node-maintain".into())
            .spawn(move || me.maintain(&sd))
            .map_err(|e| e.to_string())?;
        lock(&self.threads).push(h);
        Ok(())
    }

    /// Wait for the node's threads (after shutdown).
    pub fn join(&self) {
        let hs: Vec<_> = lock(&self.threads).drain(..).collect();
        for h in hs {
            let _ = h.join();
        }
    }

    fn maintain(self: &Arc<Self>, shutdown: &Shutdown) {
        let mut joined: BTreeSet<String> = BTreeSet::new();
        let mut last_ping = std::time::Instant::now() - self.state.cfg.ping_interval;
        let mut last_write = std::time::Instant::now() - Duration::from_secs(60);
        let mut last_join = std::time::Instant::now() - Duration::from_secs(60);
        while !shutdown.is_triggered() {
            // join list: retry until each answers, again whenever a joined peer is lost
            if last_join.elapsed() >= Duration::from_secs(2) {
                last_join = std::time::Instant::now();
                for addr in &self.state.cfg.join {
                    let present = self.peers().iter().any(|p| p.direct && p.addr.as_deref() == Some(addr.as_str()));
                    if !present {
                        joined.remove(addr);
                    }
                    if !joined.contains(addr) && self.hello(addr).is_ok() {
                        joined.insert(addr.clone());
                    }
                }
            }
            if self.state.announce.swap(false, Ordering::Relaxed) {
                let caps = self.roles();
                for p in self.peers().into_iter().filter(|p| p.direct) {
                    let _ = self.request(&p.id, Payload::Announce(caps.clone()));
                }
            }
            if last_ping.elapsed() >= self.state.cfg.ping_interval {
                last_ping = std::time::Instant::now();
                self.health_round();
            }
            if self.state.dirty.swap(false, Ordering::Relaxed) || last_write.elapsed() >= Duration::from_secs(10) {
                last_write = std::time::Instant::now();
                self.write_peers_file();
            }
            shutdown.sleep(Duration::from_millis(250));
        }
        self.write_peers_file();
        self.ln.stop();
        self.state.transport.stop();
    }

    fn health_round(self: &Arc<Self>) {
        for p in self.peers() {
            let Some(id) = NodeId::parse(&p.id) else { continue };
            if p.direct {
                match self.request(&p.id, Payload::Ping) {
                    Ok(Payload::Pong) => {
                        // gossip: learn who the peer knows now
                        if let Ok(Payload::Peers(list)) = self.request(&p.id, Payload::GetPeers) {
                            for e in list {
                                self.state.learn(&e.identity, e.capabilities, false, Some(id));
                            }
                        }
                    }
                    _ => self.fail(&id),
                }
            } else if p.addr.is_some() {
                // gossiped and reachable: become a direct peer
                let _ = self.hello(&p.target());
            } else if now().saturating_sub(self.state.peers.read().unwrap_or_else(|e| e.into_inner()).get(&id).map(|x| x.seen).unwrap_or(0)) > 60 {
                // a peer only known through another node, not heard of for a minute
                self.fail(&id);
            }
        }
    }

    fn fail(&self, id: &NodeId) {
        let mut peers = self.state.peers.write().unwrap_or_else(|e| e.into_inner());
        let drop_it = peers
            .get_mut(id)
            .map(|p| {
                p.failures += 1;
                p.failures >= self.state.cfg.max_failures
            })
            .unwrap_or(false);
        if drop_it {
            peers.remove(id);
            self.state.transport.forget(id);
            self.state.dirty.store(true, Ordering::Relaxed);
        }
    }
}
