//! URAAM Rust API spike: a read-only JSON API over the typed policy core.
//!
//! There is no real transport here: device answers come from a simulated
//! transport backed by a fixture file, and the crate contains no path to ADB,
//! Shizuku, root, or any external process: no process spawning, no
//! command execution, no writes.

#![forbid(unsafe_code)]

pub mod api;
pub mod apply;
pub mod backup;
pub mod catalogue_source;
pub mod cli;
pub mod contract;
pub mod device;
pub mod fixture;
pub mod limits;
pub mod mutation;
pub mod package_info;
pub mod plan;
pub mod restore;
pub mod reversibility;
pub mod session;
pub mod sha256;
pub mod state;
pub mod transport;
pub mod transport_adb;
