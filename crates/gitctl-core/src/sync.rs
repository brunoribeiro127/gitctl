//! The sync engine: brings every repo below a folder up to date as far as it
//! safely can (spec 002), and clones what is missing in a root (spec 004).

mod clone;
mod repo;

use std::backtrace::Backtrace;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::discover::{LocalRepo, find_repos};
use crate::git::{DEFAULT_TIMEOUT, Git, SystemGit};
use crate::glob::RepoFilter;
use crate::host_projects::{ListedSource, RepoToClone, compare_with_host};
use crate::parallel::{DEFAULT_JOBS, in_parallel};
use crate::progress::Progress;
use crate::provider::ListError;
use crate::root::Root;
use crate::source::Source;
use crate::warning::Warning;
use repo::{RepoSync, conclude};

/// What a sync run does and how.
#[derive(Clone, Debug)]
pub struct Options {
    /// The repos to work with.
    pub filter: RepoFilter,
    /// In a root, leave out the repos that are not on disk.
    pub no_clone: bool,
    /// Fetch and change nothing else. Nothing is cloned either.
    pub fetch_only: bool,
    /// Never switch a clean repo away from its branch.
    pub no_switch: bool,
    /// What to do with a repo whose local changes are in the way.
    pub when_blocked: WhenBlocked,
    /// How many repos are synced at the same time.
    pub jobs: usize,
    /// How long one git operation may run.
    pub timeout: Duration,
}

impl Options {
    /// Whether to leave out the repos that are not on disk.
    fn only_on_disk(&self) -> bool {
        self.no_clone || self.fetch_only
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            filter: RepoFilter::default(),
            no_clone: false,
            fetch_only: false,
            no_switch: false,
            when_blocked: WhenBlocked::Skip,
            jobs: DEFAULT_JOBS,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// What to do with a repo whose local changes are in the way of updating its
/// default branch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WhenBlocked {
    /// Leave it as it is: `skipped:dirty` or `skipped:diverged`.
    #[default]
    Skip,
    /// Stash edits in the way of a fast-forward, then restore them.
    Autostash,
    /// Stash edits and untracked files, and reset the default branch to the
    /// remote, dropping commits the remote lacks.
    Reset,
}

/// The single result of syncing one repo. Codes are part of the output
/// contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// Cloned, because it was missing.
    Cloned,
    /// Switched from another branch to the default branch.
    Switched,
    /// The default branch was fast-forwarded.
    Updated,
    /// Local state was stashed and the default branch reset to the remote.
    Reset,
    /// Fetched, as asked by `--fetch-only`.
    Fetched,
    /// Nothing to do.
    UpToDate,
    /// The repo has no `origin` remote.
    SkippedNoOrigin,
    /// `origin` names no default branch.
    SkippedNoDefaultBranch,
    /// A rebase is in progress.
    SkippedRebasing,
    /// A merge is in progress.
    SkippedMerging,
    /// A cherry-pick is in progress.
    SkippedCherryPicking,
    /// A revert is in progress.
    SkippedReverting,
    /// A bisect is in progress.
    SkippedBisecting,
    /// The local default branch has commits the remote lacks.
    SkippedDiverged,
    /// The default branch is checked out in another worktree.
    SkippedCheckedOutElsewhere,
    /// Local edits are in the way.
    SkippedDirty,
    /// Not cloned: another folder of the root has it.
    SkippedClonedElsewhere,
    /// Not cloned: something else is at its path.
    SkippedPathTaken,
    /// The host sent a path or URL that is not safe to use.
    ErrorUnsafeRemote,
    /// Cloning failed.
    ErrorClone,
    /// Fetching failed.
    ErrorFetch,
    /// A git operation ran longer than the timeout.
    ErrorTimeout,
    /// git failed unexpectedly.
    ErrorGit,
}

