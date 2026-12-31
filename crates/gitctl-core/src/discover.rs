//! Finding the repos below a folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::glob::RepoFilter;

/// A repo found below the starting folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalRepo {
    /// Path relative to the starting folder, with `/` separators. `.` for the
    /// starting folder itself.
    pub relative_path: String,
    /// Absolute or caller-relative path to the repo folder.
    pub path: PathBuf,
}

/// The start of the name of a folder that holds a clone before it is moved to its path,
/// or while it is deleted. Such a folder is never a repo.
const TEMPORARY: &str = ".gitctl-clone-";

/// What is below a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The repos, sorted by path.
    pub repos: Vec<LocalRepo>,
    /// Folders left behind by runs that were stopped while they cloned or removed a repo.
    pub leftovers: Vec<PathBuf>,
}

/// A folder that a run left behind and that cannot be deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftover {
    /// Where it is.
    pub path: PathBuf,
    /// Why it cannot be deleted.
    pub reason: String,
}

/// Deletes the [`Found::leftovers`], and returns those that cannot be. The root has to
/// be locked, as other runs use such folders too.
pub(crate) fn remove_leftovers(folders: Vec<PathBuf>) -> Vec<Leftover> {
    folders
        .into_iter()
        .filter_map(|path| {
            let reason = fs::remove_dir_all(&path).err()?.to_string();
            Some(Leftover { path, reason })
        })
        .collect()
}

/// A path in `parent` for a folder that is a leftover if the run stops. Nothing is there,
/// and no other thread gets the same one.
pub(crate) fn unused_leftover_path(parent: &Path) -> PathBuf {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("{TEMPORARY}{}-{count}", process::id()));
        // An earlier process can have had the same ID.
        if fs::symlink_metadata(&path).is_err() {
            return path;
        }
    }
}

/// Finds the repos at or below `start` that `filter` selects, sorted by path.
pub(crate) fn find_selected(start: &Path, filter: &RepoFilter) -> io::Result<Vec<LocalRepo>> {
    let mut repos = find_repos(start)?.repos;
    repos.retain(|repo| filter.selects(&repo.relative_path));
    Ok(repos)
}

/// Finds every repo at or below `start`.
///
/// A repo is a folder whose `.git` is a directory, so linked worktrees (whose
/// `.git` is a file) are not repos. The search does not look inside a repo or
/// follow symbolic links. Folders that cannot be read are skipped.
///
/// # Errors
///
/// Returns an error if `start` itself cannot be read.
pub fn find_repos(start: &Path) -> io::Result<Found> {
    let mut found = Found::default();
    if is_repo(start) {
        found.repos.push(LocalRepo {
            relative_path: ".".to_owned(),
            path: start.to_path_buf(),
        });
        return Ok(found);
    }

    fs::read_dir(start)?;
    let mut pending = vec![start.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if !is_folder || entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with(TEMPORARY) {
                found.leftovers.push(path);
            } else if is_repo(&path) {
                found.repos.push(LocalRepo {
                    relative_path: relative_path(start, &path),
                    path,
                });
            } else {
                pending.push(path);
            }
        }
    }

    found
        .repos
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(found)
}

fn is_repo(folder: &Path) -> bool {
    fs::symlink_metadata(folder.join(".git")).is_ok_and(|metadata| metadata.is_dir())
}

fn relative_path(start: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(start).unwrap_or(path);
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates `relative` below `root`, as a repo when `repo` is true.
    fn folder(root: &Path, relative: &str, repo: bool) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(if repo {
            path.join(".git")
        } else {
            path.clone()
        })
        .unwrap();
        path
    }

    fn names(start: &Path) -> Vec<String> {
        find_repos(start)
            .unwrap()
            .repos
            .into_iter()
            .map(|repo| repo.relative_path)
            .collect()
    }

    #[test]
    fn finds_repos_at_any_depth_sorted_by_name() {
        let root = tempfile::tempdir().unwrap();
        folder(root.path(), "web", true);
        folder(root.path(), "platform/api", true);
        folder(root.path(), "platform/deep/billing", true);
        folder(root.path(), "empty/folder", false);
        assert_eq!(
            names(root.path()),
            ["platform/api", "platform/deep/billing", "web"]
        );
    }

    #[test]
    fn does_not_look_inside_a_repo() {
        let root = tempfile::tempdir().unwrap();
        let api = folder(root.path(), "api", true);
        folder(&api, "vendor/lib", true);
        assert_eq!(names(root.path()), ["api"]);
    }

    #[test]
    fn a_start_folder_that_is_a_repo_is_the_only_repo() {
        let root = tempfile::tempdir().unwrap();
        let api = folder(root.path(), "api", true);
        folder(&api, "nested", true);
        let found = find_repos(&api).unwrap();
        assert_eq!(
            found.repos,
            [LocalRepo {
                relative_path: ".".to_owned(),
                path: api
            }]
        );
    }

    #[test]
    fn a_git_file_is_not_a_repo() {
        // Linked worktrees and submodules have a `.git` file pointing elsewhere.
        let root = tempfile::tempdir().unwrap();
        let worktree = folder(root.path(), "worktree", false);
        fs::write(worktree.join(".git"), "gitdir: /elsewhere\n").unwrap();
        assert_eq!(names(root.path()), Vec::<String>::new());
    }

    #[test]
    fn a_leftover_is_not_a_repo() {
        let root = tempfile::tempdir().unwrap();
        folder(root.path(), "platform/api", true);
        let left = folder(root.path(), "platform/.gitctl-clone-1-0", true);
        let found = find_repos(root.path()).unwrap();
        assert_eq!(names(root.path()), ["platform/api"]);
        assert_eq!(found.leftovers, [left]);
    }

    #[test]
    fn files_are_ignored() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("notes.txt"), "").unwrap();
        assert_eq!(names(root.path()), Vec::<String>::new());
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        folder(outside.path(), "api", true);
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        assert_eq!(names(root.path()), Vec::<String>::new());
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_folders_are_skipped() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        folder(root.path(), "open/api", true);
        let locked = folder(root.path(), "locked", false);
        folder(&locked, "web", true);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let readable = fs::read_dir(&locked).is_ok();
        let found = names(root.path());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        // Permissions do not stop root, so there is nothing to check then.
        if !readable {
            assert_eq!(found, ["open/api"]);
        }
    }

    #[test]
    fn a_missing_start_folder_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        assert!(find_repos(&root.path().join("missing")).is_err());
    }
}
