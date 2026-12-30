//! Cloning the projects of the group that are missing (spec 004).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::repo::{Conclusion, conclude, did_not_finish, git_error_line};
use super::{Options, Outcome, RepoReport, Work, in_parallel};
use crate::discover::{LocalRepo, UNFINISHED_CLONE};
use crate::git::Git;
use crate::process::RunError;
use crate::provider::{Project, ProjectList, Protocol};
use crate::remote_url::{self, RemoteId, Rewrites};
use crate::repo_path::{RepoPath, without_group};
use crate::source::Group;

/// A project of the group that is not on disk, checked and ready to clone.
#[derive(Debug)]
pub(super) struct RepoToClone {
    pub(super) path: RepoPath,
    /// The URL to clone, already checked.
    url: String,
    /// What names the same repo, over any protocol.
    ids: [RemoteId; 2],
}

/// The group, or the whole host without one, as the host listed it.
pub(super) struct ListedSource<'a> {
    pub(super) group: Option<&'a Group>,
    pub(super) listing: ProjectList,
    pub(super) protocol: Protocol,
}

/// Decides what to do for each repo on disk and each project of the group.
/// `repos` are all the repos in the root, selected or not.
pub(super) fn plan(
    git: &dyn Git,
    root: &Path,
    repos: Vec<LocalRepo>,
    listed: ListedSource<'_>,
    options: &Options,
) -> Vec<Work> {
    let rewrites = rewrites(git, root);
    let mut refused = BTreeMap::new();
    let mut missing = BTreeMap::new();
    for project in listed.listing.projects {
        let path = match listed.group {
            Some(group) => without_group(&project.path, group)
                .ok_or_else(|| format!("its path is not in {group}")),
            // Paths keep the group, since two can have a repo of the same name.
            None => Ok(project.path.as_str()),
        };
        // A path outside the group is refused below, under its full name.
        let name = path.as_deref().unwrap_or(&project.path);
        if !options.selects(name) || (project.archived && !options.names(name)) {
            continue;
        }
        let is_on_disk = repos.iter().any(|repo| repo.relative_path == name);
        match path
            .clone()
            .and_then(|path| check(path, &project, listed.protocol, &rewrites))
        {
            Ok(repo) if !is_on_disk => {
                missing.insert(name.to_owned(), repo);
            }
            Ok(_) => {}
            Err(reason) => {
                refused.insert(name.to_owned(), reason);
            }
        }
    }

    let origins = if missing.is_empty() {
        HashMap::new()
    } else {
        origins(git, &repos, options.jobs)
    };
    let mut work: Vec<Work> = repos
        .into_iter()
        .filter(|repo| {
            options.selects(&repo.relative_path) && !refused.contains_key(&repo.relative_path)
        })
        .map(Work::Sync)
        .collect();
    work.extend(missing.into_values().map(|repo| {
        match repo.ids.iter().find_map(|id| origins.get(id)) {
            Some(place) => Work::Done(RepoReport {
                repo: repo.path.to_string(),
                outcome: Outcome::SkippedClonedElsewhere,
                message: format!("already cloned at {place}"),
            }),
            None => Work::Clone(repo),
        }
    }));
    work.extend(refused.into_iter().map(|(name, reason)| {
        Work::Done(RepoReport {
            // It can hold anything, and is shown in a terminal.
            repo: name.replace(char::is_control, "?"),
            outcome: Outcome::ErrorUnsafeRemote,
            message: format!("not cloned or synced: {reason}"),
        })
    }));
    work
}

/// Checks what the host sent for a project (P-11).
fn check(
    path: &str,
    project: &Project,
    protocol: Protocol,
    rewrites: &Rewrites,
) -> Result<RepoToClone, String> {
    let url = match protocol {
        Protocol::Ssh => &project.ssh_url,
        Protocol::Https => &project.https_url,
    };
    let path = RepoPath::new(path)?;
    remote_url::check(url, protocol)?;
    Ok(RepoToClone {
        path,
        url: url.clone(),
        ids: [&project.ssh_url, &project.https_url].map(|url| RemoteId::of(&rewrites.apply(url))),
    })
}

/// The user's `insteadOf` rules. None if they cannot be read: `git` then fails
/// to clone as well, and says why.
fn rewrites(git: &dyn Git, root: &Path) -> Rewrites {
    git.run(root, &Rewrites::COMMAND).map_or_else(
        |_| Rewrites::default(),
        |output| Rewrites::parse(&output.stdout),
    )
}

