//! The GitHub provider, which lists organizations and personal accounts through
//! the user's `gh`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::provider::{
    CliInfo, HostCli, ListFailure, Project, ProjectList, Protocol, Provider, SystemHostCli,
    error_text, git_protocol, read_pages,
};
use crate::source::{Group, Host};

/// What the lists have in common. Sorted by age, so a repo created meanwhile
/// does not shift the pages.
const PAGES: &str = "sort=created&direction=asc&per_page=100";

/// GitHub, on `github.com` or a company's own.
pub(crate) struct GitHub<C> {
    cli: C,
}

impl GitHub<SystemHostCli> {
    /// GitHub through the `gh` found on `PATH`.
    pub(crate) fn new() -> Self {
        Self {
            cli: SystemHostCli {
                program: "gh",
                // Its messages are quoted in errors, without colors.
                env: &[
                    ("NO_COLOR", "1"),
                    ("GH_PROMPT_DISABLED", "1"),
                    ("GH_NO_UPDATE_NOTIFIER", "1"),
                ],
            },
        }
    }
}

impl<C: HostCli> GitHub<C> {
    /// Reads one endpoint of the API to the end.
    fn read<T: for<'de> Deserialize<'de>>(
        &self,
        host: &Host,
        endpoint: &str,
    ) -> Result<Vec<T>, ListFailure> {
        let output = self
            .cli
            .run(&["api", endpoint, "--paginate", "--hostname", host.as_str()])?;
        if !output.success {
            return Err(ListFailure::Group(error_text("gh", &output.stderr)));
        }
        read_pages(&output.stdout).map_err(ListFailure::Output)
    }

    fn account_kind(&self, host: &Host, account: &str) -> Result<AccountKind, ListFailure> {
        let endpoint = format!("users/{account}");
        let output = self
            .cli
            .run(&["api", &endpoint, "--hostname", host.as_str()])?;
        if !output.success {
            return Err(ListFailure::Group(error_text("gh", &output.stderr)));
        }
        serde_json::from_str::<Account>(&output.stdout)
            .map(|account| account.kind)
            .map_err(ListFailure::Output)
    }
}

impl<C: HostCli> Provider for GitHub<C> {
    fn cli_info(&self) -> CliInfo {
        CliInfo {
            program: "gh",
            website: "https://cli.github.com",
        }
    }

    fn list(&self, host: &Host, group: &Group) -> Result<ProjectList, ListFailure> {
        // Checked first, to tell a login that does not work from a group that
        // cannot be read.
        let login = self
            .cli
            .run(&["api", "user", "--hostname", host.as_str()])?;
        if !login.success {
            return Err(ListFailure::Access(error_text("gh", &login.stderr)));
        }

        let account = group.as_str().replace('/', "%2F");
        let endpoints = match self.account_kind(host, &account)? {
            AccountKind::Organization => vec![format!("orgs/{account}/repos?type=all&{PAGES}")],
            // The list of an account has only its public repos. The private ones
            // are among those of the user, who owns them or was given access.
            AccountKind::Personal => vec![
                format!("users/{account}/repos?type=owner&{PAGES}"),
                format!("user/repos?affiliation=owner,collaborator&{PAGES}"),
            ],
        };

        // By path, since a repo can be in both lists.
        let mut projects = BTreeMap::new();
        for endpoint in endpoints {
            for repo in self.read::<GitHubRepo>(host, &endpoint)? {
                if !repo.owner.login.eq_ignore_ascii_case(group.as_str()) {
                    continue;
                }
                projects.insert(
                    repo.full_name.clone(),
                    Project {
                        path: repo.full_name,
                        archived: repo.archived,
                        // A missing URL is refused like any other that is not valid.
                        ssh_url: repo.ssh_url.unwrap_or_default(),
                        https_url: repo.clone_url.unwrap_or_default(),
                    },
                );
            }
        }
        Ok(ProjectList {
            projects: projects.into_values().collect(),
        })
    }

    fn protocol(&self, host: &Host) -> Result<Protocol, ListFailure> {
        git_protocol(&self.cli, "gh", host)
    }
}

