//! The linked worktrees of a repo that is moved. Git keeps their paths in the repo, and
//! the path of the repo in each of them, so both sides have to be updated.

use std::path::{Path, PathBuf};

use super::Outcome;
use super::repo::{RepoDoctor, Step, conclude, not_moved};
use crate::discover::LocalRepo;
use crate::host_projects::NewName;
use crate::repo_path::without_group;

impl RepoDoctor<'_> {
    /// The linked worktrees of `repo`, where they will be once it is at `folder`. None can
    /// be missing: it would not find the repo any more when it comes back.
    pub(super) fn worktrees_after_move(
        &self,
        repo: &LocalRepo,
        folder: &Path,
    ) -> Step<Vec<PathBuf>> {
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let repo_folder = real(&repo.path);
        self.linked_worktrees(repo)?
            .into_iter()
            .map(|worktree| {
                if !is_worktree(&worktree) {
                    return Err(not_moved(&format!(
                        "its worktree {} is missing. If you deleted it, run `git worktree prune` in the repo. If you moved it, run `git worktree repair <new path>` there",
                        worktree.display()
                    )));
                }
                Ok(match real(&worktree).strip_prefix(&repo_folder) {
                    Ok(inside) => folder.join(inside),
                    Err(_) => worktree,
                })
            })
            .collect()
    }

    /// The linked worktrees that do not find `repo`, which is at its path. They are left
    /// like that when a repair stops after moving it.
    pub(super) fn broken_worktrees(
        &self,
        repo: &LocalRepo,
        renamed: Option<&NewName>,
    ) -> Step<Vec<PathBuf>> {
        let old_path = renamed.and_then(|name| match self.group {
            Some(group) => without_group(&name.old, group),
            None => Some(name.old.as_str()),
        });
        let mut broken = Vec::new();
        for listed in self.linked_worktrees(repo)? {
            let worktree = if is_worktree(&listed) {
                listed
            } else {
                // One inside the repo was moved with it.
                let inside = old_path.and_then(|old| self.path_inside(old, &listed));
                match inside.map(|inside| repo.path.join(inside)) {
                    Some(moved) if is_worktree(&moved) => moved,
                    _ => continue,
                }
            };
            if !self.finds_its_repo(&worktree)? {
                broken.push(worktree);
            }
        }
        Ok(broken)
    }

    /// The part of `path` below the folder `old` of the root, which is in lowercase.
    fn path_inside(&self, old: &str, path: &Path) -> Option<PathBuf> {
        // git can write the path of the root in another way, e.g. without symbolic links.
        let root = self.root.canonicalize().ok()?;
        let is_root = |folder: &&Path| folder.canonicalize().is_ok_and(|real| real == root);
        let start = path.ancestors().find(is_root)?;
        let mut parts = path.strip_prefix(start).ok()?.components();
        for expected in old.split('/') {
            let part = parts.next()?.as_os_str().to_str()?;
            if !part.eq_ignore_ascii_case(expected) {
                return None;
            }
        }
        Some(parts.as_path().to_path_buf())
    }

    /// The folders of the linked worktrees, as git has them on its list.
    fn linked_worktrees(&self, repo: &LocalRepo) -> Step<Vec<PathBuf>> {
        let list = self.run_checked(&repo.path, &["worktree", "list", "--porcelain"])?;
        // The first one is the repo itself.
        Ok(list
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .skip(1)
            .map(PathBuf::from)
            .collect())
    }

    fn finds_its_repo(&self, worktree: &Path) -> Step<bool> {
        Ok(self.run(worktree, &["rev-parse", "--git-dir"])?.success)
    }

    /// Makes the linked worktrees find the repo in `folder`, and the repo find them.
    pub(super) fn reconnect(&self, folder: &Path, worktrees: &[PathBuf]) -> Step<()> {
        let paths: Vec<_> = worktrees
            .iter()
            .map(|path| path.to_string_lossy())
            .collect();
        let mut args = vec!["worktree", "repair"];
        args.extend(paths.iter().map(AsRef::as_ref));
        self.run_checked(folder, &args)?;
        for worktree in worktrees {
            if !self.finds_its_repo(worktree)? {
                return Err(conclude(
                    Outcome::ErrorGit,
                    format!("git could not reconnect {}", worktree.display()),
                ));
            }
        }
        Ok(())
    }
}

/// Whether there is a linked worktree in `folder`.
fn is_worktree(folder: &Path) -> bool {
    folder.join(".git").is_file()
}
