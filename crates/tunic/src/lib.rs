//! # Tunic
//!
//! One executable, many optional parts, all of them nodes of a distributed mesh.
//!
//! * **Binary**: `apps/node` is `tunic::cli::main_with(tunic::App::standard())`. Command line
//!   options, `tunic.toml` and `TUNIC_*` environment variables decide which features run.
//!   `tunic peers` shows the peers of the node from outside the program.
//! * **Library**: build a tree of [`App`]s. One process runs all of it; scopes keep the apps' data
//!   apart.
//!
//! "Feature" means a switchable part (drive, calendar, hpc.worker, ...), not a cargo feature.
//!
//! ## Function method (the standard API)
//! ```no_run
//! use tunic::{App, Router};
//! App::new("")
//!     .nest(App::new("csigns")
//!         .nest(App::tunic("tunic").user().storage().store()) // $/csigns/tunic
//!         .router(Router::new("index")                          // $/csigns/index
//!             .get("public", "/", || {})
//!             .instead("store/page", "/store", "$/csigns/tunic/store/page")
//!             .get("admin", "/admin", || {})))
//!     .nest(App::tunic("tunic").user().storage().documents()) // $/tunic
//!     .start().unwrap().wait();
//! ```
//!
//! ## Structure method
//! ```no_run
//! use tunic::{App, Features, Opt};
//! App::new("")
//!     .nest(App::tunic_with("tunic", Features {
//!         user: Opt::User { scope: "user" },
//!         storage: Opt::Storage { scope: "storage" },
//!         ..Default::default()
//!     }))
//!     .start().unwrap().wait();
//! ```
//!
//! Settings: defaults < `TUNIC_*` environment < `tunic.toml` < command line; see
//! [`cli::load`]. Apps can be kept from starting with `apps.disabled = ["csigns/tunic"]`.

mod app;
pub mod cli;
mod features;
mod routes;
mod runtime;

pub use app::{App, Running};
pub use features::{CATALOGUE, Features, Opt, all_features};
pub use routes::{Callback, IntoCallback, Reply, Route, Router, cb};
pub use router::component_address;
pub use utils::{Config, Shutdown, Value};

// the parts, re-exported so a library user needs only this crate
pub use database;
pub use element;
pub use node;
pub use tunic_core as core;
pub use tunic_premade as premade;
pub use tunic_premade::{business, education, health, storage, user as users};
pub use tunic_third_party as third_party;
pub use router;
pub use utils;
