//! All third-party abstractions: re-exports every crate of the group and lists their features.

pub use containers;
pub use vnc;
pub use ssh;
pub use vpn;
pub use git;
pub use tor_node;
pub use i2p_router;
pub use jellyfin;
pub use xmpp;
pub use signal;
pub use simplex;

use router::Feature;

/// Every feature of the group, in start-friendly order.
pub fn features() -> Vec<Box<dyn Feature>> {
    let mut v: Vec<Box<dyn Feature>> = vec![];
    v.push(Box::new(containers::ContainersFeature));
    v.push(Box::new(vnc::VncFeature));
    v.push(Box::new(ssh::SshFeature));
    v.push(Box::new(vpn::VpnFeature));
    v.push(Box::new(git::GitFeature));
    v.push(Box::new(tor_node::TorFeature));
    v.push(Box::new(i2p_router::I2pFeature));
    v.push(Box::new(jellyfin::JellyfinFeature));
    v.push(Box::new(xmpp::XmppFeature));
    v.push(Box::new(signal::SignalFeature));
    v.push(Box::new(simplex::SimplexFeature));
    v
}
