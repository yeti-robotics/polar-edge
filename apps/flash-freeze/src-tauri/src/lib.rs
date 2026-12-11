//! Flash Freeze: pull robot logs off the roboRIO or Systemcore, keep them in
//! the team's shared Drive, and find them fast.
//!
//! The Rust core holds the logic; the React UI is thin and reads the local
//! catalog, so it never waits on the network.

pub mod app;
pub mod download;
pub mod drive;
pub mod error;
pub mod index;
pub mod logmeta;
pub mod queue;
pub mod robot;
pub mod robotmap;
pub mod sources;
pub mod sync;
pub mod wpilog;

pub use app::run;
