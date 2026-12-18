// Terminals and JSON envelopes stay out of this crate: gig-cli and gig-tui
// own them and call the same services here, so the SQLite schema, the
// package safety rules, the uploaders and every state transition have one
// home.

pub mod clock;
pub mod config;
pub mod context;
pub mod db;
pub mod delivery;
pub mod error;
pub mod input;
pub mod models;
pub mod money;
pub mod package;
pub mod repo;
pub mod secrets;
pub mod services;
pub mod templates;

pub use error::{Error, Field, Result};
