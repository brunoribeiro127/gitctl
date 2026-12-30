//! Which repos there are, on disk or on the host (spec 007).

use std::backtrace::Backtrace;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::discover::find_repos;
use crate::git::{DEFAULT_TIMEOUT, SystemGit};
use crate::glob::RepoFilter;
use crate::host_projects::{
    ARCHIVED, CloneState, Comparison, ListedSource, ProjectState, compare_with_host, printable,
};
use crate::parallel::DEFAULT_JOBS;
use crate::provider::ListError;
use crate::root::Root;
use crate::source::Source;

/// Where a repo is. Codes are part of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Presence {
    /// On the host only. The next sync clones it.
    Missing,
    /// On disk.
    Cloned,
    /// On the host only, and archived, so it is not cloned.
    Archived,
    /// Left out by the config.
    Excluded,
    /// On disk, but not one of the repos the host lists for the root.
    NotListed,
    /// The host sent a path or URL that is not safe to use, so it is not cloned.
    ErrorUnsafeRemote,
}

impl Presence {
    /// The stable code shown to users and scripts, e.g. `missing`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Cloned => "cloned",
            Self::Archived => "archived",
            Self::Excluded => "excluded",
            Self::NotListed => "not-listed",
            Self::ErrorUnsafeRemote => "error:unsafe-remote",
        }
    }

    /// Whether this is a failure, which makes the run fail.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(self, Self::ErrorUnsafeRemote)
    }
}

/// One repo of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedRepo {
    /// Its path in the root, or relative to the starting folder.
    pub repo: String,
    /// Where it is.
    pub presence: Presence,
    /// What else there is to know. Often empty.
    pub message: String,
}

/// Lists the repos on disk at or below `start`, sorted by path. Those that the
/// root leaves out are marked.
///
/// # Errors
///
/// Returns an error if `start` cannot be read.
pub fn on_disk(start: &Path, filter: &RepoFilter) -> io::Result<Vec<ListedRepo>> {
    Ok(find_repos(start)?
        .repos
        .into_iter()
        .filter(|repo| filter.in_run.selects(&repo.relative_path))
        .map(|repo| ListedRepo {
            presence: if filter.in_root.selects(&repo.relative_path) {
                Presence::Cloned
            } else {
                Presence::Excluded
            },
            repo: repo.relative_path,
            message: String::new(),
        })
        .collect())
}

/// Lists the repos that the host has for `root` and the others on disk, sorted by
/// path. What is [`Presence::Missing`] is what the next sync would try to clone.
///
/// # Errors
///
/// Returns an error if the root cannot be read or the source cannot be listed.
pub fn on_host(
    root: &Root,
    source: &Source,
    filter: &RepoFilter,
) -> Result<Vec<ListedRepo>, HostListError> {
    let start = root.path();
    let repos = find_repos(start)
        .map_err(|error| Cause::Folder(start.to_path_buf(), error))?
        .repos;
    let listed = ListedSource::ask(source).map_err(Cause::List)?;
    let git = SystemGit::new(DEFAULT_TIMEOUT);
    let Comparison {
        projects,
        mut clones,
    } = compare_with_host(&git, start, &repos, &listed, filter, DEFAULT_JOBS);
    let mut found: Vec<_> = projects
        .into_iter()
        .map(|(name, state)| {
            let (presence, message) = describe(state, clones.remove(&name));
            ListedRepo {
                repo: printable(&name),
                presence,
                message,
            }
        })
        .collect();
    // A clone of a listed project that is not at its path is on the line of the
    // project.
    found.extend(
        clones
            .into_iter()
            .filter(|(path, clone)| !clone.is_listed && filter.in_run.selects(path))
            .map(|(path, clone)| describe_not_listed(path, clone, filter)),
    );
    found.sort_by(|a, b| a.repo.cmp(&b.repo));
    Ok(found)
}

fn describe_not_listed(path: String, clone: CloneState, filter: &RepoFilter) -> ListedRepo {
    let (presence, message) = if filter.in_root.selects(&path) {
        let reason = clone
            .warning
            .map_or_else(|| "no origin".to_owned(), |warning| warning.message);
        (Presence::NotListed, reason)
    } else {
        (Presence::Excluded, ON_DISK.to_owned())
    };
    ListedRepo {
        repo: path,
        presence,
        message,
    }
}

/// What to say about an excluded repo that is on disk.
const ON_DISK: &str = "on disk";

/// `clone` is the repo at the path of the project, if there is one.
fn describe(state: ProjectState, clone: Option<CloneState>) -> (Presence, String) {
    let (presence, message) = match state {
        ProjectState::Excluded { on_disk: true } => (Presence::Excluded, ON_DISK),
        ProjectState::Excluded { on_disk: false } => (Presence::Excluded, ""),
        ProjectState::OnDisk { archived } => {
            let message = match clone.and_then(|clone| clone.warning) {
                Some(warning) => warning.message,
                None if archived => ARCHIVED.to_owned(),
                None => String::new(),
            };
            return (Presence::Cloned, message);
        }
        ProjectState::Archived => (Presence::Archived, ""),
        ProjectState::Missing(_) => (Presence::Missing, ""),
        ProjectState::Elsewhere(place) => return (Presence::Cloned, format!("at {}", place.path)),
        ProjectState::Refused(reason) => return (Presence::ErrorUnsafeRemote, reason),
    };
    (presence, message.to_owned())
}

/// Why the repos on the host could not be listed.
#[derive(Debug)]
pub struct HostListError {
    // Boxed to keep the error small.
    cause: Box<Cause>,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum Cause {
    Folder(PathBuf, io::Error),
    List(ListError),
}

impl From<Cause> for HostListError {
    fn from(cause: Cause) -> Self {
        Self {
            cause: Box::new(cause),
            backtrace: Backtrace::capture(),
        }
    }
}

impl HostListError {
    /// Whether the host could not be asked, as opposed to the root being
    /// unreadable.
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

impl fmt::Display for HostListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.cause {
            Cause::Folder(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Cause::List(error) => write!(f, "{error}{}", error.advice_for_root()),
        }
    }
}

impl std::error::Error for HostListError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &*self.cause {
            Cause::Folder(_, error) => Some(error),
            // Its message is already this error's message.
            Cause::List(error) => std::error::Error::source(error),
        }
    }
}
