//! Checking the setup of a root and the repos in it, and repairing those that were
//! renamed on the host (spec 011).

mod repo;
mod setup;
mod worktrees;

use std::backtrace::Backtrace;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::discover::find_repos;
use crate::git::{DEFAULT_TIMEOUT, SystemGit};
use crate::glob::{RepoFilter, Selection};
use crate::host_projects::compare_with_host;
use crate::parallel::{DEFAULT_JOBS, in_parallel};
use crate::progress::Progress;
use crate::root::{LockError, Root};
use crate::warning::Warning;
use repo::RepoDoctor;
use setup::Setup;

/// What doctor does.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The repos to work with, among those that the config selects.
    pub selection: Selection,
    /// Repair what can be repaired.
    pub fix: bool,
}

/// What doctor found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoctorReport {
    /// One per [`CheckName`], in that order.
    pub checks: Vec<Check>,
    /// One per selected repo on disk, sorted by path. `None` if they could not be
    /// compared with the host.
    pub repos: Option<Vec<CloneReport>>,
}

/// A part of the setup that gitctl needs, and whether it works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// What was checked.
    pub name: CheckName,
    /// How it ended.
    pub result: CheckResult,
    /// What was found, or what to do.
    pub message: String,
}

/// What is checked. Codes are part of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CheckName {
    /// git runs.
    Git,
    /// The config of the root is valid.
    Config,
    /// The CLI of the host runs.
    Cli,
    /// The CLI can list the repos of the root.
    HostAccess,
    /// git can read one of those repos.
    GitAccess,
}

impl CheckName {
    /// The stable code shown to users and scripts, e.g. `host-access`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Config => "config",
            Self::Cli => "cli",
            Self::HostAccess => "host-access",
            Self::GitAccess => "git-access",
        }
    }
}

/// How a check ended. Codes are part of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CheckResult {
    /// It works.
    Ok,
    /// It was not checked, as something it needs does not work or is not there.
    Skipped,
    /// It does not work.
    Error,
}

impl CheckResult {
    /// The stable code shown to users and scripts, e.g. `ok`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Skipped => "skipped",
            Self::Error => "error",
        }
    }
}

/// How a repo on disk matches the host. Codes are part of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// It did not match, and was repaired.
    Fixed,
    /// It matches.
    Ok,
    /// It does not match, and can be repaired.
    Fixable,
    /// It does not match, and only the user can decide what to do or do it.
    NeedsAttention,
    /// Its folder could not be moved.
    ErrorMove,
    /// A git operation ran longer than the timeout.
    ErrorTimeout,
    /// git failed.
    ErrorGit,
}

impl Outcome {
    /// The stable code shown to users and scripts, e.g. `needs-attention`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Ok => "ok",
            Self::Fixable => "fixable",
            Self::NeedsAttention => "needs-attention",
            Self::ErrorMove => "error:move",
            Self::ErrorTimeout => "error:timeout",
            Self::ErrorGit => "error:git",
        }
    }

    /// Whether this outcome is a failure, which makes the run fail.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(self, Self::ErrorMove | Self::ErrorTimeout | Self::ErrorGit)
    }
}

/// What doctor says about one repo on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneReport {
    /// Its path in the root, before it was moved if it was.
    pub repo: String,
    /// How it matches the host.
    pub outcome: Outcome,
    /// What was done, or what to do. Empty if it matches.
    pub message: String,
    /// What does not match, as in a sync.
    pub warnings: Vec<Warning>,
}

/// Checks the setup of `root`, and compares the repos on disk with the host. With
/// [`Options::fix`], repairs those whose `origin` tells which repo of the root they are.
/// `on_progress` is called from several threads.
///
/// # Errors
///
/// Returns an error if the root cannot be read, or if it is to be repaired while another
/// command is changing it. A setup that does not work is not an error, but in the report.
pub fn doctor(
    root: &Root,
    options: &Options,
    on_progress: &(dyn Fn(Progress<'_>) + Sync),
) -> Result<DoctorReport, DoctorError> {
    // Held until the end of the run.
    let _lock = if options.fix {
        Some(root.lock().map_err(Cause::Lock)?)
    } else {
        None
    };
    let start = root.path();
    let mut repos = find_repos(start)
        .map_err(|error| Cause::Folder(start.to_path_buf(), error))?
        .repos;

    let git = SystemGit::new(DEFAULT_TIMEOUT);
    let mut setup = Setup::new(&git, root);
    let has_git = setup.check_git();
    let config = setup.check_config();
    let listed = config
        .as_ref()
        .and_then(|config| setup.check_host(&config.source, on_progress));
    if has_git && let Some(listed) = &listed {
        setup.check_git_access(listed);
    }
    let checks = setup.finish();

    let (true, Some(config), Some(listed)) = (has_git, &config, &listed) else {
        return Ok(DoctorReport {
            checks,
            repos: None,
        });
    };
    let filter = RepoFilter {
        in_root: config.selection.clone(),
        in_run: options.selection.clone(),
    };
    let comparison = compare_with_host(&git, start, &repos, listed, &filter, DEFAULT_JOBS);
    let setup_works = checks
        .iter()
        .all(|check| check.result != CheckResult::Error);
    let doctor = RepoDoctor {
        git: &git,
        root: start,
        group: config.source.group.as_ref(),
        in_root: &filter.in_root,
        fix: options.fix && setup_works,
        moving: Mutex::new(()),
    };
    repos.retain(|repo| filter.selects(&repo.relative_path));
    on_progress(Progress::Found(repos.len()));
    let reports = in_parallel(&repos, DEFAULT_JOBS, |repo| {
        on_progress(Progress::Started(&repo.relative_path));
        let report = doctor.check(repo, comparison.clones.get(&repo.relative_path));
        on_progress(Progress::Finished(&repo.relative_path));
        report
    });
    Ok(DoctorReport {
        checks,
        repos: Some(reports),
    })
}

/// Why doctor did not start.
#[derive(Debug)]
pub struct DoctorError {
    // Boxed to keep the error small.
    cause: Box<Cause>,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum Cause {
    Folder(PathBuf, io::Error),
    Lock(LockError),
}

impl From<Cause> for DoctorError {
    fn from(cause: Cause) -> Self {
        Self {
            cause: Box::new(cause),
            backtrace: Backtrace::capture(),
        }
    }
}

impl DoctorError {
    /// Whether another command is changing the root.
    #[must_use]
    pub fn is_locked(&self) -> bool {
        matches!(*self.cause, Cause::Lock(LockError::Taken(_)))
    }

    /// Where the error was created, if backtraces are turned on.
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.backtrace
    }
}

impl fmt::Display for DoctorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.cause {
            Cause::Folder(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Cause::Lock(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DoctorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &*self.cause {
            Cause::Folder(_, error) => Some(error),
            // Its message is already this error's message.
            Cause::Lock(error) => std::error::Error::source(error),
        }
    }
}
