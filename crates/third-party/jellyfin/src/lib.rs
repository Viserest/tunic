//! # Jellyfin
//!
//! A compatible **subset** of the Jellyfin HTTP API on top of the `media` crate, so Jellyfin clients
//! can sign in, list libraries and items and play files directly. The protocol routes are the API
//! component (tag `jellyfin/apis`); the UI component is a status and configuration dashboard.
//!
//! * API (mounted at the root of the server, as Jellyfin clients expect): see [`protocol`].
//! * UI `/jellyfin`: server name, number of libraries and how to point a client at this node.
//! * Config API `GET|POST /jellyfin/api/config` (administrators): the server name, kept in the database.

mod feature;
pub mod protocol;

pub use feature::{JellyfinConfig, JellyfinFeature};
pub use protocol::{ServerName, routes, routes_named};
