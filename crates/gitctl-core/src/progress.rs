//! Progress of a run over many repos.

use crate::source::Source;

/// Progress of a run, for showing what is going on.
#[derive(Clone, Copy, Debug)]
pub enum Progress<'a> {
    /// The repos of the source are being listed.
    Listing(&'a Source),
    /// The repos to work with were found.
    Found(usize),
    /// Work on a repo started.
    Started(&'a str),
    /// Work on a repo ended.
    Finished(&'a str),
}
