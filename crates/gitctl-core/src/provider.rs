//! Providers: what gitctl needs from each kind of git host.
//!
//! A provider lists a group through the host's own CLI, which holds the login,
//! so gitctl never sees a token (P-3). The rest of core only knows the
//! [`Provider`] trait.

mod github;
mod gitlab;
#[cfg(test)]
mod testing;

use std::fmt;
use std::io;
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

use crate::process::{self, Output, RunError};
use crate::source::{Group, Host, ProviderKind, Source};
use github::GitHub;
use gitlab::GitLab;

/// A kind of git host that can list its repos.
pub(crate) trait Provider {
    /// The CLI this provider runs.
    fn cli_info(&self) -> CliInfo;

    /// Lists the repos of `group`, or without it of every group of the host, by
    /// the rules of spec 000. A list that could not be read to the end is an
    /// error.
    fn list(&self, host: &Host, group: Option<&Group>) -> Result<ProjectList, ListFailure>;

    /// The git protocol the user chose for `host` in the CLI.
    fn protocol(&self, host: &Host) -> Result<Protocol, ListFailure>;
}

/// The kind of host that the name of `host` tells, if it does.
pub(crate) fn kind_of(host: &Host) -> Option<ProviderKind> {
    let name = host.name();
    // Where GitHub hosts companies.
    if name.ends_with(".ghe.com") {
        return Some(ProviderKind::GitHub);
    }
    match (name.contains("github"), name.contains("gitlab")) {
        (true, false) => Some(ProviderKind::GitHub),
        (false, true) => Some(ProviderKind::GitLab),
        _ => None,
    }
}

/// The provider for a kind of host.
pub(crate) fn provider_for(kind: ProviderKind) -> Box<dyn Provider> {
    match kind {
        ProviderKind::GitHub => Box::new(GitHub::new()),
        ProviderKind::GitLab => Box::new(GitLab::new()),
    }
}

/// Lists the repos of `source`.
pub(crate) fn list(provider: &dyn Provider, source: &Source) -> Result<ProjectList, ListError> {
    provider
        .list(&source.host, source.group.as_ref())
        .map_err(|failure| ListError::new(provider, source, failure))
}

/// The protocol to clone the repos of `source` over.
pub(crate) fn protocol(provider: &dyn Provider, source: &Source) -> Result<Protocol, ListError> {
    provider
        .protocol(&source.host)
        .map_err(|failure| ListError::new(provider, source, failure))
}

/// The projects of a source, without those scheduled for deletion.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProjectList {
    pub(crate) projects: Vec<Project>,
}

impl ProjectList {
    /// How many projects belong to the root.
    pub(crate) fn repos(&self) -> usize {
        self.projects.len() - self.archived()
    }

    /// How many are archived, so they do not.
    pub(crate) fn archived(&self) -> usize {
        self.projects
            .iter()
            .filter(|project| project.archived)
            .count()
    }
}

/// A project on a host. Its path and URLs are as the host sent them, so they
/// are checked before use (P-11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Project {
    /// The full path on the host, e.g. `acme/platform/api`.
    pub(crate) path: String,
    pub(crate) archived: bool,
    pub(crate) ssh_url: String,
    pub(crate) https_url: String,
}

/// A protocol git can clone over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Protocol {
    Ssh,
    Https,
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

/// The git protocol set in the CLI `program` for `host`. `gh` and `glab` have the
/// same command for it.
fn git_protocol(cli: &impl HostCli, program: &str, host: &Host) -> Result<Protocol, ListFailure> {
    let output = cli.run(&["config", "get", "git_protocol", "--host", host.as_str()])?;
    if !output.success {
        return Err(ListFailure::Protocol(error_text(program, &output.stderr)));
    }
    match output.stdout.trim() {
        "ssh" => Ok(Protocol::Ssh),
        "https" => Ok(Protocol::Https),
        "" => Err(ListFailure::Protocol("git_protocol is not set".to_owned())),
        _ => Err(ListFailure::Protocol(
            "git_protocol is neither ssh nor https".to_owned(),
        )),
    }
}

/// Reads the items in what a CLI printed: one JSON array, or one per page.
fn read_pages<T: for<'de> Deserialize<'de>>(pages: &str) -> Result<Vec<T>, serde_json::Error> {
    let mut items = Vec::new();
    let mut read_any = false;
    for page in serde_json::Deserializer::from_str(pages).into_iter::<Vec<T>>() {
        read_any = true;
        items.extend(page?);
    }
    if read_any {
        Ok(items)
    } else {
        // An empty group is an empty array, so no output at all is a failure.
        Err(serde::de::Error::custom("no output"))
    }
}

/// What the CLI `program` said went wrong, on one line and without its banner or
/// name. Part of it can come from the host, so control characters are dropped.
fn error_text(program: &str, stderr: &str) -> String {
    let text = stderr
        .lines()
        .map(str::trim)
        .filter(|line| *line != "ERROR")
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
        .replace(char::is_control, "");
    let text = text
        .strip_prefix(program)
        .and_then(|text| text.strip_prefix(": "))
        .unwrap_or(&text);
    if text.is_empty() {
        format!("no details from {program}")
    } else {
        text.trim_end_matches('.').to_owned()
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
    /// The CLI did not say which git protocol to use.
    Protocol(String),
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

impl ListError {
    pub(crate) fn new(provider: &dyn Provider, source: &Source, failure: ListFailure) -> Self {
        Self {
            source: source.clone(),
            cli: provider.cli_info(),
            failure,
        }
    }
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
            ListFailure::Group(detail) if source.group.is_none() => write!(
                f,
                "cannot list every group of {host}: {detail}. Try again, and if it still fails, check what your {program} login has access to"
            ),
            ListFailure::Group(detail) => write!(
                f,
                "cannot list {source}: {detail}. It may not exist, or your {program} login may not have access to it. Check both, then try again"
            ),
            ListFailure::Protocol(detail) => write!(
                f,
                "cannot tell from {program} whether to clone over SSH or HTTPS: {detail}. Run `{program} config set git_protocol ssh --host {host}`, or the same with `https`, and try again"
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
            ListFailure::Timeout
            | ListFailure::Access(_)
            | ListFailure::Group(_)
            | ListFailure::Protocol(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_a_host_can_tell_its_kind() {
        let kind = |host: &str| kind_of(&host.parse().unwrap());
        for host in [
            "github.com",
            "GitHub.com",
            "github.acme.dev:8443",
            "acme.ghe.com",
        ] {
            assert_eq!(kind(host), Some(ProviderKind::GitHub), "{host}");
        }
        for host in [
            "gitlab.com",
            "my-gitlab.acme.dev",
            "acme.gitlab-dedicated.com",
        ] {
            assert_eq!(kind(host), Some(ProviderKind::GitLab), "{host}");
        }
        for host in ["git.acme.dev", "ghe.com", "github-to-gitlab.acme.dev"] {
            assert_eq!(kind(host), None, "{host}");
        }
    }

    #[test]
    fn error_text_is_one_clean_line() {
        assert_eq!(
            error_text(
                "glab",
                "\n   ERROR  \n\n  Get \"https://x\": no\n  such host.   \n\n"
            ),
            "Get \"https://x\": no such host"
        );
        assert_eq!(error_text("glab", "glab: \u{1b}[31mbad"), "[31mbad");
        assert_eq!(error_text("glab", ""), "no details from glab");
    }
}
