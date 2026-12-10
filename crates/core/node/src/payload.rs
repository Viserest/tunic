//! The one payload every node of a tunic mesh speaks.
//!
//! Everything sent between daemons goes through [`Payload`]. It is a large enum: one variant per kind
//! of traffic (`Database`, `Router`, `Hpc`, `Drive`, ...). All traffic is request/response; a call is
//! answered with [`Payload::Reply`] or [`Payload::Error`].
//!
//! Wire form of a payload (inside the encrypted body of a libnoders packet):
//!
//! ```text
//! version u8 | type u8 | body
//! ```
//!
//! `type` is the variant ([`Payload::type_id`]); a database request, for instance, is
//! `Payload::Database(Call { method: "get", body: {scope, collection, id} })`.

use libnoders::wire::{Reader, Writer};
use utils::Value;

use crate::Identity;

/// Version of the payload layout. Bump when a variant changes shape; new variants only need new
/// type numbers.
pub const PAYLOAD_VERSION: u8 = 1;

/// A named operation with a structured body.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub method: String,
    pub body: Value,
}

impl Call {
    pub fn new(method: &str, body: Value) -> Call {
        Call {
            method: method.into(),
            body,
        }
    }
}

/// What a node tells another about itself.
#[derive(Clone, Debug)]
pub struct Hello {
    pub identity: Identity,
    /// What this node can do: roles (`database`, `hpc-scheduler`), `route:<tag>` for every router
    /// tag it serves, `feature:<name>` for every running feature.
    pub capabilities: Vec<String>,
}

