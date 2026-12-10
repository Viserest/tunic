//! # Tor node
//!
//! Runs the system `tor` program as a supervised child process and gives it a dashboard.
//! Tunic does **not** implement Tor; it writes the `torrc`, starts/stops the process, reads status
//! over Tor's control port and tails its log.
//!
//! * [`TorConfig`] (persisted in the database) -> [`render_torrc`]
//! * [`control::ControlClient`]: the control-port protocol subset (`AUTHENTICATE`, `GETINFO`)
//! * [`supervisor::Supervisor`]: start / stop / log tail of the child, with a clear error when the
//!   binary is missing
//! * UI `/tor`: status, config form, start/stop/restart. API `/tor/api/...` (administrators only).

pub mod config;
pub mod control;
mod feature;
pub mod supervisor;

pub use config::{Mode, TorConfig, render_torrc};
pub use feature::{TorFeature, TorState};
