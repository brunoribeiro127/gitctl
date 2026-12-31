//! Taking a clone off the disk.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::repo::{Target, sentences};
use super::{CleanReport, Outcome};
use crate::discover::unused_leftover_path;
use crate::repo_path::remove_empty_folders;

/// Removes a clone that was checked. `report` is what the check found.
///
/// It is first moved aside in one step, so that no half of it is ever at its path. What
/// is left aside, if this is stopped, is removed by the next sync or clean.
pub(super) fn remove(root: &Path, target: &Target, report: CleanReport) -> CleanReport {
    let folder = &target.repo.path;
    let failed = |message| CleanReport {
        repo: report.repo.clone(),
        outcome: Outcome::ErrorRemove,
        message,
    };
    let parent = folder.parent().unwrap_or(root);
    let aside = match move_aside(folder, parent) {
        Ok(aside) => aside,
        Err(error) => {
            return failed(format!(
                "cannot remove it, so all of it is still there: {error}"
            ));
        }
    };
    if let Err(error) = fs::remove_dir_all(&aside) {
        return failed(format!(
            "cannot delete all its files: {error}. What is left is in {}, and the next sync or clean tries again",
            aside.display()
        ));
    }
    remove_empty_folders(parent, root);

    let again = target.cloned_again.as_ref().map(|name| {
        let what = if *name == report.repo { "it" } else { name };
        format!("the next sync clones it again, add {what} to exclude to prevent that")
    });
    CleanReport {
        message: sentences([Some(report.message), again]),
        outcome: Outcome::Removed,
        repo: report.repo,
    }
}

/// Moves `folder` to another name in `parent`, where it is, and returns its new path.
fn move_aside(folder: &Path, parent: &Path) -> io::Result<PathBuf> {
    let aside = unused_leftover_path(parent);
    fs::rename(folder, &aside)?;
    Ok(aside)
}