/// A peer as it is gossiped: identity plus abilities.
#[derive(Clone, Debug)]
pub struct PeerEntry {
    pub identity: Identity,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Welcome {
    pub hello: Hello,
    /// Peers the answering node knows (direct or through others).
    pub peers: Vec<PeerEntry>,
}

/// A http request tunnelled to another node (the router's "this node does not serve that tag").
#[derive(Clone, Debug, PartialEq)]
pub struct RouterRequest {
    pub method: String,
    pub target: String,
    pub host: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RouterResponse {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// A piece of a file moving from one node to another (Drive).
#[derive(Clone, Debug, PartialEq)]
pub enum FileTransfer {
    /// Ask for `len` bytes of file `id` starting at `offset`.
    Get { id: String, offset: u64, len: u32 },
    /// Answer to `Get`, or a push when sent unasked.
    Chunk {
        id: String,
        offset: u64,
        total: u64,
        data: Vec<u8>,
    },
}

#[derive(Clone, Debug)]
pub enum Payload {
    // ---- the mesh itself
    Hello(Hello),
    Welcome(Welcome),
    Ping,
    Pong,
    /// Ask for the peers a node knows.
    GetPeers,
    Peers(Vec<PeerEntry>),
    /// A node's abilities changed.
    Announce(Vec<String>),
    // ---- answers
    Ok,
    Reply(Value),
    Error(String),
    // ---- core
    Database(Call),
    Router(RouterRequest),
    RouterReply(RouterResponse),
    // ---- premade: user
    User(Call),
    Contacts(Call),
    Calling(Call),
    Messaging(Call),
    Email(Call),
    Calendar(Call),
    SocialMedia(Call),
    Wallet(Call),
    Maps(Call),
    // ---- premade: storage
    Drive(FileTransfer),
    DriveCall(Call),
    Docs(Call),
    Media(Call),
    // ---- premade: health, education, business
    Habits(Call),
    Food(Call),
    Workout(Call),
    Hpc(Call),
    Games(Call),
    Intelligence(Call),
    Hiring(Call),
    Store(Call),
    // ---- third-party
    Containers(Call),
    Vnc(Call),
    Ssh(Call),
    Vpn(Call),
    Git(Call),
    TorNode(Call),
    I2pRouter(Call),
    Jellyfin(Call),
    Xmpp(Call),
    Signal(Call),
    Simplex(Call),
    /// Any other service by name (library users' own features).
    Service(String, Call),
}

macro_rules! call_variants {
    ($( $variant:ident = $tag:expr, $name:expr; )*) => {
        impl Payload {
            /// The service name a call variant is dispatched to.
            pub fn service_name(&self) -> Option<&str> {
                match self {
                    $( Payload::$variant(_) => Some($name), )*
                    Payload::Service(n, _) => Some(n.as_str()),
                    _ => None,
                }
            }
            /// A call payload for the named service (typed variant when the name is a built-in one).
            pub fn call(service: &str, call: Call) -> Payload {
                match service {
                    $( $name => Payload::$variant(call), )*
                    other => Payload::Service(other.to_string(), call),
                }
            }
            /// The call of a call-carrying variant.
            pub fn as_call(&self) -> Option<&Call> {
                match self {
                    $( Payload::$variant(c) => Some(c), )*
                    Payload::Service(_, c) => Some(c),
                    _ => None,
                }
            }
            fn decode_call(tag: u8, r: &mut Reader) -> Option<Option<Payload>> {
                match tag {
                    $( $tag => Some(Some(Payload::$variant(read_call(r)?))), )*
                    _ => Some(None),
                }
            }
            fn call_tag(&self) -> Option<u8> {
                match self {
                    $( Payload::$variant(_) => Some($tag), )*
                    _ => None,
                }
            }
        }
    };
}

call_variants! {
    Database = 20, "database";
    User = 30, "user";
    Contacts = 31, "contacts";
    Calling = 32, "calling";
    Messaging = 33, "messaging";
    Email = 34, "email";
    Calendar = 35, "calendar";
    SocialMedia = 36, "social-media";
    Wallet = 37, "wallet";
    Maps = 38, "maps";
    DriveCall = 41, "drive";
    Docs = 42, "docs";
    Media = 43, "media";
    Habits = 50, "habits";
    Food = 51, "food";
    Workout = 52, "workout";
    Hpc = 53, "hpc";
    Games = 54, "games";
    Intelligence = 55, "intelligence";
    Hiring = 56, "hiring";
    Store = 57, "store";
    Containers = 70, "containers";
    Vnc = 71, "vnc";
    Ssh = 72, "ssh";
    Vpn = 73, "vpn";
    Git = 74, "git";
    TorNode = 75, "tor-node";
    I2pRouter = 76, "i2p-router";
    Jellyfin = 77, "jellyfin";
    Xmpp = 78, "xmpp";
    Signal = 79, "signal";
    Simplex = 80, "simplex";
}

const T_HELLO: u8 = 1;
const T_WELCOME: u8 = 2;
const T_PING: u8 = 3;
const T_PONG: u8 = 4;
const T_GET_PEERS: u8 = 5;
const T_PEERS: u8 = 6;
const T_ANNOUNCE: u8 = 7;
const T_OK: u8 = 10;
const T_REPLY: u8 = 11;
const T_ERROR: u8 = 12;
const T_ROUTER: u8 = 21;
const T_ROUTER_REPLY: u8 = 22;
const T_DRIVE: u8 = 40;
const T_SERVICE: u8 = 250;

impl Payload {
    /// The "type" byte of the wire form.
    pub fn type_id(&self) -> u8 {
        if let Some(t) = self.call_tag() {
            return t;
        }
        match self {
            Payload::Hello(_) => T_HELLO,
            Payload::Welcome(_) => T_WELCOME,
            Payload::Ping => T_PING,
            Payload::Pong => T_PONG,
            Payload::GetPeers => T_GET_PEERS,
            Payload::Peers(_) => T_PEERS,
            Payload::Announce(_) => T_ANNOUNCE,
            Payload::Ok => T_OK,
            Payload::Reply(_) => T_REPLY,
            Payload::Error(_) => T_ERROR,
            Payload::Router(_) => T_ROUTER,
            Payload::RouterReply(_) => T_ROUTER_REPLY,
            Payload::Drive(_) => T_DRIVE,
            Payload::Service(..) => T_SERVICE,
            _ => unreachable!("call variants have tags"),
        }
    }

    /// Handshake payloads may travel unsealed to a node whose key is not known yet.
    pub fn is_handshake(&self) -> bool {
        matches!(self, Payload::Hello(_))
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u8(PAYLOAD_VERSION).u8(self.type_id());
        match self {
            Payload::Hello(h) => write_hello(&mut w, h),
            Payload::Welcome(x) => {
                write_hello(&mut w, &x.hello);
                write_peers(&mut w, &x.peers);
            }
            Payload::Ping | Payload::Pong | Payload::GetPeers | Payload::Ok => {}
            Payload::Peers(p) => write_peers(&mut w, p),
            Payload::Announce(c) => write_strs(&mut w, c),
            Payload::Reply(v) => {
                w.bytes(&utils::bin::encode(v));
            }
            Payload::Error(e) => {
                w.str(e);
            }
            Payload::Router(r) => {
                w.str(&r.method).str(&r.target);
                match &r.host {
                    Some(h) => w.u8(1).str(h),
                    None => w.u8(0),
                };
                write_headers(&mut w, &r.headers);
                w.bytes(&r.body);
            }
            Payload::RouterReply(r) => {
                w.u16(r.status).str(&r.content_type);
                write_headers(&mut w, &r.headers);
                w.bytes(&r.body);
            }
            Payload::Drive(t) => match t {
                FileTransfer::Get { id, offset, len } => {
                    w.u8(0).str(id).u64(*offset).u32(*len);
                }
                FileTransfer::Chunk {
                    id,
                    offset,
                    total,
                    data,
                } => {
                    w.u8(1).str(id).u64(*offset).u64(*total).bytes(data);
                }
            },
            Payload::Service(name, c) => {
                w.str(name);
                write_call(&mut w, c);
            }
            other => {
                if let Some(c) = other.as_call() {
                    write_call(&mut w, c);
                }
            }
        }
        w.finish()
    }

    pub fn decode(bytes: &[u8]) -> Result<Payload, String> {
        let mut r = Reader::new(bytes);
        let version = r.u8().ok_or("empty payload")?;
        if version != PAYLOAD_VERSION {
            return Err(format!("payload version {version} is not understood"));
        }
        let tag = r.u8().ok_or("payload has no type")?;
        Self::decode_body(tag, &mut r).ok_or_else(|| format!("malformed payload of type {tag}"))
    }

    fn decode_body(tag: u8, r: &mut Reader) -> Option<Payload> {
        if let Some(p) = Self::decode_call(tag, r)? {
            return Some(p);
        }
        Some(match tag {
            T_HELLO => Payload::Hello(read_hello(r)?),
            T_WELCOME => Payload::Welcome(Welcome {
                hello: read_hello(r)?,
                peers: read_peers(r)?,
            }),
            T_PING => Payload::Ping,
            T_PONG => Payload::Pong,
            T_GET_PEERS => Payload::GetPeers,
            T_PEERS => Payload::Peers(read_peers(r)?),
            T_ANNOUNCE => Payload::Announce(read_strs(r)?),
            T_OK => Payload::Ok,
            T_REPLY => Payload::Reply(utils::bin::decode(r.bytes()?).ok()?),
            T_ERROR => Payload::Error(r.str()?),
            T_ROUTER => Payload::Router(RouterRequest {
                method: r.str()?,
                target: r.str()?,
                host: match r.u8()? {
                    0 => None,
                    _ => Some(r.str()?),
                },
                headers: read_headers(r)?,
                body: r.bytes()?.to_vec(),
            }),
            T_ROUTER_REPLY => Payload::RouterReply(RouterResponse {
                status: r.u16()?,
                content_type: r.str()?,
                headers: read_headers(r)?,
                body: r.bytes()?.to_vec(),
            }),
            T_DRIVE => Payload::Drive(match r.u8()? {
                0 => FileTransfer::Get {
                    id: r.str()?,
                    offset: r.u64()?,
                    len: r.u32()?,
                },
                1 => FileTransfer::Chunk {
                    id: r.str()?,
                    offset: r.u64()?,
                    total: r.u64()?,
                    data: r.bytes()?.to_vec(),
                },
                _ => return None,
            }),
            T_SERVICE => Payload::Service(r.str()?, read_call(r)?),
            _ => return None,
        })
    }
}

impl From<Payload> for Vec<u8> {
    fn from(p: Payload) -> Vec<u8> {
        p.encode()
    }
}

impl TryFrom<Vec<u8>> for Payload {
    type Error = String;
    fn try_from(b: Vec<u8>) -> Result<Payload, String> {
        Payload::decode(&b)
    }
}

fn write_call(w: &mut Writer, c: &Call) {
    w.str(&c.method).bytes(&utils::bin::encode(&c.body));
}
fn read_call(r: &mut Reader) -> Option<Call> {
    Some(Call {
        method: r.str()?,
        body: utils::bin::decode(r.bytes()?).ok()?,
    })
}
fn write_strs(w: &mut Writer, v: &[String]) {
    w.u32(v.len() as u32);
    for s in v {
        w.str(s);
    }
}
fn read_strs(r: &mut Reader) -> Option<Vec<String>> {
    let n = r.u32()? as usize;
    if n > 65_536 {
        return None;
    }
    (0..n).map(|_| r.str()).collect()
}
fn write_headers(w: &mut Writer, h: &[(String, String)]) {
    w.u32(h.len() as u32);
    for (k, v) in h {
        w.str(k).str(v);
    }
}
fn read_headers(r: &mut Reader) -> Option<Vec<(String, String)>> {
    let n = r.u32()? as usize;
    if n > 4096 {
        return None;
    }
    (0..n).map(|_| Some((r.str()?, r.str()?))).collect()
}
fn write_hello(w: &mut Writer, h: &Hello) {
    h.identity.encode(w);
    write_strs(w, &h.capabilities);
}
fn read_hello(r: &mut Reader) -> Option<Hello> {
    Some(Hello {
        identity: Identity::decode(r)?,
        capabilities: read_strs(r)?,
    })
}
fn write_peers(w: &mut Writer, p: &[PeerEntry]) {
    w.u32(p.len() as u32);
    for e in p {
        e.identity.encode(w);
        write_strs(w, &e.capabilities);
    }
}
fn read_peers(r: &mut Reader) -> Option<Vec<PeerEntry>> {
    let n = r.u32()? as usize;
    if n > 4096 {
        return None;
    }
    (0..n)
        .map(|_| {
            Some(PeerEntry {
                identity: Identity::decode(r)?,
                capabilities: read_strs(r)?,
            })
        })
        .collect()
}
