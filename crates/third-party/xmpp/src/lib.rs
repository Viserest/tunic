//! # XMPP
//!
//! A compatible XMPP *subset* in front of `messaging`. Real clients can connect to the c2s port,
//! log in with their tunic account and chat in tunic's groups.
//!
//! Supported (RFC 6120 subset): stream open and restart, SASL `PLAIN` against `user`, resource
//! binding, session, XMPP ping (XEP-0199), presence (accepted, not distributed), and groupchat
//! `<message type='groupchat'>` to `<group>@muc.<domain>` where `<group>` is the group name in
//! lower case with non-alphanumerics replaced by `-`. Messages posted in a group (from any tunic
//! interface) are delivered to the online members' resources, sender included.
//!
//! **Not implemented:** TLS / STARTTLS (bind it to localhost or put a TLS terminator in front, and
//! note PLAIN sends the password in the clear), one-to-one chat and rosters, s2s federation, MUC
//! rooms protocol (join/presence/disco), message archive, SCRAM.
//!
//! UI `/xmpp`, API `/xmpp/...` (status, online resources).

mod feature;
mod server;
pub mod xml;

pub use feature::{XmppAddr, XmppFeature};
pub use server::XmppServer;
