//! # Database
//!
//! Storage built from Rust structs. Derive [`Record`] on a struct and keep it in a [`Table`].
//!
//! ```
//! use database::{Database, Record, Table, Uuid};
//!
//! #[derive(Clone, Debug, PartialEq, Record)]
//! struct Song { id: Uuid, title: String, #[record(default)] plays: u64 }
//!
//! let db = Database::memory().scope("music").unwrap();   // a scope is always required
//! let songs: Table<Song> = Table::new(db).unwrap();
//! let s = Song { id: Uuid::new_v4(), title: "Suffocate".into(), plays: 0 };
//! songs.insert(&s).unwrap();
//! songs.update(&s.id, |s| s.plays += 1).unwrap();
//! assert_eq!(songs.get(&s.id).unwrap().unwrap().plays, 1);
//! ```
//!
//! ## Where data lives
//! A [`Backend`] stores JSON documents addressed by `scope / collection / id`.
//! * [`LocalBackend`]: in memory, or in a directory on the filesystem (append-only log per
//!   collection, compacted on open)
//! * [`RemoteBackend`]: another process's database, over TCP, spoken to a [`DbServer`]
//! * [`RoutedBackend`]: sends different scopes to different backends (multiple databases)
//!
//! ## Scopes
//! Every access goes through a [`Database`] that has a [`Scope`]: a `/`-separated name such as
//! `user`, `drive` or `myapp/uploads`. Code holding a scoped handle can only reach that scope and
//! its children, and a [`DbServer`] can restrict each access token to one scope.
//!
//! ## Wire protocol
//! `[u8 frame type][u32 big-endian length][json payload]`, frame types
//! `0 Request`, `1 Response`, `2 Sync`, `3 Hello`.

extern crate self as database;

mod backend;
mod backup;
mod crud;
mod distribute;
mod error;
mod feature;
mod field;
mod record;
mod remote;
mod scope;
mod server;
mod table;
mod wire;

pub use backup::{backup_json, restore_json};
pub use feature::{ContextDb, DatabaseFeature, DbRuntime, DbServerAddr, DbStats};
pub use backend::{Backend, Entry, LocalBackend, RoutedBackend, replicate};
pub use crud::{CrudOptions, crud};
pub use distribute::{CachedBackend, CallBackend, MirrorBackend, ShardedBackend, serve_call};
pub use error::DbError;
pub use field::FieldValue;
pub use proc_macros::Record;
pub use record::Record;
pub use remote::RemoteBackend;
pub use scope::{Database, Scope};
pub use server::{DbServer, Tokens};
pub use table::Table;
pub use utils::{Uuid, Value};

/// Helpers the `#[derive(Record)]` expansion calls. Not part of the public API.
#[doc(hidden)]
pub mod derive_support {
    use crate::{FieldValue, Value};

    /// `#[tunic_event(on_c(|current| value))]`: the hook receives the document's current value
    /// of the field (`Null` when absent) and returns the new one.
    pub fn event<R: FieldValue>(current: Value, f: impl FnOnce(Value) -> R) -> Value {
        f(current).to_value()
    }

    /// `#[tunic_version(v2:u(|old: OldType| Ok(new)))]`: convert a stored value to the new type.
    pub fn convert<A: FieldValue, B: FieldValue>(
        old: &Value,
        f: impl FnOnce(A) -> Result<B, String>,
    ) -> Result<Value, String> {
        let a = A::from_value(old).map_err(|e| format!("old value: {e}"))?;
        Ok(f(a)?.to_value())
    }
}
