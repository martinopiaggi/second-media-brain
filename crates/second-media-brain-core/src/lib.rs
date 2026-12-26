//! The Second Media Brain library on disk: small JSON files in `metadata/`, media in `files/`. See docs/FORMAT.md.

mod atomic;
mod library;
mod model;
mod time;

pub use atomic::write as write_atomic;
pub use library::{Error, Library, Result, is_appledouble, is_valid_id, is_valid_name, to_json};
pub use model::{Board, BoardSpot, BoardView, Folder, Item, Settings, kind_of};
pub use time::Millis;
