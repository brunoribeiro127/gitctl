//! Core library of gitctl. It is internal: its API can change in any release.
//!
//! Holds everything that is not command-line specific: configuration, sources,
//! git operations and the sync engine. It never writes to stdout or stderr;
//! it returns data that the `gitctl` binary renders.

pub mod auth;
pub mod clean;
pub mod config;
pub mod discover;
pub mod doctor;
pub mod duration;
mod editor;
pub mod exec;
mod git;
pub mod glob;
mod host_projects;
pub mod list;
mod operation;
mod parallel;
pub mod process;
pub mod progress;
mod provider;
pub mod prune;
mod remote_url;
mod repo_path;
pub mod root;
pub mod source;
pub mod status;
pub mod sync;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod warning;
