//! Non-GUI core of Glance: platform layer, settings, index, scanner, tags and caches.

pub mod bindings;
pub mod db;
pub mod discover;
pub mod edits;
pub mod error;
pub mod folder;
pub mod library;
pub mod lost;
pub mod natsort;
pub mod paths;
pub mod platform;
pub mod scanner;
pub mod serde_path;
pub mod settings;
pub mod thumbcache;

pub use error::{CoreError, Result};
