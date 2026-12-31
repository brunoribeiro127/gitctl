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
use serde::de::DeserializeOwned;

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
    fn list(&self, host: &Host, group: Option<&Group>) -> Result<ProjectList, CliFailure>;

    /// The current path of the repo that has or had `path` on `host`. None if the
    /// host does not find it, does not let the login see it or is about to delete it.
    /// The error is why it could not be asked.
    fn find(&self, host: &Host, path: &str) -> Result<Option<String>, String>;

    /// The merge requests of the repo at `path` on `host` that were merged into one of
    /// its branches and have `commit`, or had it before it was replaced. None are also
    /// what a host has that does not know the commit. The error is why it could not
    /// be asked.
    fn merged_requests(
        &self,
        host: &Host,
        path: &str,
        commit: &str,
    ) -> Result<Vec<MergedRequest>, String>;

    /// The name of the user that the CLI is logged in as on `host`, which is asked for it.
    fn user(&self, host: &Host) -> Result<String, CliFailure>;

    /// The name and version of the CLI, e.g. `glab 1.80.0`.
    fn version(&self) -> Result<String, CliFailure>;

    /// The git protocol the user chose for `host` in the CLI.
    fn protocol(&self, host: &Host) -> Result<Protocol, CliFailure>;
}

/// A host whose name does not tell its kind.
#[derive(Debug)]
pub(crate) struct UnknownProvider(Host);

impl fmt::Display for UnknownProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "cannot tell the provider of {} from its name. Set it with --provider, to one of: {}",
            self.0,
            ProviderKind::ALL.map(ProviderKind::name).join(", ")
        )
    }
}

/// The command that logs in to the host of the root it is run in.
pub(crate) const LOGIN_IN_ROOT: &str = "gitctl auth login";

/// The command that logs in to `host` from anywhere.
pub(crate) fn login_command(host: &Host, kind: ProviderKind) -> String {
    let command = format!("{LOGIN_IN_ROOT} {host}");
    if kind_from_name(host).is_ok_and(|told| told == kind) {
        command
    } else {
        format!("{command} --provider {}", kind.name())
    }
}

/// The arguments that make a CLI log in to `host`. `gh` and `glab` have the same ones.
pub(crate) fn login_args(host: &Host) -> [&str; 4] {
    ["auth", "login", "--hostname", host.as_str()]
}

/// The kind of host that the name of `host` tells.
pub(crate) fn kind_from_name(host: &Host) -> Result<ProviderKind, UnknownProvider> {
    let name = host.name();
    // Where GitHub hosts companies.
    if name.ends_with(".ghe.com") {
        return Ok(ProviderKind::GitHub);
    }
    match (name.contains("github"), name.contains("gitlab")) {
        (true, false) => Ok(ProviderKind::GitHub),
        (false, true) => Ok(ProviderKind::GitLab),
        _ => Err(UnknownProvider(host.clone())),
    }
}

/// The provider for a kind of host.
pub(crate) fn provider_for(kind: ProviderKind) -> Box<dyn Provider + Sync> {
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
    pub(crate) fn repo_count(&self) -> usize {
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

impl Project {
    /// The URL to clone it with over `protocol`, not checked yet.
    pub(crate) fn url(&self, protocol: Protocol) -> &str {
        match protocol {
            Protocol::Ssh => &self.ssh_url,
            Protocol::Https => &self.https_url,
        }
    }
}

/// A merge request, or pull request on GitHub, that was merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergedRequest {
    /// As the host writes it, e.g. `!42`.
    pub(crate) name: String,
    pub(crate) url: String,
    /// The branch it was merged into.
    pub(crate) target_branch: String,
    /// The last commit it had. As the host sent it.
    pub(crate) last_commit: String,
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

/// Asks the CLI `program` for its version. All say it in their first line, among other
/// words.
fn cli_version(cli: &impl HostCli, program: &str) -> Result<String, CliFailure> {
    let output = cli.run(&["--version"])?;
    if !output.success {
        let error = error_text(program, &output.stderr);
        return Err(CliFailure::Spawn(io::Error::other(error)));
    }
    let version = output
        .stdout
        .split_whitespace()
        .map(|word| word.trim_start_matches('v'))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()));
    Ok(version.map_or_else(
        || program.to_owned(),
        |version| format!("{program} {version}"),
    ))
}

/// The git protocol set in the CLI `program` for `host`. `gh` and `glab` have the
/// same command for it.
fn git_protocol(cli: &impl HostCli, program: &str, host: &Host) -> Result<Protocol, CliFailure> {
    let output = cli.run(&["config", "get", "git_protocol", "--host", host.as_str()])?;
    if !output.success {
        return Err(CliFailure::Protocol(error_text(program, &output.stderr)));
    }
    match output.stdout.trim() {
        "ssh" => Ok(Protocol::Ssh),
        "https" => Ok(Protocol::Https),
        "" => Err(CliFailure::Protocol("git_protocol is not set".to_owned())),
        _ => Err(CliFailure::Protocol(
            "git_protocol is neither ssh nor https".to_owned(),
        )),
    }
}

