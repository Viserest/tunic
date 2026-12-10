//! # VNC / noVNC
//!
//! View a Linux desktop of a node in the browser.
//!
//! * If the node has a VNC server (`x11vnc`, `Xvnc` / `vncserver`) the feature can start it for the
//!   current display and bridge it to the browser: [`ws::WsProxy`] speaks WebSocket (RFC 6455) on the
//!   browser side and plain TCP towards the VNC server, which is what noVNC needs. The noVNC
//!   *client* (HTML/JS) is not bundled: point `vnc.novnc-url` at a copy and the dashboard links to it
//!   with the proxy as its `host`/`port`.
//! * A node without a desktop package can run a desktop in a container instead, through the
//!   `containers` feature ([`Desktop::Container`]). That needs docker; without it the dashboard says
//!   so and nothing is started.
//!
//! UI `/vnc`, API `/vnc/...` (administrators only).

mod feature;
pub mod ws;

pub use feature::{Desktop, VncFeature, VncState, probe};
