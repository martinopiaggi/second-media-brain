//! The Second Media Brain library on disk: small JSON files in `metadata/`, media in `files/`. See docs/FORMAT.md.

mod atomic;
mod library;
mod model;
mod time;

pub use atomic::{create as create_atomic, write as write_atomic};
pub use library::{Error, Library, Result, is_valid_id, is_valid_name, to_json};
pub use model::{Board, BoardSpot, BoardView, Folder, Item, Settings};
pub use time::Millis;