/// Asks `host` who the user is, through the CLI `program`. It fails without a login that
/// works.
fn check_login(cli: &impl HostCli, program: &str, host: &Host) -> Result<Output, CliFailure> {
    let output = cli.run(&["api", "user", "--hostname", host.as_str()])?;
    if output.success {
        Ok(output)
    } else {
        Err(CliFailure::Access(error_text(program, &output.stderr)))
    }
}

/// The name of the user on `host`.
fn user_name(cli: &impl HostCli, program: &str, host: &Host) -> Result<String, CliFailure> {
    /// The user in the answer of GitHub, or of GitLab, which has another word for the name.
    #[derive(Deserialize)]
    struct User {
        #[serde(alias = "username")]
        login: String,
    }

    let output = check_login(cli, program, host)?;
    let user: User = serde_json::from_str(&output.stdout).map_err(CliFailure::Output)?;
    // It is shown in the terminal (P-11).
    Ok(user.login.replace(char::is_control, ""))
}

/// Asks for one repo through the CLI `program`. None if the host does not find it, or
/// does not let the login see it.
fn read_repo<T: DeserializeOwned>(
    cli: &impl HostCli,
    program: &str,
    host: &Host,
    endpoint: &str,
) -> Result<Option<T>, String> {
    match ask(cli, program, host, endpoint) {
        Ok(repo) => Ok(Some(repo)),
        Err(error) => {
            // GitHub also says 403 to a login that asked too much.
            let no_access =
                error.contains("HTTP 403") && !error.to_ascii_lowercase().contains("rate limit");
            if error.contains("HTTP 404") || no_access {
                Ok(None)
            } else {
                Err(error)
            }
        }
    }
}

/// Reads the answer of one endpoint of the API through the CLI `program`. The error is
/// what went wrong, with the HTTP status if the host answered.
fn ask<T: DeserializeOwned>(
    cli: &impl HostCli,
    program: &str,
    host: &Host,
    endpoint: &str,
) -> Result<T, String> {
    let output = cli
        .run(&["api", endpoint, "--hostname", host.as_str()])
        .map_err(|error| match error {
            RunError::Spawn(error) => format!("cannot run {program}: {error}"),
            RunError::Timeout => format!("{program} took too long"),
        })?;
    if output.success {
        serde_json::from_str(&output.stdout)
            .map_err(|error| format!("cannot read what {program} printed: {error}"))
    } else {
        Err(error_text(program, &output.stderr))
    }
}

/// Encodes `text`, which can hold anything, as one segment of an endpoint.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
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

/// Why the CLI of a host did not answer what it was asked.
#[derive(Debug)]
pub(crate) enum CliFailure {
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

impl From<RunError> for CliFailure {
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
    // Boxed to keep the error small.
    pub(crate) source: Box<Source>,
    pub(crate) cli: CliInfo,
    pub(crate) failure: CliFailure,
    /// Whether it is about a root, which knows its host when logging in.
    in_root: bool,
}

impl ListError {
    /// A failure in a root.
    pub(crate) fn new(provider: &dyn Provider, source: &Source, failure: CliFailure) -> Self {
        Self {
            source: Box::new(source.clone()),
            cli: provider.cli_info(),
            failure,
            in_root: true,
        }
    }

    /// The same failure where there is no root yet, so logging in needs the host.
    pub(crate) fn outside_root(self) -> Self {
        Self {
            in_root: false,
            ..self
        }
    }

    /// What else to try when it is the group of a root that could not be listed. Hosts
    /// do not find a group by its old name.
    pub(crate) fn advice_for_root(&self) -> &'static str {
        match self.failure {
            CliFailure::Group(_) if self.source.group.is_some() => {
                ". If the group was renamed, change `group` in .gitctl/config.toml"
            }
            _ => "",
        }
    }
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let source = &self.source;
        let host = &source.host;
        let CliInfo { program, website } = self.cli;
        let login = if self.in_root {
            LOGIN_IN_ROOT.to_owned()
        } else {
            login_command(host, source.provider)
        };
        match &self.failure {
            CliFailure::Spawn(error) if error.kind() == io::ErrorKind::NotFound => write!(
                f,
                "{program} is not installed, and gitctl needs it to list {source}. Install it from {website}, then run `{login}`"
            ),
            CliFailure::Spawn(error) => write!(f, "cannot run {program}: {error}"),
            CliFailure::Timeout => write!(
                f,
                "{program} took too long to list {source}. Check your connection to {host} and try again"
            ),
            CliFailure::Access(detail) => write!(
                f,
                "cannot access {host} through {program}: {detail}. If you are not logged in, run `{login}`"
            ),
            CliFailure::Group(detail) if source.group.is_none() => write!(
                f,
                "cannot list every group of {host}: {detail}. Try again, and if it still fails, check what your {program} login has access to"
            ),
            CliFailure::Group(detail) => write!(
                f,
                "cannot list {source}: {detail}. It may not exist, or your {program} login may not have access to it. Check both, then try again"
            ),
            CliFailure::Protocol(detail) => write!(
                f,
                "cannot tell from {program} whether to clone over SSH or HTTPS: {detail}. Run `{program} config set git_protocol ssh --host {host}`, or the same with `https`, and try again"
            ),
            CliFailure::Output(error) => write!(
                f,
                "cannot read the list of {source} that {program} printed: {error}. Update {program} and try again"
            ),
        }
    }
}

