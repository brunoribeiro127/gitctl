//! Logging in to a git host through its own CLI, and checking that login (spec 013).

use std::backtrace::Backtrace;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::ConfigError;
use crate::process;
use crate::provider::{self, CliFailure, CliInfo, UnknownProvider};
use crate::root::Root;
use crate::source::{Host, ProviderKind};

/// A host to log in to, and the kind of host it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginTarget {
    /// The host.
    pub host: Host,
    /// Its kind, which decides the CLI.
    pub provider: ProviderKind,
    /// The command that logs in to it.
    login_command: String,
}

impl LoginTarget {
    /// The `host` to log in to, or without it the one of the root that `directory` is in.
    ///
    /// The kind of a named host is `provider`, else that of a root for the same host, else
    /// what its name tells.
    ///
    /// # Errors
    ///
    /// Returns an error if there is neither a host nor a root, the config of the root cannot
    /// be read, or the kind of host is not known.
    pub fn find(
        directory: &Path,
        host: Option<Host>,
        provider: Option<ProviderKind>,
    ) -> Result<Self, AuthError> {
        if let (Some(host), Some(provider)) = (&host, provider) {
            return Ok(Self::named(host.clone(), provider));
        }
        let root =
            Root::find(directory).map_err(|error| Cause::Folder(directory.to_owned(), error))?;
        let source = root
            .map(|root| root.config())
            .transpose()
            .map_err(Cause::Config)?
            .map(|config| config.source);
        match (host, source) {
            (None, None) => Err(Cause::NoHost.into()),
            (None, Some(source)) => Ok(Self {
                host: source.host,
                provider: source.provider,
                login_command: provider::LOGIN_IN_ROOT.to_owned(),
            }),
            (Some(host), Some(source)) if source.host == host => {
                Ok(Self::named(host, source.provider))
            }
            (Some(host), _) => {
                let provider = provider::kind_from_name(&host).map_err(Cause::UnknownProvider)?;
                Ok(Self::named(host, provider))
            }
        }
    }

    fn named(host: Host, provider: ProviderKind) -> Self {
        Self {
            login_command: provider::login_command(&host, provider),
            host,
            provider,
        }
    }

    /// Logs in with the CLI of the host, which gets the terminal to ask its questions in.
    /// Whether the login works is only known from [`Self::check`].
    ///
    /// # Errors
    ///
    /// Returns an error if the CLI cannot be started, or if it says that the login failed.
    pub fn log_in(&self) -> Result<(), AuthError> {
        let cli = provider::provider_for(self.provider).cli_info();
        let mut command = Command::new(cli.program);
        command.args(provider::login_args(&self.host));
        let status = process::run_in_terminal(&mut command)
            .map_err(|error| Cause::Start(self.failure_text(cli, &CliFailure::Spawn(error))))?;
        if status.success() {
            Ok(())
        } else {
            Err(Cause::Login(cli.program, self.host.clone()).into())
        }
    }

    /// Asks the host who the user is.
    #[must_use]
    pub fn check(&self) -> LoginReport {
        let provider = provider::provider_for(self.provider);
        let asked = provider
            .version()
            .and_then(|version| Ok((version, provider.user(&self.host)?)));
        let (state, user, message) = match asked {
            Ok((version, user)) => {
                let message = format!("as {user}, through {version}");
                (LoginState::LoggedIn, Some(user), message)
            }
            Err(CliFailure::Access(detail)) if is_not_logged_in(&detail) => (
                LoginState::NotLoggedIn,
                None,
                format!("run `{}`", self.login_command),
            ),
            Err(failure) => {
                let message = self.failure_text(provider.cli_info(), &failure);
                (LoginState::Error, None, message)
            }
        };
        LoginReport {
            host: self.host.clone(),
            provider: self.provider,
            state,
            user,
            message,
        }
    }

    /// Why it is not known who the user is, and what to do about it.
    fn failure_text(&self, cli: CliInfo, failure: &CliFailure) -> String {
        let CliInfo { program, website } = cli;
        let host = &self.host;
        match failure {
            CliFailure::Spawn(error) if error.kind() == io::ErrorKind::NotFound => format!(
                "{program} is not installed. Install it from {website}, then run `{}`",
                self.login_command
            ),
            CliFailure::Spawn(error) => format!("cannot run {program}: {error}"),
            CliFailure::Timeout => format!(
                "{program} took too long to ask {host}. Check your connection to it and try again"
            ),
            CliFailure::Output(error) => format!(
                "cannot read what {program} printed: {error}. Update {program} and try again"
            ),
            CliFailure::Access(detail)
            | CliFailure::Group(detail)
            | CliFailure::Protocol(detail) => {
                format!("cannot access {host} through {program}: {detail}")
            }
        }
    }
}

