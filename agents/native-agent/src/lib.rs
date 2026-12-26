//! ZQL Tier 2 standalone native database driver agent library.
//!
//! Completely isolated from the root ZQL workspace (`Cargo.toml` defines its own `[workspace]`).

pub mod cli;
pub mod dm_backend;
pub mod h2_backend;
pub mod i18n;
pub mod oracle_backend;
pub mod protocol;
pub mod server;
pub mod sql_util;
pub mod tns;
pub mod url;
