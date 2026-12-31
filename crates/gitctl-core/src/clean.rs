//! Removing clones from disk (spec 012).

mod local_work;
mod removal;
mod repo;
mod unpushed;
mod unseen_edits;
mod worktrees;

use std::backtrace::Backtrace;
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::config::Config;
use crate::discover::{Leftover, LocalRepo, find_repos, remove_leftovers};
use crate::git::{DEFAULT_TIMEOUT, SystemGit};
use crate::glob::RepoFilter;
use crate::host_projects::{Comparison, ListedSource, ProjectState, compare_with_host};
use crate::parallel::{DEFAULT_JOBS, in_parallel};
use crate::progress::Progress;
use crate::provider::ListError;
use crate::repo_path::RepoPath;
use crate::root::{LockError, Root};
use crate::warning::WarningCode;
use repo::{Checker, HostState, Target};

/// How many names or commits one git command gets. Windows allows 32,767 characters.
const PER_COMMAND: usize = 200;

/// Which clones to remove.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selected {
    /// Those at these paths in the root.
    Named {
        /// The paths, as `list` shows them.
        repos: Vec<String>,
        /// Remove those with local work too, and those that could not be checked.
        force: bool,
    },
    /// Those that are archived or gone from the host.
    Unused,
}

/// The single result of cleaning one clone. Codes are part of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// It is no longer on disk.
    Removed,
    /// It would be removed.
    WouldRemove,
    /// Kept: it has linked worktrees.
    SkippedWorktrees,
    /// Kept: it has work that is nowhere else.
    SkippedLocalWork,
    /// Kept: the host gave no answer about it.
    SkippedNotChecked,
    /// It could not be removed, or not completely.
    ErrorRemove,
    /// Kept: a git operation ran longer than the timeout.
    ErrorTimeout,
    /// Kept: git failed.
    ErrorGit,
}

impl Outcome {
    /// The stable code shown to users and scripts, e.g. `would-remove`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Removed => "removed",
            Self::WouldRemove => "would-remove",
            Self::SkippedWorktrees => "skipped:worktrees",
            Self::SkippedLocalWork => "skipped:local-work",
            Self::SkippedNotChecked => "skipped:not-checked",
            Self::ErrorRemove => "error:remove",
            Self::ErrorTimeout => "error:timeout",
            Self::ErrorGit => "error:git",
        }
    }

    /// Whether this outcome is a failure, which makes the run fail.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(
            self,
            Self::ErrorRemove | Self::ErrorTimeout | Self::ErrorGit
        )
    }
}

/// The result of cleaning one clone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanReport {
    /// Its path in the root.
    pub repo: String,
    /// What happened, or would happen.
    pub outcome: Outcome,
    /// What was found in it, and what to do. Can be empty.
    pub message: String,
}

/// What a clean would do. Nothing is removed until [`Self::remove`].
#[derive(Debug)]
pub struct CleanPlan<'a> {
    root: &'a Root,
    force: bool,
    targets: Vec<Target>,
    reports: Vec<CleanReport>,
}

/// The result of removing clones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cleaned {
    /// One per clone of the plan, in the same order.
    pub repos: Vec<CleanReport>,
    /// What earlier runs left behind and could not be deleted now either.
    pub leftovers: Vec<Leftover>,
}

/// Checks the selected clones of `root`, which has `config`. Removes nothing.
/// `on_progress` is called from several threads.
///
/// # Errors
///
/// Returns an error if the root cannot be read, a name is not one of its clones, or the
/// host cannot tell which clones are unused.
pub fn plan<'a>(
    root: &'a Root,
    config: &Config,
    selected: &Selected,
    on_progress: &(dyn Fn(Progress<'_>) + Sync),
) -> Result<CleanPlan<'a>, CleanError> {
    let start = root.path();
    let mut repos = find_repos(start)
        .map_err(|error| Cause::Folder(start.to_path_buf(), error))?
        .repos;
    // The root itself is not one of its clones, even if someone made it a repo.
    repos.retain(|repo| repo.relative_path != ".");

    let git = SystemGit::new(DEFAULT_TIMEOUT);
    let (targets, force) = match selected {
        Selected::Named {
            repos: names,
            force,
        } => {
            let repos = repos_named(root, repos, names)?;
            on_progress(Progress::Listing(&config.source));
            // Without the list, what each clone has is still checked with its origin.
            let comparison = ListedSource::ask(&config.source).ok().map(|listed| {
                // All of them, whatever the config selects.
                let filter = RepoFilter::default();
                compare_with_host(&git, start, &repos, &listed, &filter, DEFAULT_JOBS)
            });
            let targets = named_targets(repos, comparison.as_ref(), config);
            (targets, *force)
        }
        Selected::Unused => {
            repos.retain(|repo| config.selection.selects(&repo.relative_path));
            on_progress(Progress::Listing(&config.source));
            let listed = ListedSource::ask(&config.source).map_err(Cause::List)?;
            let filter = RepoFilter {
                in_root: config.selection.clone(),
                ..RepoFilter::default()
            };
            let comparison = compare_with_host(&git, start, &repos, &listed, &filter, DEFAULT_JOBS);
            (unused_targets(repos, comparison), false)
        }
    };
    let checker = Checker { git: &git, force };
    on_progress(Progress::Found(targets.len()));
    let reports = in_parallel(&targets, DEFAULT_JOBS, |target| {
        on_progress(Progress::Started(&target.repo.relative_path));
        let report = checker.check(target);
        on_progress(Progress::Finished(&target.repo.relative_path));
        report
    });
    Ok(CleanPlan {
        root,
        force,
        targets,
        reports,
    })
}