impl Outcome {
    /// The stable code shown to users and scripts, e.g. `skipped:dirty`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Cloned => "cloned",
            Self::Switched => "switched",
            Self::Updated => "updated",
            Self::Reset => "reset",
            Self::Fetched => "fetched",
            Self::UpToDate => "up-to-date",
            Self::SkippedNoOrigin => "skipped:no-origin",
            Self::SkippedNoDefaultBranch => "skipped:no-default-branch",
            Self::SkippedRebasing => "skipped:rebasing",
            Self::SkippedMerging => "skipped:merging",
            Self::SkippedCherryPicking => "skipped:cherry-picking",
            Self::SkippedReverting => "skipped:reverting",
            Self::SkippedBisecting => "skipped:bisecting",
            Self::SkippedDiverged => "skipped:diverged",
            Self::SkippedCheckedOutElsewhere => "skipped:checked-out-elsewhere",
            Self::SkippedDirty => "skipped:dirty",
            Self::SkippedClonedElsewhere => "skipped:cloned-elsewhere",
            Self::SkippedPathTaken => "skipped:path-taken",
            Self::ErrorUnsafeRemote => "error:unsafe-remote",
            Self::ErrorClone => "error:clone",
            Self::ErrorFetch => "error:fetch",
            Self::ErrorTimeout => "error:timeout",
            Self::ErrorGit => "error:git",
        }
    }

    /// Whether this outcome is a failure, which makes the run fail.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(
            self,
            Self::ErrorUnsafeRemote
                | Self::ErrorClone
                | Self::ErrorFetch
                | Self::ErrorTimeout
                | Self::ErrorGit
        )
    }
}

/// The result of syncing one repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoReport {
    /// Path of the repo relative to the starting folder, `.` for the folder
    /// itself.
    pub repo: String,
    /// What happened.
    pub outcome: Outcome,
    /// A human explanation. Empty when there is nothing to say.
    pub message: String,
    /// What else the user should know. Never makes the run fail.
    pub warnings: Vec<Warning>,
}

/// The result of syncing a root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootReport {
    /// One report per repo, sorted by path.
    pub repos: Vec<RepoReport>,
    /// Why the repos were not compared with the host, so that they have no warnings.
    /// Only when nothing was to be cloned: without that, it is an error.
    pub not_compared: Option<String>,
}

