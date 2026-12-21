//! URAAM Rust API spike: a read-only JSON API over the typed policy core.
//!
//! There is no transport here. Device answers come from a fixture file, and
//! the crate contains no path to ADB, Shizuku, root, or any external process:
//! no `std::process`, no command execution, no writes.

#![forbid(unsafe_code)]

pub mod api;
pub mod cli;
pub mod contract;
pub mod device;
pub mod fixture;
pub mod limits;
pub mod package_info;
