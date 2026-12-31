//! The tests of the `gitctl` binary, with a module per command.
//!
//! They are one program: cargo runs test programs one after the other, and only the
//! tests inside one at the same time.

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions also fail the test on a broken setup"
)]

mod auth;
mod clean;
mod cli;
mod common;
mod config;
mod doctor;
mod exec;
mod init;
mod list;
mod prune;
mod sandbox;
mod status;
mod sync;
mod terminal;