impl CleanPlan<'_> {
    /// What would happen to each clone, sorted by path.
    #[must_use]
    pub fn reports(&self) -> &[CleanReport] {
        &self.reports
    }

    /// How many clones would be removed.
    #[must_use]
    pub fn removable(&self) -> usize {
        self.reports
            .iter()
            .filter(|report| report.outcome == Outcome::WouldRemove)
            .count()
    }

    /// Removes the clones that can be, after checking each of them again. `on_progress`
    /// is called from several threads.
    ///
    /// # Errors
    ///
    /// Returns an error if another command is changing the root or it cannot be read.
    /// Nothing is removed then.
    pub fn remove(
        self,
        on_progress: &(dyn Fn(Progress<'_>) + Sync),
    ) -> Result<Cleaned, CleanError> {
        // Held until the end of the run.
        let _lock = self.root.lock().map_err(Cause::Lock)?;
        let start = self.root.path();
        let found = find_repos(start).map_err(|error| Cause::Folder(start.to_path_buf(), error))?;
        let leftovers = remove_leftovers(found.leftovers);

        let git = SystemGit::new(DEFAULT_TIMEOUT);
        let checker = Checker {
            git: &git,
            force: self.force,
        };
        on_progress(Progress::Found(self.removable()));
        let work: Vec<_> = self.targets.iter().zip(&self.reports).collect();
        let repos = in_parallel(&work, DEFAULT_JOBS, |(target, report)| {
            if report.outcome != Outcome::WouldRemove {
                return (*report).clone();
            }
            on_progress(Progress::Started(&report.repo));
            // Time passed since the first look, and others can work in the clone.
            let report = match checker.check(target) {
                report if report.outcome == Outcome::WouldRemove => {
                    removal::remove(start, target, report)
                }
                kept => kept,
            };
            on_progress(Progress::Finished(&report.repo));
            report
        });
        Ok(Cleaned { repos, leftovers })
    }
}

/// The ones of `repos` that have these names. All names have to be clones.
fn repos_named(
    root: &Root,
    mut repos: Vec<LocalRepo>,
    names: &[String],
) -> Result<Vec<LocalRepo>, CleanError> {
    let names: BTreeSet<_> = names
        .iter()
        .map(|name| {
            // Completion in a shell ends the name of a folder with a separator.
            let name = name.trim_end_matches(std::path::is_separator);
            if cfg!(windows) {
                name.replace('\\', "/")
            } else {
                name.to_owned()
            }
        })
        .collect();
    let wrong: Vec<_> = names
        .iter()
        .filter(|name| repos.iter().all(|repo| repo.relative_path != **name))
        .map(|name| WrongName {
            is_worktree: is_worktree(root, name),
            name: name.clone(),
        })
        .collect();
    if !wrong.is_empty() {
        return Err(Cause::NotClones(root.path().to_path_buf(), wrong).into());
    }
    repos.retain(|repo| names.contains(&repo.relative_path));
    Ok(repos)
}

/// Whether there is a linked worktree at the path `name` of the root.
fn is_worktree(root: &Root, name: &str) -> bool {
    RepoPath::new(name).is_ok_and(|path| {
        fs::symlink_metadata(root.path().join(path.as_str()).join(".git"))
            .is_ok_and(|git| git.is_file())
    })
}

/// `comparison` is `None` if the host could not be asked.
fn named_targets(
    repos: Vec<LocalRepo>,
    comparison: Option<&Comparison>,
    config: &Config,
) -> Vec<Target> {
    repos
        .into_iter()
        .map(|repo| {
            let path = &repo.relative_path;
            let is_gone = comparison
                .and_then(|comparison| comparison.clones.get(path)?.warning.as_ref())
                .is_some_and(|warning| warning.code == WarningCode::Gone);
            Target {
                host_state: if is_gone {
                    HostState::Gone
                } else {
                    HostState::NotKnown
                },
                cloned_again: comparison
                    .and_then(|comparison| cloned_again(path, comparison, config)),
                repo,
            }
        })
        .collect()
}

/// The project that the next sync would clone once the clone at `path` is gone.
fn cloned_again(path: &str, comparison: &Comparison, config: &Config) -> Option<String> {
    let is_cloned = |name: &str, archived: bool| {
        config.selection.selects(name) && (!archived || config.selection.names(name))
    };
    comparison
        .projects
        .iter()
        .find(|(name, state)| match state {
            ProjectState::OnDisk { archived } => *name == path && is_cloned(name, *archived),
            ProjectState::Elsewhere(place) => place.path == path && is_cloned(name, false),
            _ => false,
        })
        .map(|(name, _)| name.clone())
}

fn unused_targets(repos: Vec<LocalRepo>, mut comparison: Comparison) -> Vec<Target> {
    repos
        .into_iter()
        .filter_map(|repo| {
            let warning = comparison.clones.remove(&repo.relative_path)?.warning?;
            let host_state = match warning.code {
                WarningCode::Archived => HostState::Archived,
                WarningCode::Gone => HostState::Gone,
                WarningCode::NotChecked => HostState::NoAnswer(warning.message),
                WarningCode::Renamed | WarningCode::RemoteMismatch | WarningCode::NotListed => {
                    return None;
                }
            };
            Some(Target {
                repo,
                host_state,
                // Sync clones neither archived repos nor those that are gone.
                cloned_again: None,
            })
        })
        .collect()
}

/// Why a clean did not start, or removed nothing.
#[derive(Debug)]
pub struct CleanError {
    // Boxed to keep the error small.
    cause: Box<Cause>,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum Cause {
    Folder(PathBuf, io::Error),
    NotClones(PathBuf, Vec<WrongName>),
    List(ListError),
    Lock(LockError),
}

/// A name that is not a clone of the root.
#[derive(Debug)]
struct WrongName {
    name: String,
    is_worktree: bool,
}

impl From<Cause> for CleanError {
    fn from(cause: Cause) -> Self {
        Self {
            cause: Box::new(cause),
            backtrace: Backtrace::capture(),
        }
    }
}

impl CleanError {
    /// Whether another command is changing the root.
    #[must_use]
    pub fn is_locked(&self) -> bool {
        matches!(*self.cause, Cause::Lock(LockError::Taken(_)))
    }

    /// Whether the group could not be listed.
    #[must_use]
    pub fn is_listing_failure(&self) -> bool {
        matches!(*self.cause, Cause::List(_))
    }

    /// Where the error was created, if backtraces are turned on.
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.backtrace
    }
}

impl fmt::Display for CleanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.cause {
            Cause::Folder(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Cause::NotClones(root, wrong) => {
                for WrongName { name, is_worktree } in wrong {
                    if *is_worktree {
                        write!(
                            f,
                            "`{name}` is a linked worktree, which `git worktree remove` removes. "
                        )?;
                    } else {
                        write!(f, "`{name}` is not a clone in {}. ", root.display())?;
                    }
                }
                write!(f, "Nothing was removed. `gitctl list` shows the names")
            }
            Cause::List(error) => write!(f, "{error}{}", error.advice_for_root()),
            Cause::Lock(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for CleanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &*self.cause {
            Cause::Folder(_, error) => Some(error),
            Cause::NotClones(..) => None,
            // Their message is already this error's message.
            Cause::List(error) => std::error::Error::source(error),
            Cause::Lock(error) => std::error::Error::source(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    #[test]
    fn errors_say_what_went_wrong() {
        let not_readable = io::Error::from(io::ErrorKind::PermissionDenied);
        let error = CleanError::from(Cause::Folder(PathBuf::from("root"), not_readable));
        assert!(
            error.to_string().starts_with("cannot read root: "),
            "{error}"
        );
        assert!(error.source().is_some());
        assert!(!error.is_locked() && !error.is_listing_failure());

        let names = vec![WrongName {
            name: "typo".to_owned(),
            is_worktree: false,
        }];
        let error = CleanError::from(Cause::NotClones(PathBuf::from("root"), names));
        let message =
            "`typo` is not a clone in root. Nothing was removed. `gitctl list` shows the names";
        assert_eq!(error.to_string(), message);
        assert!(error.source().is_none());
    }

    #[test]
    fn a_locked_root_can_be_told_from_other_errors() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join(".gitctl")).unwrap();
        fs::write(folder.path().join(".gitctl/config.toml"), "").unwrap();
        let root = Root::find(folder.path()).unwrap().unwrap();
        let _lock = root.lock().unwrap();
        let plan = CleanPlan {
            root: &root,
            force: false,
            targets: Vec::new(),
            reports: Vec::new(),
        };
        let error = plan.remove(&|_| ()).unwrap_err();
        assert!(error.is_locked(), "{error}");
        assert!(!error.is_listing_failure());
    }
}
