//! Who a node is: an id, a name, an optional reachable address and a public key.
//!
//! The identity travels in every packet header (libnoders requires that), so it contains
//! everything a peer needs: the X25519 public key used to seal packets to this node and the address
//! other nodes can connect to, if there is one. Nodes without an open port have no address.

use std::fmt;
use std::hash::{Hash, Hasher};

use libnoders::Address;
use libnoders::wire::{Reader, Writer};

/// 128 bit random node id.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct NodeId(pub [u8; 16]);

impl NodeId {
    /// "Whoever answers at this address": used for the first contact with a peer whose id is not
    /// known yet. Equal to every id when compared as an [`Identity`].
    pub const ZERO: NodeId = NodeId([0; 16]);

    pub fn random() -> NodeId {
        let mut b = [0u8; 16];
        b.copy_from_slice(&utils::random_bytes(16));
        if b == [0; 16] {
            b[0] = 1;
        }
        NodeId(b)
    }
    pub fn parse(s: &str) -> Option<NodeId> {
        let b = utils::text::from_hex(s.trim())?;
        Some(NodeId(b.try_into().ok()?))
    }
    pub fn is_zero(&self) -> bool {
        self.0 == [0; 16]
    }
    /// First eight hex digits, as shown in dashboards.
    pub fn short(&self) -> String {
        utils::text::to_hex(&self.0[..4])
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&utils::text::to_hex(&self.0))
    }
}
impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({})", self.short())
    }
}

#[derive(Clone)]
pub struct Identity {
    pub id: NodeId,
    /// Name shown to other nodes.
    pub name: String,
    /// `host:port` other nodes connect to. `None` for a node without an open port.
    pub addr: Option<String>,
    /// X25519 public key.
    pub public: [u8; 32],
    secret: Option<[u8; 32]>,
}

impl Identity {
    /// The local identity, with its secret key.
    pub fn local(id: NodeId, name: &str, addr: Option<String>, secret: [u8; 32]) -> Identity {
        Identity {
            id,
            name: name.to_string(),
            addr,
            public: libnoders::crypto::x25519_public(&secret),
            secret: Some(secret),
        }
    }

    /// An identity known only by address (first contact).
    pub fn wildcard(addr: &str) -> Identity {
        Identity {
            id: NodeId::ZERO,
            name: String::new(),
            addr: Some(addr.to_string()),
            public: [0; 32],
            secret: None,
        }
    }

    /// The same identity without the secret key (what is sent to other nodes).
    pub fn public_part(&self) -> Identity {
        Identity {
            secret: None,
            ..self.clone()
        }
    }

    pub fn is_wildcard(&self) -> bool {
        self.id.is_zero()
    }

    pub fn secret(&self) -> Option<[u8; 32]> {
        self.secret
    }

    /// Encode without the secret.
    pub fn encode(&self, w: &mut Writer) {
        w.raw(&self.id.0).str(&self.name);
        match &self.addr {
            Some(a) => w.u8(1).str(a),
            None => w.u8(0),
        };
        w.raw(&self.public);
    }

    pub fn decode(r: &mut Reader) -> Option<Identity> {
        let id = NodeId(r.take(16)?.try_into().ok()?);
        let name = r.str()?;
        let addr = match r.u8()? {
            0 => None,
            1 => Some(r.str()?),
            _ => return None,
        };
        let public = r.array32()?;
        Some(Identity {
            id,
            name,
            addr,
            public,
            secret: None,
        })
    }
}

/// Two identities are equal when their ids are, and the zero id (see [`NodeId::ZERO`]) equals every
/// id: that is how a packet for "whoever listens at this address" is accepted.
impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id || self.id.is_zero() || other.id.is_zero()
    }
}
impl Eq for Identity {}

impl Hash for Identity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Identity({} {:?} {:?})", self.id.short(), self.name, self.addr)
    }
}

impl Address for Identity {
    fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        self.encode(&mut w);
        w.finish()
    }
    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader::new(bytes);
        let id = Identity::decode(&mut r)?;
        (r.remaining() == 0).then_some(id)
    }
}
