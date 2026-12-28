//! Core library of gitctl.
//!
//! Holds everything that is not command-line specific: configuration, sources,
//! git operations and the sync engine. It never writes to stdout or stderr;
//! it returns data that the `gitctl` binary renders.

pub mod discover;
mod git;
pub mod glob;
pub mod sync;