impl std::error::Error for ListError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.failure {
            CliFailure::Spawn(error) => Some(error),
            CliFailure::Output(error) => Some(error),
            CliFailure::Timeout
            | CliFailure::Access(_)
            | CliFailure::Group(_)
            | CliFailure::Protocol(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{FakeCli, output};
    use super::*;

    #[test]
    fn the_name_of_a_host_can_tell_its_kind() {
        let kind = |host: &str| kind_from_name(&host.parse().unwrap()).ok();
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
    fn the_command_to_log_in_has_the_provider_only_when_it_is_needed() {
        let command = |host: &str, kind| login_command(&host.parse().unwrap(), kind);
        for (host, kind, expected) in [
            (
                "gitlab.com",
                ProviderKind::GitLab,
                "gitctl auth login gitlab.com",
            ),
            (
                "git.acme.dev",
                ProviderKind::GitHub,
                "gitctl auth login git.acme.dev --provider github",
            ),
            (
                "github.acme.dev",
                ProviderKind::GitLab,
                "gitctl auth login github.acme.dev --provider gitlab",
            ),
        ] {
            assert_eq!(command(host, kind), expected);
        }
    }

    #[test]
    fn the_user_is_read_from_github_and_gitlab() {
        let user = |printed| {
            let cli = FakeCli::new(vec![output(true, printed, "")]);
            user_name(&&cli, "gh", &"github.com".parse().unwrap())
        };
        assert_eq!(user(r#"{"login":"ana","id":1}"#).unwrap(), "ana");
        assert_eq!(user(r#"{"username":"a\u001bna"}"#).unwrap(), "ana");
        assert!(matches!(user("{}"), Err(CliFailure::Output(_))));
    }

    #[test]
    fn a_repo_that_is_not_found_is_told_from_a_failure() {
        let ask = |response| {
            let cli = FakeCli::new(vec![response]);
            read_repo::<String>(&&cli, "gh", &"github.com".parse().unwrap(), "repos/a/b")
        };
        let failed = |stderr| ask(output(false, "{}", stderr));
        assert_eq!(ask(output(true, "\"a/b\"", "")), Ok(Some("a/b".to_owned())));
        assert_eq!(failed("gh: Not Found (HTTP 404)"), Ok(None));
        assert_eq!(failed("gh: Protected by SAML (HTTP 403)"), Ok(None));
        for error in ["API rate limit exceeded (HTTP 403)", "Oops (HTTP 502)"] {
            assert_eq!(failed(error), Err(error.to_owned()));
        }
        assert!(ask(output(true, "no JSON", "")).is_err());
    }

    #[test]
    fn a_cli_that_does_not_finish_is_a_failure_to_ask() {
        struct Broken(fn() -> RunError);
        impl HostCli for Broken {
            fn run(&self, _args: &[&str]) -> Result<Output, RunError> {
                Err(self.0())
            }
        }
        let ask = |error| {
            let host = "github.com".parse().unwrap();
            read_repo::<String>(&Broken(error), "gh", &host, "repos/a/b").unwrap_err()
        };
        assert_eq!(ask(|| RunError::Timeout), "gh took too long");
        let error = ask(|| RunError::Spawn(io::ErrorKind::PermissionDenied.into()));
        assert!(error.starts_with("cannot run gh: "), "{error}");
    }

    #[test]
    fn the_version_is_found_among_other_words() {
        let version = |response| {
            let cli = FakeCli::new(vec![response]);
            cli_version(&&cli, "gh").map_err(|error| format!("{error:?}"))
        };
        for (printed, expected) in [
            (
                "gh version 2.60.0 (2026-10-01)\nhttps://x/v9\n",
                "gh 2.60.0",
            ),
            ("glab v1.80.0", "gh 1.80.0"),
            ("dev build", "gh"),
        ] {
            assert_eq!(version(output(true, printed, "")).unwrap(), expected);
        }
        let error = version(output(false, "", "gh: broken")).unwrap_err();
        assert!(error.contains("broken"), "{error}");
    }

    #[test]
    fn a_path_is_encoded_as_one_segment() {
        assert_eq!(encode("acme/a b?c#%~x.y"), "acme%2Fa%20b%3Fc%23%25~x.y");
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