/// Where each `origin` is cloned. The first path wins if there are several.
fn origins(git: &dyn Git, repos: &[LocalRepo], jobs: usize) -> HashMap<RemoteId, String> {
    let ids = in_parallel(repos, jobs, |repo| {
        // A repo without an `origin` is a clone of nothing.
        git.run(&repo.path, &["remote", "get-url", "origin"])
            .ok()
            .filter(|output| output.success)
            .map(|output| RemoteId::of(output.stdout.trim()))
    });
    let mut origins = HashMap::new();
    for (id, repo) in ids.into_iter().zip(repos) {
        if let Some(id) = id {
            origins
                .entry(id)
                .or_insert_with(|| repo.relative_path.clone());
        }
    }
    origins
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
    match look_at(root, &repo.path) {
        Ok(Place::Free) => {}
        Ok(Place::Taken(reason)) => return conclude(Outcome::SkippedPathTaken, reason),
        Ok(Place::Outside) => {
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

/// What is at the path of a repo that is not on disk.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    /// Nothing, or an empty folder.
    Free,
    /// Something the user has there. The text says what.
    Taken(String),
    /// A symbolic link on the way leads out of the root, or nowhere.
    Outside,
}

fn look_at(root: &Path, path: &RepoPath) -> io::Result<Place> {
    let mut folder = root.to_path_buf();
    let mut shown = String::new();
    let mut parts = path.as_str().split('/').peekable();
    while let Some(part) = parts.next() {
        folder.push(part);
        if !shown.is_empty() {
            shown.push('/');
        }
        shown.push_str(part);

        let metadata = match fs::symlink_metadata(&folder) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Place::Free),
            Err(error) => return Err(error),
        };
        if metadata.is_symlink() {
            let is_inside = folder
                .canonicalize()
                .and_then(|real| Ok(real.starts_with(root.canonicalize()?)))
                .unwrap_or(false);
            if !is_inside {
                return Ok(Place::Outside);
            }
        }
        let is_last = parts.peek().is_none();
        let git = fs::symlink_metadata(folder.join(".git"));
        if !folder.is_dir() {
            return Ok(Place::Taken(format!("{shown} exists and is not a folder")));
        }
        if !is_last {
            if git.is_ok() {
                return Ok(Place::Taken(format!("{shown} is a repo and would hold it")));
            }
        } else if git.is_ok_and(|git| git.is_file()) {
            return Ok(Place::Taken(format!("{shown} is a linked worktree")));
        } else if metadata.is_symlink() || fs::read_dir(&folder)?.next().is_some() {
            return Ok(Place::Taken(format!("{shown} exists and is not a repo")));
        }
    }
    Ok(Place::Free)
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

fn move_into_place(unfinished: &Path, target: &Path) -> io::Result<()> {
    // Only an empty folder can be removed like this. Windows cannot replace it.
    match fs::remove_dir(target) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::rename(unfinished, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(root: &Path, path: &str) -> Place {
        look_at(root, &RepoPath::new(path).unwrap()).unwrap()
    }

    #[test]
    fn only_nothing_or_an_empty_folder_is_free() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("empty")).unwrap();
        fs::create_dir_all(root.path().join("full/inside")).unwrap();
        fs::create_dir_all(root.path().join("repo/.git")).unwrap();
        fs::create_dir_all(root.path().join("worktree")).unwrap();
        fs::write(root.path().join("worktree/.git"), "gitdir: /x\n").unwrap();
        fs::write(root.path().join("file"), "").unwrap();

        for free in ["new", "new/deep", "empty", "empty/new", "full/new"] {
            assert_eq!(look(root.path(), free), Place::Free, "{free}");
        }
        for (path, reason) in [
            ("full", "full exists and is not a repo"),
            ("file", "file exists and is not a folder"),
            ("file/new", "file exists and is not a folder"),
            ("worktree", "worktree is a linked worktree"),
            ("repo/new", "repo is a repo and would hold it"),
            ("worktree/new", "worktree is a repo and would hold it"),
        ] {
            assert_eq!(look(root.path(), path), Place::Taken(reason.to_owned()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_cannot_lead_outside() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("inside")).unwrap();
        symlink(outside.path(), root.path().join("out")).unwrap();
        symlink("/nonexistent/place", root.path().join("nowhere")).unwrap();
        symlink("inside", root.path().join("alias")).unwrap();

        for path in ["out", "out/new", "nowhere", "nowhere/new"] {
            assert_eq!(look(root.path(), path), Place::Outside, "{path}");
        }
        assert_eq!(look(root.path(), "alias/new"), Place::Free);
        assert!(matches!(look(root.path(), "alias"), Place::Taken(_)));
    }
}
