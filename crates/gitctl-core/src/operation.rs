//! Operations that git leaves unfinished in a repo, such as a rebase that
//! stopped at a conflict.

use std::path::Path;

/// An operation in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Rebase,
    Merge,
    CherryPick,
    Revert,
    Bisect,
}

impl Operation {
    /// The operation in progress in the repo with this `.git` folder, if any.
    pub(crate) fn in_progress(git_dir: &Path) -> Option<Self> {
        [
            ("rebase-merge", Self::Rebase),
            ("rebase-apply", Self::Rebase),
            ("MERGE_HEAD", Self::Merge),
            ("CHERRY_PICK_HEAD", Self::CherryPick),
            ("REVERT_HEAD", Self::Revert),
            ("BISECT_LOG", Self::Bisect),
        ]
        .into_iter()
        .find(|(marker, _)| git_dir.join(marker).exists())
        .map(|(_, operation)| operation)
    }
}