/// Syncs every selected repo at or below `start`, a folder outside any root, and
/// returns one report per repo, sorted by path. `on_progress` is called from
/// several threads.
///
/// # Errors
///
/// Returns an error if `start` cannot be read.
pub fn sync(
    start: &Path,
    options: &Options,
    on_progress: &(dyn Fn(Progress<'_>) + Sync),
) -> Result<Vec<RepoReport>, SyncError> {
    let found = find_repos(start).map_err(|error| Cause::Folder(start.to_path_buf(), error))?;
    let work = select(found.repos, options, |_| None);
    let git = SystemGit::new(options.timeout);
    Ok(run(&git, start, &work, options, on_progress))
}

/// Syncs every selected repo in `root`, and clones the projects of `source`
/// that are missing. Warns about those that do not match what the host has.
/// `on_progress` is called from several threads.
///
/// # Errors
///
/// Returns an error if another sync is running in the root, the root cannot be
/// read, or the source cannot be listed and missing projects are to be cloned.
/// Nothing is fetched or cloned then.
pub fn sync_root(
    root: &Root,
    source: &Source,
    options: &Options,
    on_progress: &(dyn Fn(Progress<'_>) + Sync),
) -> Result<RootReport, SyncError> {
    let start = root.path();
    // Held until the end of the run.
    let _lock = root
        .lock()
        .map_err(|error| Cause::Lock(start.to_path_buf(), error))?
        .ok_or_else(|| Cause::Running(start.to_path_buf()))?;

    let found = find_repos(start).map_err(|error| Cause::Folder(start.to_path_buf(), error))?;
    for folder in found.unfinished_clones {
        // Best effort: what cannot be removed now is tried again next time.
        let _ = fs::remove_dir_all(folder);
    }

    let git = SystemGit::new(options.timeout);
    on_progress(Progress::Listing(source));
    let (work, not_compared) = match ListedSource::ask(source) {
        Ok(listed) => {
            let comparison = compare_with_host(
                &git,
                start,
                &found.repos,
                &listed,
                &options.filter,
                options.jobs,
            );
            (clone::plan(found.repos, comparison, options), None)
        }
        Err(error) if options.only_on_disk() => {
            let work = select(found.repos, options, |_| None);
            let reason = format!("{error}{}", error.advice_for_root());
            (work, Some(reason))
        }
        Err(error) => return Err(Cause::List(error).into()),
    };
    Ok(RootReport {
        repos: run(&git, start, &work, options, on_progress),
        not_compared,
    })
}

/// What to do for one repo.
enum Work {
    /// Sync a repo that is on disk, which may have a warning.
    Sync(LocalRepo, Option<Warning>),
    /// Clone a repo that is not.
    Clone(RepoToClone),
    /// Nothing: how it ends is known already.
    Done(RepoReport),
}

impl Work {
    fn repo(&self) -> &str {
        match self {
            Self::Sync(repo, _) => &repo.relative_path,
            Self::Clone(repo) => repo.path.as_str(),
            Self::Done(report) => &report.repo,
        }
    }
}

/// The repos on disk to sync, each with what `warning` returns for its path.
fn select(
    repos: Vec<LocalRepo>,
    options: &Options,
    mut warning: impl FnMut(&str) -> Option<Warning>,
) -> Vec<Work> {
    repos
        .into_iter()
        .filter(|repo| options.filter.selects(&repo.relative_path))
        .map(|repo| {
            let warning = warning(&repo.relative_path);
            Work::Sync(repo, warning)
        })
        .collect()
}

fn run(
    git: &dyn Git,
    start: &Path,
    work: &[Work],
    options: &Options,
    on_progress: &(dyn Fn(Progress<'_>) + Sync),
) -> Vec<RepoReport> {
    on_progress(Progress::Found(work.len()));
    let mut reports = in_parallel(work, options.jobs, |work| {
        on_progress(Progress::Started(work.repo()));
        let (conclusion, warnings) = match work {
            Work::Sync(repo, warning) => {
                let sync = RepoSync {
                    git,
                    dir: &repo.path,
                    options,
                };
                (sync.sync(), warning.iter().cloned().collect())
            }
            Work::Clone(repo) => (clone::clone(git, start, repo, options), Vec::new()),
            Work::Done(report) => (
                conclude(report.outcome, report.message.clone()),
                report.warnings.clone(),
            ),
        };
        let report = RepoReport {
            repo: work.repo().to_owned(),
            outcome: conclusion.outcome,
            message: conclusion.message,
            warnings,
        };
        on_progress(Progress::Finished(&report.repo));
        report
    });
    reports.sort_by(|a, b| a.repo.cmp(&b.repo));
    reports
}

/// Why a sync did not start.
#[derive(Debug)]
pub struct SyncError {
    // Boxed to keep the error small.
    cause: Box<Cause>,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum Cause {
    Folder(PathBuf, io::Error),
    Running(PathBuf),
    Lock(PathBuf, io::Error),
    List(ListError),
}

impl From<Cause> for SyncError {
    fn from(cause: Cause) -> Self {
        Self {
            cause: Box::new(cause),
            backtrace: Backtrace::capture(),
        }
    }
}

impl SyncError {
    /// Whether another sync is running in the root.
    #[must_use]
    pub fn is_already_running(&self) -> bool {
        matches!(*self.cause, Cause::Running(_))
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

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.cause {
            Cause::Folder(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Cause::Running(root) => write!(
                f,
                "a sync is already running in {}. Try again when it is done",
                root.display()
            ),
            Cause::Lock(root, error) => {
                write!(f, "cannot lock {} for a sync: {error}", root.display())
            }
            Cause::List(error) => {
                let advice = error.advice_for_root();
                write!(
                    f,
                    "{error}{advice}. To sync only the repos on disk, use --no-clone"
                )
            }
        }
    }
}

impl std::error::Error for SyncError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &*self.cause {
            Cause::Folder(_, error) | Cause::Lock(_, error) => Some(error),
            // Its message is already part of this error's message.
            Cause::List(error) => std::error::Error::source(error),
            Cause::Running(_) => None,
        }
    }
}
