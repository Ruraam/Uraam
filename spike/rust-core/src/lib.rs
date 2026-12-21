//! URAAM Rust-core spike.
//!
//! A pure, offline policy core for URAAM: package grammars, UAD-NG risk
//! levels, the safety whitelist, preview/apply classification, inventory and
//! selection parsing, profile loading, and the offline profile validator.
//!
//! Nothing here talks to a device, a shell, or the network. The Bash engine
//! remains the reference oracle; the differential harness under
//! `differential/` compares this crate against it and against the Python
//! validator.

#![forbid(unsafe_code)]

pub mod catalogue;
pub mod inventory;
pub mod package;
pub mod policy;
pub mod profile;
pub mod profile_loader;
pub mod protection;
pub mod risk;
pub mod selection;
