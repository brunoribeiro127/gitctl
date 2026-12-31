//! Operations that git leaves unfinished in a repo, such as a rebase that
//! stopped at a conflict.

use std::collections::HashSet;
use std::fs;
use std::iter;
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
    /// As a message calls it, e.g. `rebase`.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Rebase => "rebase",
            Self::Merge => "merge",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Bisect => "bisect",
        }
    }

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

/// The branch that a rebase or bisect started from.
pub(crate) fn branch_to_return_to(git_dir: &Path) -> Option<String> {
    [
        "rebase-merge/head-name",
        "rebase-apply/head-name",
        "BISECT_START",
    ]
    .iter()
    .find_map(|file| fs::read_to_string(git_dir.join(file)).ok())
    .map(|name| {
        let name = name.trim();
        name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
    })
}

/// The branches that a rebase or bisect uses, in the repo with this `.git` folder or
/// in one of its linked worktrees. They are not checked out meanwhile.
pub(crate) fn branches_in_use(git_dir: &Path) -> HashSet<String> {
    let worktrees = fs::read_dir(git_dir.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    iter::once(git_dir.to_path_buf())
        .chain(worktrees)
        .flat_map(|dir| {
            // With `--update-refs`, a rebase also moves the branches on its way.
            let moved = fs::read_to_string(dir.join("rebase-merge/update-refs"));
            moved
                .unwrap_or_default()
                .lines()
                .filter_map(|line| line.strip_prefix("refs/heads/"))
                .map(str::to_owned)
                .chain(branch_to_return_to(&dir))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_in_use_are_found_in_every_worktree() {
        let dir = tempfile::tempdir().unwrap();
        for (file, content) in [
            ("rebase-merge/head-name", "refs/heads/top\n"),
            (
                "rebase-merge/update-refs",
                "refs/heads/middle\n12ab\n34cd\nrefs/heads/bottom\n56ef\n78ab\n",
            ),
            ("worktrees/a/BISECT_START", "bisected\n"),
            ("worktrees/b/HEAD", "ref: refs/heads/other\n"),
        ] {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        let expected = ["top", "middle", "bottom", "bisected"].map(str::to_owned);
        assert_eq!(branches_in_use(dir.path()), HashSet::from(expected));
    }
}
