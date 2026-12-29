//! Providers: what gitctl needs from each kind of git host.
//!
//! A provider lists a group through the host's own CLI, which holds the login,
//! so gitctl never sees a token (P-3). The rest of core only knows the
//! [`Provider`] trait.

mod gitlab;

use std::fmt;
use std::io;
use std::process::Command;
use std::time::Duration;

use crate::process::{self, Output, RunError};
use crate::source::{Group, Host, ProviderKind, Source};
use gitlab::GitLab;

/// A kind of git host that can list the repos of a group.
pub(crate) trait Provider {
    /// The CLI this provider runs.
    fn cli_info(&self) -> CliInfo;

    /// Lists the repos of `group`, by the rules of spec 000. A list that could
    /// not be read to the end is an error.
    fn list(&self, host: &Host, group: &Group) -> Result<Listing, ListFailure>;
}

/// The kind of host that `host` is, or `None` if it is not supported.
///
/// A host other than the well-known ones is taken for a self-hosted GitLab.
pub(crate) fn kind_of(host: &Host) -> Option<ProviderKind> {
    match host.as_str() {
        "github.com" => None,
        _ => Some(ProviderKind::GitLab),
    }
}

/// The provider for a kind of host.
pub(crate) fn provider_for(kind: ProviderKind) -> Box<dyn Provider> {
    match kind {
        ProviderKind::GitLab => Box::new(GitLab::new()),
    }
}

/// How many repos a group has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Listing {
    /// Repos that belong to the root.
    pub(crate) repos: usize,
    /// Archived ones, which do not.
    pub(crate) archived: usize,
}

/// The CLI of a kind of host, as named in messages.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CliInfo {
    /// The program, e.g. `glab`.
    pub(crate) program: &'static str,
    /// Where to get it.
    pub(crate) website: &'static str,
}

/// Runs the CLI of a host. A trait so providers can run against a fake.
pub(crate) trait HostCli {
    /// Runs the CLI with `args`.
    fn run(&self, args: &[&str]) -> Result<Output, RunError>;
}

/// How long one call may take. Listing reads all pages in one call, and a group
/// with thousands of repos needs minutes on a slow host.
const TIMEOUT: Duration = Duration::from_mins(5);

/// Runs a CLI found on `PATH`.
pub(crate) struct SystemHostCli {
    pub(crate) program: &'static str,
    /// Environment variables to set for it.
    pub(crate) env: &'static [(&'static str, &'static str)],
}

impl HostCli for SystemHostCli {
    fn run(&self, args: &[&str]) -> Result<Output, RunError> {
        let mut command = Command::new(self.program);
        command.args(args).envs(self.env.iter().copied());
        process::run(command, TIMEOUT)
    }
}

/// Why a provider could not list a group.
#[derive(Debug)]
pub(crate) enum ListFailure {
    /// The CLI could not be started.
    Spawn(io::Error),
    /// The CLI did not finish in time.
    Timeout,
    /// The host refused the user's login, or could not be reached.
    Access(String),
    /// The group could not be read, or not to the end.
    Group(String),
    /// The CLI printed something other than a list of repos.
    Output(serde_json::Error),
}

impl From<RunError> for ListFailure {
    fn from(error: RunError) -> Self {
        match error {
            RunError::Spawn(error) => Self::Spawn(error),
            RunError::Timeout => Self::Timeout,
        }
    }
}

/// A failure to list a group, with what is needed to say what to do about it.
#[derive(Debug)]
pub(crate) struct ListError {
    pub(crate) source: Source,
    pub(crate) cli: CliInfo,
    pub(crate) failure: ListFailure,
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let source = &self.source;
        let host = &source.host;
        let CliInfo { program, website } = self.cli;
        let login = format!("{program} auth login");
        match &self.failure {
            ListFailure::Spawn(error) if error.kind() == io::ErrorKind::NotFound => write!(
                f,
                "{program} is not installed, and gitctl needs it to list {source}. Install it from {website}, then run `{login} --hostname {host}`"
            ),
            ListFailure::Spawn(error) => write!(f, "cannot run {program}: {error}"),
            ListFailure::Timeout => write!(
                f,
                "{program} took too long to list {source}. Check your connection to {host} and try again"
            ),
            // The CLI often says itself how to log in.
            ListFailure::Access(detail) if detail.contains(&login) => {
                write!(f, "cannot access {host} through {program}: {detail}")
            }
            ListFailure::Access(detail) => write!(
                f,
                "cannot access {host} through {program}: {detail}. If you are not logged in, run `{login} --hostname {host}`"
            ),
            ListFailure::Group(detail) => write!(
                f,
                "cannot list {source}: {detail}. Check that the group exists and that your account can read it, then try again"
            ),
            ListFailure::Output(error) => write!(
                f,
                "cannot read the list of {source} that {program} printed: {error}. Update {program} and try again"
            ),
        }
    }
}

impl std::error::Error for ListError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.failure {
            ListFailure::Spawn(error) => Some(error),
            ListFailure::Output(error) => Some(error),
            ListFailure::Timeout | ListFailure::Access(_) | ListFailure::Group(_) => None,
        }
    }
}
