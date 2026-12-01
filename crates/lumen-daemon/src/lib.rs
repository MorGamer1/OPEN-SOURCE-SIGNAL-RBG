//! OpenLumen daemon: render loop, device backends and the local REST + WebSocket API.
//!
//! Data flow:
//!
//! ```text
//!  API / UI --commands--> engine thread --frames--> hub --latest frame--> backend tasks --> devices
//!                              |  ^                  ^
//!                              |  +---- device list -+
//!                              +--> snapshots / preview frames --> WebSocket clients
//! ```

pub mod api;
pub mod app;
pub mod audio;
pub mod backends;
pub mod config;
pub mod engine;
pub mod guard;
pub mod hub;
pub mod persist;
pub mod pictures;
pub mod preview;
pub mod probe;
pub mod scripts;