/// An organization or a person, in the answer of GitHub.
#[derive(Deserialize)]
struct Account {
    #[serde(rename = "type")]
    kind: AccountKind,
}

#[derive(Clone, Copy, Debug, Deserialize)]
enum AccountKind {
    Organization,
    /// GitHub has more names for these, e.g. for accounts a company manages.
    #[serde(other)]
    Personal,
}

/// A repo in the answer of GitHub.
#[derive(Deserialize)]
struct GitHubRepo {
    full_name: String,
    owner: Owner,
    archived: bool,
    ssh_url: Option<String>,
    clone_url: Option<String>,
}

#[derive(Deserialize)]
struct Owner {
    login: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testing::{FakeCli, output};

    fn list(cli: &FakeCli, account: &str) -> Result<ProjectList, ListFailure> {
        GitHub { cli }.list(&"github.com".parse().unwrap(), &account.parse().unwrap())
    }

    fn repo(path: &str) -> String {
        let owner = path.split('/').next().unwrap();
        format!(
            r#"{{"full_name":"{path}","owner":{{"login":"{owner}"}},"archived":false,
                "ssh_url":"git@github.com:{path}.git","clone_url":"https://github.com/{path}.git"}}"#
        )
    }

    fn paths(list: &ProjectList) -> Vec<&str> {
        list.projects
            .iter()
            .map(|project| project.path.as_str())
            .collect()
    }

    #[test]
    fn an_organization_is_listed_page_by_page() {
        let cli = FakeCli::new(vec![
            output(true, "{}", ""),
            output(true, r#"{"type":"Organization"}"#, ""),
            // Older versions of gh print one array per page.
            output(
                true,
                &format!("[{}][{}]", repo("Acme/web"), repo("Acme/.github")),
                "",
            ),
        ]);
        let found = list(&cli, "acme").unwrap();
        assert_eq!(paths(&found), ["Acme/.github", "Acme/web"]);
        assert_eq!(found.projects[1].ssh_url, "git@github.com:Acme/web.git");
        assert_eq!(
            found.projects[1].https_url,
            "https://github.com/Acme/web.git"
        );
        assert_eq!(
            cli.calls(),
            [
                "api user --hostname github.com",
                "api users/acme --hostname github.com",
                "api orgs/acme/repos?type=all&sort=created&direction=asc&per_page=100 --paginate --hostname github.com",
            ]
        );
    }

    #[test]
    fn a_personal_account_has_its_public_repos_and_the_private_ones_of_the_login() {
        let cli = FakeCli::new(vec![
            output(true, "{}", ""),
            output(true, r#"{"type":"User"}"#, ""),
            output(true, &format!("[{}]", repo("ana/public")), ""),
            output(
                true,
                &format!(
                    "[{},{},{}]",
                    repo("ana/public"),
                    repo("ana/private"),
                    repo("me/mine")
                ),
                "",
            ),
        ]);
        assert_eq!(
            paths(&list(&cli, "ana").unwrap()),
            ["ana/private", "ana/public"]
        );
    }

    #[test]
    fn a_failure_at_any_step_is_an_error() {
        let user = || output(true, "{}", "");
        let personal = || output(true, r#"{"type":"User"}"#, "");
        let failed = || output(false, "", "gh: Not Found (HTTP 404)");

        let result = list(&FakeCli::new(vec![failed()]), "ana");
        assert!(matches!(result, Err(ListFailure::Access(_))));
        for responses in [
            vec![user(), failed()],
            vec![user(), personal(), failed()],
            vec![user(), personal(), output(true, "[]", ""), failed()],
        ] {
            let result = list(&FakeCli::new(responses), "ana");
            assert!(
                matches!(&result, Err(ListFailure::Group(text)) if text == "Not Found (HTTP 404)"),
                "{result:?}"
            );
        }
        let result = list(
            &FakeCli::new(vec![user(), personal(), output(true, "", "")]),
            "ana",
        );
        assert!(matches!(result, Err(ListFailure::Output(_))));
    }
}
