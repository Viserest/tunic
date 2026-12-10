//! The tunic node: peer to peer communication on top of [libnoders](https://github.com/Viserest/libnoders).
//!
//! libnoders provides the connection, the encryption hook, request/response and forwarding. This
//! crate provides what tunic puts on it:
//!
//! * [`Identity`]: node id, name, reachable address and public key (what libnoders calls an `Address`),
//! * [`Payload`]: the one large enum every tunic traffic is (database, router, hpc, drive, ...),
//! * [`Transport`]: TCP that keeps connections open so nodes without an open port can be answered
//!   and reached, and forwards towards peers known only through another node,
//! * [`Node`]: peers, abilities ("every node knows what the others can do"), services and calls,
//! * [`RouterTunnel`]: a request a node cannot serve is served by a peer that can.
//!
//! The current peers can be viewed from outside the program in three ways: the json file
//! `node.peers-file`, `GET /node/api/peers` (admin tag, loopback by default) and `tunic peers`.

mod dashboard;
mod feature;
mod identity;
mod mesh;
pub mod payload;
mod secure;
mod transport;
mod tunnel;

pub use dashboard::{api as dashboard_api, node_of, ui as dashboard_ui};
pub use feature::NodeFeature;
pub use identity::{Identity, NodeId};
pub use mesh::{FileHandler, Node, NodeConfig, PeerInfo, RouterHandler, Service};
pub use payload::{Call, FileTransfer, Hello, PAYLOAD_VERSION, PeerEntry, Payload, RouterRequest, RouterResponse, Welcome};
pub use secure::Secure;
pub use transport::Transport;
pub use tunnel::{RouterTunnel, attach_router, route_abilities};

use std::sync::Arc;
use utils::Context;

/// `ctx.node()` for features: the running node, if the node feature is on.
pub trait ContextNode {
    fn node(&self) -> Option<Arc<Node>>;
}

impl ContextNode for Context {
    fn node(&self) -> Option<Arc<Node>> {
        self.get::<Arc<Node>>()
    }
}
