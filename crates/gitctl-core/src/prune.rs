//! Deleting the local branches that are merged (spec 010).

mod repo;

use std::io;
use std::path::Path;

use crate::discover::find_selected;
use crate::git::{DEFAULT_TIMEOUT, SystemGit};
use crate::glob::RepoFilter;
use crate::parallel::{DEFAULT_JOBS, in_parallel};
use crate::progress::Progress;
use crate::provider;
use crate::source::Source;
use crate::warning::Warning;
use repo::{RemoteHost, RepoPruner};

/// What a prune does.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The repos to work with.
    pub filter: RepoFilter,
    /// Delete nothing, and report what would be deleted.
    pub dry_run: bool,
}

/// The single result of pruning one repo. Codes are part of the output
/// contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// At least one branch was deleted.
    Pruned,
    /// At least one branch would be deleted without `--dry-run`.
    WouldPrune,
    /// There was nothing to delete.
    UpToDate,
    /// The repo has no `origin` remote.
    SkippedNoOrigin,
    /// The default branch of `origin` is not known.
    SkippedNoDefaultBranch,
    /// A git operation ran longer than the timeout.
    ErrorTimeout,
    /// git failed.
    ErrorGit,
}

impl Outcome {
    /// The stable code shown to users and scripts, e.g. `would-prune`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Pruned => "pruned",
            Self::WouldPrune => "would-prune",
            Self::UpToDate => "up-to-date",
            Self::SkippedNoOrigin => "skipped:no-origin",
            Self::SkippedNoDefaultBranch => "skipped:no-default-branch",
            Self::ErrorTimeout => "error:timeout",
            Self::ErrorGit => "error:git",
        }
    }

    /// Whether this outcome is a failure, which makes the run fail.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(self, Self::ErrorTimeout | Self::ErrorGit)
    }
}

/// The result of pruning one repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PruneReport {
    /// Path of the repo relative to the starting folder, `.` for the folder
    /// itself.
    pub repo: String,
    /// What happened.
    pub outcome: Outcome,
    /// The deleted and kept branches, or why there are none. Can be empty.
    pub message: String,
    /// What else the user should know. Never makes the run fail.
    pub warnings: Vec<Warning>,
    /// The branches that were deleted, or would be.
    pub deleted: Vec<DeletedBranch>,
    /// The other branches, without the default one.
    pub kept: Vec<KeptBranch>,
}

/// A branch that was deleted, or would be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedBranch {
    /// Its name.
    pub branch: String,
    /// Its last commit, which can bring it back.
    pub commit: String,
    /// The merge request that merged it. `None` if its commits are in the default
    /// branch.
    pub merge_request: Option<MergeRequestLink>,
    /// The commit as the message shows it.
    short_commit: String,
}

impl DeletedBranch {
    /// The stable code of why it is safe to delete.
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        match self.merge_request {
            None => "merged",
            Some(_) => "merge-request",
        }
    }
}

/// Where to find a merge request, or a pull request on GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRequestLink {
    /// As the host writes it, e.g. `!42`.
    pub name: String,
    /// Its page on the host.
    pub url: String,
}

/// A branch that was not deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptBranch {
    /// Its name.
    pub branch: String,
    /// Why it was kept.
    pub reason: KeepReason,
}

/// Why a branch was kept. Codes are part of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeepReason {
    /// It is checked out, or a rebase or bisect uses it.
    CheckedOut,
    /// The host could not be asked about it.
    NotChecked,
    /// It is not merged, as far as gitctl can tell.
    NotMerged,
}

impl KeepReason {
    /// The stable code shown to scripts, e.g. `checked-out`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::CheckedOut => "checked-out",
            Self::NotChecked => "not-checked",
            Self::NotMerged => "not-merged",
        }
    }
}

/// Prunes every selected repo at or below `start`, and returns one result per repo,
/// sorted by path. In a root, the host of its `source` tells which branches were merged
/// with other commits. Without it, only git decides. `on_progress` is called from
/// several threads.
///
/// It takes no lock, so it can run during a sync: git protects each change of a branch.
///
/// # Errors
///
/// Returns an error if `start` cannot be read.
pub fn prune(
    start: &Path,
    source: Option<&Source>,
    options: &Options,
    on_progress: &(dyn Fn(Progress<'_>) + Sync),
) -> io::Result<Vec<PruneReport>> {
    let repos = find_selected(start, &options.filter)?;
    let remote = source.map(|source| RemoteHost {
        host: &source.host,
        provider: provider::provider_for(source.provider),
    });
    let git = SystemGit::new(DEFAULT_TIMEOUT);
    on_progress(Progress::Found(repos.len()));
    Ok(in_parallel(&repos, DEFAULT_JOBS, |repo| {
        on_progress(Progress::Started(&repo.relative_path));
        let pruner = RepoPruner {
            git: &git,
            repo,
            remote: remote.as_ref(),
            dry_run: options.dry_run,
        };
        let report = pruner.prune();
        on_progress(Progress::Finished(&repo.relative_path));
        report
    }))
}
