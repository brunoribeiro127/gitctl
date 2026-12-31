//! Cloning the projects of the group that are missing (spec 004).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::repo::{Conclusion, conclude, did_not_finish};
use super::{Options, Outcome, RepoReport, Work, select};
use crate::discover::{LocalRepo, UNFINISHED_CLONE};
use crate::git::{Git, git_error_line};
use crate::host_projects::{Comparison, ProjectState, RepoToClone, printable};
use crate::process::RunError;
use crate::repo_path::{Availability, move_into_place};

/// Decides what to do for each repo on disk and each project of the group.
/// `repos` are all the repos in the root, selected or not.
pub(super) fn plan(
    repos: Vec<LocalRepo>,
    mut comparison: Comparison,
    options: &Options,
) -> Vec<Work> {
    let mut work = Vec::new();
    let mut refused = HashSet::new();
    if !options.only_on_disk() {
        for (name, state) in comparison.projects {
            match state {
                ProjectState::Missing(repo) => work.push(Work::Clone(repo)),
                ProjectState::Elsewhere(place) => {
                    let old_name = if place.has_old_name {
                        ", under its old name"
                    } else {
                        ""
                    };
                    work.push(Work::Done(RepoReport {
                        repo: name,
                        outcome: Outcome::SkippedClonedElsewhere,
                        message: format!("already cloned at {}{old_name}", place.path),
                        warnings: Vec::new(),
                    }));
                }
                ProjectState::Refused(reason) => {
                    work.push(Work::Done(RepoReport {
                        repo: printable(&name),
                        outcome: Outcome::ErrorUnsafeRemote,
                        message: format!("not cloned or synced: {reason}"),
                        warnings: Vec::new(),
                    }));
                    refused.insert(name);
                }
                ProjectState::Excluded { .. }
                | ProjectState::OnDisk { .. }
                | ProjectState::Archived => {}
            }
        }
    }
    let on_disk = repos
        .into_iter()
        .filter(|repo| !refused.contains(&repo.relative_path))
        .collect();
    work.extend(select(on_disk, options, |path| {
        comparison.clones.remove(path)?.warning
    }));
    work
}

/// Clones one repo to its path in `root`.
///
/// It is cloned into a folder beside that path and moved there once complete,
/// so a clone that stops half way is never taken for a repo.
pub(super) fn clone(
    git: &dyn Git,
    root: &Path,
    repo: &RepoToClone,
    options: &Options,
) -> Conclusion {
    match repo.path.availability(root) {
        Ok(Availability::Free) => {}
        Ok(Availability::Taken(reason)) => return conclude(Outcome::SkippedPathTaken, reason),
        Ok(Availability::Outside) => {
            return conclude(
                Outcome::ErrorUnsafeRemote,
                "not cloned: its path leads outside the root through a symbolic link",
            );
        }
        Err(error) => return cannot_write(&error),
    }

    let target = root.join(repo.path.as_str());
    let parent = target.parent().unwrap_or(root);
    let (unfinished, name) = match new_folder(parent) {
        Ok(folder) => folder,
        Err(error) => return cannot_write(&error),
    };
    let conclusion = clone_into(git, parent, &name, &repo.url, options)
        .and_then(|message| {
            move_into_place(&unfinished, &target).map_err(|error| cannot_write(&error))?;
            Ok(conclude(Outcome::Cloned, message))
        })
        .unwrap_or_else(|failure| failure);
    if conclusion.outcome != Outcome::Cloned {
        // Best effort: the next sync removes what is left.
        let _ = fs::remove_dir_all(&unfinished);
    }
    conclusion
}

fn cannot_write(error: &io::Error) -> Conclusion {
    conclude(
        Outcome::ErrorClone,
        format!("cannot write to its folder: {error}"),
    )
}

/// Creates a folder in `parent` to clone into, with a name that no other run
/// has used. Returns its path and its name.
fn new_folder(parent: &Path) -> io::Result<(PathBuf, String)> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    fs::create_dir_all(parent)?;
    loop {
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{UNFINISHED_CLONE}{}-{count}", process::id());
        let path = parent.join(&name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok((path, name)),
            // Left by an earlier process that had the same ID.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// Clones `url` into the folder `name` of `parent`, and returns what to say
/// about it.
fn clone_into(
    git: &dyn Git,
    parent: &Path,
    name: &str,
    url: &str,
    options: &Options,
) -> Result<String, Conclusion> {
    // The remote is `origin` whatever `clone.defaultRemoteName` says.
    let args = ["clone", "--quiet", "--origin", "origin", "--", url, name];
    let output = git.run(parent, &args).map_err(|error| {
        let mut failure = did_not_finish(&error, "clone", options.timeout);
        if matches!(error, RunError::Timeout) {
            failure
                .message
                .push_str(": allow more with --timeout, or `timeout` in the config");
        }
        failure
    })?;
    if !output.success {
        return Err(conclude(
            Outcome::ErrorClone,
            git_error_line(&output.stderr),
        ));
    }

    let folder = parent.join(name);
    let read = |args: &[&str]| {
        git.run(&folder, args)
            .ok()
            .filter(|output| output.success)
            .map(|output| output.stdout.trim().to_owned())
    };
    let has_commits = read(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_some();
    Ok(
        match read(&["symbolic-ref", "--short", "--quiet", "HEAD"]) {
            Some(branch) if has_commits => format!("cloned {branch}"),
            _ if has_commits => "cloned".to_owned(),
            _ => "cloned, with no commits to check out".to_owned(),
        },
    )
}
