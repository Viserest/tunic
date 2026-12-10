//! How packets move: TCP with connections that stay open.
//!
//! libnoders' premade TCP handler opens one short connection per packet and answers to the address
//! in the sender's identity. That cannot serve a node *without* an open port (an HPC worker behind
//! a firewall): nobody could answer it. This transport keeps connections open and writes replies
//! (and requests) back down the connection a peer opened, and it forwards towards peers it only
//! knows through another node.
//!
//! Frame: `u32 big endian length | libnoders packet`. The same framing as `libnoders::tcp`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown as SockShutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use libnoders::{Address, NodeError, Packet};
use utils::lock;

use crate::{Identity, NodeId};

pub const MAX_FRAME: usize = 16 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(100);

struct Conn {
    serial: u64,
    writer: Mutex<TcpStream>,
}

struct Inner {
    myself: NodeId,
    conns: Mutex<HashMap<NodeId, Arc<Conn>>>,
    by_addr: Mutex<HashMap<String, Arc<Conn>>>,
    all: Mutex<Vec<Arc<Conn>>>,
    routes: RwLock<HashMap<NodeId, NodeId>>,
    tx: Mutex<Sender<Vec<u8>>>,
    rx: Mutex<Receiver<Vec<u8>>>,
    stop: AtomicBool,
    serial: AtomicU64,
    default_hops: u8,
}

#[derive(Clone)]
pub struct Transport {
    inner: Arc<Inner>,
    local: Option<SocketAddr>,
}

fn write_frame(conn: &Conn, bytes: &[u8]) -> std::io::Result<()> {
    let mut w = lock(&conn.writer);
    w.write_all(&(bytes.len() as u32).to_be_bytes())?;
    w.write_all(bytes)?;
    w.flush()
}

fn read_frame(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len).ok()?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return None;
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).ok()?;
    Some(buf)
}

impl Transport {
    /// Listen on `listen` (if any; port 0 picks a free port) and be ready to connect out.
    pub fn new(myself: NodeId, listen: Option<SocketAddr>) -> std::io::Result<Transport> {
        let (tx, rx) = channel();
        let default_hops = Packet::new((), (), ()).hops;
        let inner = Arc::new(Inner {
            myself,
            conns: Mutex::new(HashMap::new()),
            by_addr: Mutex::new(HashMap::new()),
            all: Mutex::new(vec![]),
            routes: RwLock::new(HashMap::new()),
            tx: Mutex::new(tx),
            rx: Mutex::new(rx),
            stop: AtomicBool::new(false),
            serial: AtomicU64::new(1),
            default_hops,
        });
        let mut local = None;
        if let Some(addr) = listen {
            let listener = TcpListener::bind(addr)?;
            listener.set_nonblocking(true)?;
            local = Some(listener.local_addr()?);
            let inner = inner.clone();
            thread::Builder::new().name("node-accept".into()).spawn(move || {
                while !inner.stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_nodelay(true);
                            Inner::adopt(&inner, stream, None);
                        }
                        Err(_) => thread::sleep(Duration::from_millis(20)),
                    }
                }
            })?;
        }
        Ok(Transport { inner, local })
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.local
    }

    /// Tell the transport that packets for `dest` can be handed to `via`, which forwards them.
    pub fn set_route(&self, dest: NodeId, via: NodeId) {
        if dest != self.inner.myself && dest != via {
            self.inner.routes.write().unwrap_or_else(|e| e.into_inner()).insert(dest, via);
        }
    }

    pub fn clear_route(&self, dest: &NodeId) {
        self.inner.routes.write().unwrap_or_else(|e| e.into_inner()).remove(dest);
    }

    /// Is there an open connection to this node?
    pub fn connected(&self, id: &NodeId) -> bool {
        lock(&self.inner.conns).contains_key(id)
    }

    pub fn forget(&self, id: &NodeId) {
        if let Some(c) = lock(&self.inner.conns).remove(id) {
            let _ = lock(&c.writer).shutdown(SockShutdown::Both);
        }
        self.clear_route(id);
    }

    /// libnoders send handler.
    pub fn send(&self, to: &Identity, bytes: &[u8]) -> Result<(), NodeError> {
        if bytes.len() > MAX_FRAME {
            return Err(NodeError::Send);
        }
        let inner = &self.inner;
        let dest = to.id;
        if !dest.is_zero() {
            let direct = lock(&inner.conns).get(&dest).cloned();
            if let Some(c) = direct {
                if write_frame(&c, bytes).is_ok() {
                    return Ok(());
                }
                inner.drop_conn(&c);
            }
            let via = inner.routes.read().unwrap_or_else(|e| e.into_inner()).get(&dest).copied();
            if let Some(via) = via {
                let c = lock(&inner.conns).get(&via).cloned();
                if let Some(c) = c {
                    if write_frame(&c, bytes).is_ok() {
                        return Ok(());
                    }
                    inner.drop_conn(&c);
                }
            }
        }
        let Some(addr) = &to.addr else {
            return Err(NodeError::Send);
        };
        let existing = lock(&inner.by_addr).get(addr).cloned();
        if let Some(c) = existing {
            if write_frame(&c, bytes).is_ok() {
                return Ok(());
            }
            inner.drop_conn(&c);
        }
        let sock = addr
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.next())
            .ok_or(NodeError::Send)?;
        let stream = TcpStream::connect_timeout(&sock, CONNECT_TIMEOUT).map_err(|_| NodeError::SendTcp)?;
        let _ = stream.set_nodelay(true);
        let conn = Inner::adopt(inner, stream, Some(addr.clone()));
        if !dest.is_zero() {
            lock(&inner.conns).insert(dest, conn.clone());
        }
        write_frame(&conn, bytes).map_err(|_| NodeError::SendTcp)
    }

    /// libnoders receive handler.
    pub fn receive(&self) -> Result<Vec<u8>, NodeError> {
        let rx = lock(&self.inner.rx);
        match rx.recv_timeout(POLL) {
            Ok(b) => Ok(b),
            Err(RecvTimeoutError::Timeout) => Err(NodeError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(NodeError::ReceiveTcp),
        }
    }

    /// Close everything.
    pub fn stop(&self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        for c in lock(&self.inner.all).drain(..) {
            let _ = lock(&c.writer).shutdown(SockShutdown::Both);
        }
        lock(&self.inner.conns).clear();
        lock(&self.inner.by_addr).clear();
    }
}