/// Whether `detail`, from the CLI of a host, says that there is no login or that the host
/// refused it. `gh` asks nobody without a login, and says how to log in.
fn is_not_logged_in(detail: &str) -> bool {
    detail.contains("HTTP 401") || detail.contains("auth login")
}

/// What is known about the login for a host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginReport {
    /// The host.
    pub host: Host,
    /// Its kind.
    pub provider: ProviderKind,
    /// Whether the login works.
    pub state: LoginState,
    /// The name of the user, if it works.
    pub user: Option<String>,
    /// Who the user is, or what to do.
    pub message: String,
}

/// Whether a login works. Codes are part of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LoginState {
    /// The host knows the user.
    LoggedIn,
    /// There is no login, or the host refuses it.
    NotLoggedIn,
    /// It cannot be told.
    Error,
}

impl LoginState {
    /// The stable code shown to users and scripts, e.g. `logged-in`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::LoggedIn => "logged-in",
            Self::NotLoggedIn => "not-logged-in",
            Self::Error => "error",
        }
    }
}

/// Why there is no host to log in to, or why logging in failed.
#[derive(Debug)]
pub struct AuthError {
    // Boxed to keep the error small.
    cause: Box<Cause>,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum Cause {
    NoHost,
    Folder(PathBuf, io::Error),
    Config(ConfigError),
    UnknownProvider(UnknownProvider),
    /// The CLI could not be started. Holds why, and what to do.
    Start(String),
    /// The CLI, which has said why in the terminal, and the host.
    Login(&'static str, Host),
}

impl From<Cause> for AuthError {
    fn from(cause: Cause) -> Self {
        Self {
            cause: Box::new(cause),
            backtrace: Backtrace::capture(),
        }
    }
}

impl AuthError {
    /// Where the error was created, if backtraces are turned on.
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.backtrace
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.cause {
            Cause::NoHost => write!(f, "not in a root, so name the host, such as gitlab.com"),
            Cause::Folder(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Cause::Config(error) => write!(f, "{error}"),
            Cause::UnknownProvider(error) => write!(f, "{error}"),
            Cause::Start(text) => f.write_str(text),
            Cause::Login(program, host) => write!(f, "{program} did not log in to {host}"),
        }
    }
}

impl std::error::Error for AuthError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &*self.cause {
            Cause::Folder(_, error) => Some(error),
            // Its message is already this error's message.
            Cause::Config(error) => std::error::Error::source(error),
            Cause::NoHost | Cause::UnknownProvider(_) | Cause::Start(_) | Cause::Login(..) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    #[test]
    fn a_missing_login_is_told_from_a_host_that_does_not_answer() {
        for detail in [
            "401 Unauthorized (HTTP 401)",
            "To get started with GitHub CLI, please run: gh auth login",
        ] {
            assert!(is_not_logged_in(detail), "{detail}");
        }
        for detail in [
            "dial tcp: lookup git.invalid: no such host",
            "error connecting to git.invalid",
            "Bad Gateway (HTTP 502)",
        ] {
            assert!(!is_not_logged_in(detail), "{detail}");
        }
    }

    #[test]
    fn an_error_has_its_cause_only_when_there_is_more_to_know() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let error = AuthError::from(Cause::Folder("work".into(), denied));
        assert!(error.to_string().starts_with("cannot read work: "));
        assert!(error.source().is_some());

        let error = AuthError::from(Cause::NoHost);
        assert!(error.source().is_none());
    }

    #[test]
    fn a_failure_says_what_to_do() {
        let target = LoginTarget::named("git.acme.dev".parse().unwrap(), ProviderKind::GitLab);
        let cli = CliInfo {
            program: "hostcli",
            website: "https://example.com",
        };
        let text = |failure| target.failure_text(cli, &failure);
        assert_eq!(
            text(CliFailure::Spawn(io::ErrorKind::NotFound.into())),
            "hostcli is not installed. Install it from https://example.com, \
             then run `gitctl auth login git.acme.dev --provider gitlab`"
        );
        assert!(
            text(CliFailure::Spawn(io::ErrorKind::PermissionDenied.into()))
                .starts_with("cannot run hostcli: ")
        );
        assert_eq!(
            text(CliFailure::Timeout),
            "hostcli took too long to ask git.acme.dev. Check your connection to it and try again"
        );
        let not_json = serde_json::from_str::<()>("<html>").unwrap_err();
        let unreadable = text(CliFailure::Output(not_json));
        assert!(
            unreadable.starts_with("cannot read what hostcli printed: "),
            "{unreadable}"
        );
    }
}
