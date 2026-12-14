//! The Second Media Brain library on disk: small JSON files in `metadata/`, media in `files/`. See docs/library-format.md.

mod atomic;
mod library;
mod model;
mod time;

pub use library::{Entry, Error, Library, Result, is_valid_id, to_json};
pub use model::{Board, BoardSpot, BoardView, Folder, Item, Settings};
pub use time::Millis;