impl Inner {
    fn drop_conn(&self, c: &Arc<Conn>) {
        let _ = lock(&c.writer).shutdown(SockShutdown::Both);
        lock(&self.conns).retain(|_, x| x.serial != c.serial);
        lock(&self.by_addr).retain(|_, x| x.serial != c.serial);
        lock(&self.all).retain(|x| x.serial != c.serial);
    }

    /// Take over a connected socket: spawn its reader, remember how to write to it.
    fn adopt(me: &Arc<Inner>, stream: TcpStream, addr_key: Option<String>) -> Arc<Conn> {
        let writer = stream.try_clone().expect("clone socket");
        let _ = writer.set_write_timeout(Some(WRITE_TIMEOUT));
        let conn = Arc::new(Conn {
            serial: me.serial.fetch_add(1, Ordering::Relaxed),
            writer: Mutex::new(writer),
        });
        if let Some(k) = addr_key {
            lock(&me.by_addr).insert(k, conn.clone());
        }
        lock(&me.all).push(conn.clone());
        let (me2, conn2) = (me.clone(), conn.clone());
        let mut stream = stream;
        let _ = thread::Builder::new().name("node-conn".into()).spawn(move || {
            while !me2.stop.load(Ordering::Relaxed) {
                let Some(frame) = read_frame(&mut stream) else {
                    break;
                };
                // A packet that arrives unforwarded tells us who is on the other end.
                if let Ok(p) = Packet::<Identity, Vec<u8>>::decode(&frame) {
                    if p.hops == me2.default_hops && !p.from.id.is_zero() && p.from.id != me2.myself {
                        lock(&me2.conns).insert(p.from.id, conn2.clone());
                    }
                }
                let _ = lock(&me2.tx).send(frame);
            }
            me2.drop_conn(&conn2);
        });
        conn
    }
}

#[allow(dead_code)]
fn _assert_address<T: Address>() {}
