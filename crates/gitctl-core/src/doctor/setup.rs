//! Checking what gitctl needs to work in a root.

use super::{Check, CheckName, CheckResult};
use crate::config::Config;
use crate::git::{DEFAULT_TIMEOUT, Git, did_not_finish_text, git_error_line, git_failed_text};
use crate::host_projects::ListedSource;
use crate::progress::Progress;
use crate::provider::{self, ListError, Protocol};
use crate::remote_url::RemoteId;
use crate::root::Root;
use crate::source::Source;

/// The checks of a root. Each one that works returns what the next ones need.
pub(super) struct Setup<'a> {
    git: &'a dyn Git,
    root: &'a Root,
    checks: Vec<Check>,
}

impl<'a> Setup<'a> {
    pub(super) fn new(git: &'a dyn Git, root: &'a Root) -> Self {
        Self {
            git,
            root,
            checks: Vec::new(),
        }
    }

    pub(super) fn check_git(&mut self) -> bool {
        let version = self.run_git("--version", &["--version"]).map(|stdout| {
            let version = stdout.trim().trim_start_matches("git version ");
            // Some builds add their own name.
            version.split(' ').next().unwrap_or(version).to_owned()
        });
        self.add(CheckName::Git, version.map(|version| ((), version)))
            .is_some()
    }

    pub(super) fn check_config(&mut self) -> Option<Config> {
        let config = self.root.config();
        self.add(
            CheckName::Config,
            config
                .map(|config| {
                    let source = config.source.to_string();
                    (config, source)
                })
                .map_err(|error| error.to_string()),
        )
    }

    /// Checks the CLI of the host, and what it can list.
    pub(super) fn check_host<'s>(
        &mut self,
        source: &'s Source,
        on_progress: &(dyn Fn(Progress<'_>) + Sync),
    ) -> Option<ListedSource<'s>> {
        let provider = provider::provider_for(source.provider);
        let version = provider
            .version()
            .map_err(|failure| ListError::new(&*provider, source, failure).to_string());
        self.add(CheckName::Cli, version.map(|version| ((), version)))?;

        on_progress(Progress::Listing(source));
        let listed = ListedSource::ask(source)
            .map(|listed| {
                let repos = match listed.repo_count() {
                    1 => "1 repo".to_owned(),
                    count => format!("{count} repos"),
                };
                (listed, repos)
            })
            .map_err(|error| format!("{error}{}", error.advice_for_root()));
        self.add(CheckName::HostAccess, listed)
    }

    /// Checks that git can read one of the repos, the way sync clones them.
    pub(super) fn check_git_access(&mut self, listed: &ListedSource<'_>) {
        let Some((protocol, url)) = listed.url_to_try() else {
            self.skip(CheckName::GitAccess, "there is no repo to try it with");
            return;
        };
        let id = RemoteId::of(url);
        let (over, advice) = match protocol {
            Protocol::Ssh => ("SSH", "Check that your SSH key is loaded, and added to"),
            Protocol::Https => ("HTTPS", "Check the login that git has saved for"),
        };
        let access = self
            .git
            .run(
                self.root.path(),
                &["ls-remote", "--quiet", "--", url, "HEAD"],
            )
            .map_err(|error| did_not_finish_text(&error, "ls-remote", DEFAULT_TIMEOUT))
            .and_then(|output| {
                if output.success {
                    Ok(((), format!("over {over}")))
                } else {
                    let error = git_error_line(&output.stderr);
                    let error = error.trim_end_matches('.');
                    Err(format!(
                        "git cannot read {id} over {over}: {error}. {advice} {}",
                        id.host()
                    ))
                }
            });
        self.add(CheckName::GitAccess, access);
    }

    /// All checks. Those that were not reached are skipped.
    pub(super) fn finish(mut self) -> Vec<Check> {
        use CheckName::{Cli, Config, Git, GitAccess, HostAccess};
        let failed = self
            .checks
            .iter()
            .rfind(|check| check.result == CheckResult::Error)
            .map_or("", |check| check.name.code());
        let reason = format!("it needs {failed}");
        for name in [Git, Config, Cli, HostAccess, GitAccess] {
            if !self.checks.iter().any(|check| check.name == name) {
                self.skip(name, &reason);
            }
        }
        self.checks
    }

    fn run_git(&self, command: &str, args: &[&str]) -> Result<String, String> {
        let output = self
            .git
            .run(self.root.path(), args)
            .map_err(|error| did_not_finish_text(&error, command, DEFAULT_TIMEOUT))?;
        if output.success {
            Ok(output.stdout)
        } else {
            Err(git_failed_text(command, &output.stderr))
        }
    }

    /// Adds a check that ended with a value and a message, or with an error.
    fn add<T>(&mut self, name: CheckName, ended: Result<(T, String), String>) -> Option<T> {
        let (value, result, message) = match ended {
            Ok((value, message)) => (Some(value), CheckResult::Ok, message),
            Err(message) => (None, CheckResult::Error, message),
        };
        self.checks.push(Check {
            name,
            result,
            message,
        });
        value
    }

    fn skip(&mut self, name: CheckName, reason: &str) {
        self.checks.push(Check {
            name,
            result: CheckResult::Skipped,
            message: reason.to_owned(),
        });
    }
}
