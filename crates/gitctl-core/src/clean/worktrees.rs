//! The linked worktrees of a clone, which stop working without it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::root::resolve;

/// A linked worktree of a clone.
pub(super) struct Worktree {
    pub(super) folder: PathBuf,
    is_missing: bool,
}

/// `linked worktrees: /work/feature, /work/old (missing)`.
pub(super) fn describe_worktrees(worktrees: &[Worktree]) -> Option<String> {
    let shown: Vec<_> = worktrees
        .iter()
        .map(|worktree| {
            let missing = if worktree.is_missing {
                " (missing)"
            } else {
                ""
            };
            format!("{}{missing}", worktree.folder.display())
        })
        .collect();
    (!shown.is_empty()).then(|| format!("linked worktrees: {}", shown.join(", ")))
}

/// The linked worktrees of the clone in `folder`, also those that are missing. Read
/// without git, so that a damaged clone does not hide them.
pub(super) fn linked_worktrees(folder: &Path) -> io::Result<Vec<Worktree>> {
    let entries = match fs::read_dir(folder.join(".git/worktrees")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut worktrees = Vec::new();
    for entry in entries {
        let data = entry?.path();
        // It has the path of the `.git` file of the worktree, which can be relative.
        let folder = fs::read_to_string(data.join("gitdir"))
            .ok()
            .and_then(|path| Some(data.join(path.trim_end()).parent()?.to_path_buf()))
            .unwrap_or(data);
        worktrees.push(Worktree {
            is_missing: !folder.join(".git").is_file(),
            folder: resolve(&folder).unwrap_or(folder),
        });
    }
    worktrees.sort_by(|a, b| a.folder.cmp(&b.folder));
    Ok(worktrees)
}
