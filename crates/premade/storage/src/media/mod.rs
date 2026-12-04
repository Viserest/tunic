//! # Media
//!
//! A *media library* is a directory. Everything inside it is movies, shows or music (or photos);
//! nothing is copied or imported, the directory is the source of truth and is scanned on demand.
//!
//! * [`Library`] (name, directory, kind) is stored in a database scope; only administrators add them.
//! * [`Media::items`] lists what is inside, with a group (show / artist / folder) and subgroup
//!   (season / album) taken from the directory layout.
//! * [`router`] serves a dark, poster-row interface (`/media`), a JSON API under `/media/api`, byte-range
//!   streaming (`/media/stream/:id`) and a **subset** of the Jellyfin API (see [`jellyfin`]).
//!
//! Item ids are derived from the library id and the relative path, so they stay stable across scans.
//! Clients never send paths: a path is only ever looked up from an id found by the scanner, and the
//! scanner does not follow symlinks.

pub mod jellyfin;
mod library;
mod web;

pub use library::{Item, ItemKind, Library, LibraryKind, Media, MediaError, scan};
pub use web::router;
