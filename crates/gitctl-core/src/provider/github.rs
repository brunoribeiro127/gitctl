//! The GitHub provider, which lists organizations and personal accounts through
//! the user's `gh`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::provider::{
    CliInfo, HostCli, ListFailure, MergedRequest, Project, ProjectList, Protocol, Provider,
    SystemHostCli, ask, cli_version, encode, error_text, git_protocol, read_pages, read_repo,
};
use crate::source::{Group, Host, InvalidName};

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

    /// Adds the repos of an organization or a personal account to `projects`.
    fn add_account(
        &self,
        host: &Host,
        account: &Group,
        projects: &mut BTreeMap<String, Project>,
    ) -> Result<(), ListFailure> {
        let endpoints = match self.account_kind(host, account)? {
            AccountKind::Organization => vec![organization_repos(account)],
            // The list of an account has only its public repos. The private ones
            // are among those of the user, who owns them or was given access.
            AccountKind::Personal => vec![
                format!("users/{}/repos?type=owner&{PAGES}", in_endpoint(account)),
                format!("user/repos?affiliation=owner,collaborator&{PAGES}"),
            ],
        };
        self.add_repos(host, account, &endpoints, projects)
    }

    /// Adds the repos of `owner` that are in the lists at `endpoints`.
    fn add_repos(
        &self,
        host: &Host,
        owner: &Group,
        endpoints: &[String],
        projects: &mut BTreeMap<String, Project>,
    ) -> Result<(), ListFailure> {
        for endpoint in endpoints {
            for repo in self.read::<GitHubRepo>(host, endpoint)? {
                if !repo.owner.login.eq_ignore_ascii_case(owner.as_str()) {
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
        Ok(())
    }

    fn account_kind(&self, host: &Host, account: &Group) -> Result<AccountKind, ListFailure> {
        let endpoint = format!("users/{}", in_endpoint(account));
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

/// The endpoint with the repos of an organization.
fn organization_repos(organization: &Group) -> String {
    format!("orgs/{}/repos?type=all&{PAGES}", in_endpoint(organization))
}

/// The name of an account as part of an endpoint.
fn in_endpoint(account: &Group) -> String {
    account.as_str().replace('/', "%2F")
}

impl<C: HostCli> Provider for GitHub<C> {
    fn cli_info(&self) -> CliInfo {
        CliInfo {
            program: "gh",
            website: "https://cli.github.com",
        }
    }

    fn list(&self, host: &Host, group: Option<&Group>) -> Result<ProjectList, ListFailure> {
        // Checked first, to tell a login that does not work from a group that
        // cannot be read.
        let login = self
            .cli
            .run(&["api", "user", "--hostname", host.as_str()])?;
        if !login.success {
            return Err(ListFailure::Access(error_text("gh", &login.stderr)));
        }

        // By path, since a repo can be in more than one list.
        let mut projects = BTreeMap::new();
        if let Some(group) = group {
            self.add_account(host, group, &mut projects)?;
        } else {
            for organization in self.read::<Owner>(host, "organizations?per_page=100")? {
                let login = organization.login;
                let failed = |detail| {
                    let login = login.replace(char::is_control, "?");
                    ListFailure::Group(format!("the organization {login}: {detail}"))
                };
                // It becomes part of an endpoint, so it is checked first (P-11).
                let group = login
                    .parse()
                    .map_err(|error: InvalidName| failed(error.to_string()))?;
                self.add_repos(host, &group, &[organization_repos(&group)], &mut projects)
                    .map_err(|failure| match failure {
                        ListFailure::Group(detail) => failed(detail),
                        other => other,
                    })?;
            }
        }
        Ok(ProjectList {
            projects: projects.into_values().collect(),
        })
    }

    fn find(&self, host: &Host, path: &str) -> Result<Option<String>, String> {
        let Some(endpoint) = repo_endpoint(path) else {
            return Ok(None);
        };
        let repo = read_repo::<RepoName>(&self.cli, "gh", host, &endpoint)?;
        Ok(repo.map(|repo| repo.full_name))
    }

    fn merged_requests(
        &self,
        host: &Host,
        path: &str,
        commit: &str,
    ) -> Result<Vec<MergedRequest>, String> {
        let Some(repo) = repo_endpoint(path) else {
            return Ok(Vec::new());
        };
        let endpoint = format!("{repo}/commits/{commit}/pulls?per_page=100");
        let mut merged: Vec<_> = match ask::<Vec<PullRequest>>(&self.cli, "gh", host, &endpoint) {
            Ok(requests) => requests
                .into_iter()
                .filter(|request| request.merged_at.is_some())
                .collect(),
            // GitHub does not know the commit.
            Err(error) if error.contains("HTTP 422") => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        if merged.iter().any(|request| !request.is_into(path)) {
            // Either this is a fork, and they are into the repo it was forked from, or
            // it was renamed.
            let current = self.find(host, path)?.unwrap_or_default();
            merged.retain(|request| request.is_into(&current));
        }
        Ok(merged
            .into_iter()
            .map(|request| MergedRequest {
                name: format!("#{}", request.number),
                url: request.html_url,
                target_branch: request.base.branch,
                last_commit: request.head.sha,
            })
            .collect())
    }

    fn version(&self) -> Result<String, ListFailure> {
        cli_version(&self.cli, "gh")
    }

    fn protocol(&self, host: &Host) -> Result<Protocol, ListFailure> {
        git_protocol(&self.cli, "gh", host)
    }
}

/// The endpoint of the repo at `path`. None if it cannot be one: it would be another
/// endpoint.
fn repo_endpoint(path: &str) -> Option<String> {
    let (owner, name) = path.split_once('/')?;
    let is_valid = |part: &str| !matches!(part, "" | "." | "..");
    (is_valid(owner) && is_valid(name)).then(|| format!("repos/{}/{}", encode(owner), encode(name)))
}

/// A pull request in the answer of GitHub.
#[derive(Deserialize)]
struct PullRequest {
    number: u64,
    html_url: String,
    merged_at: Option<String>,
    base: Base,
    head: Head,
}

impl PullRequest {
    /// Whether it is into a branch of the repo at `path`.
    fn is_into(&self, path: &str) -> bool {
        self.base.repo.full_name.eq_ignore_ascii_case(path)
    }
}

/// What a pull request is merged into.
#[derive(Deserialize)]
struct Base {
    #[serde(rename = "ref")]
    branch: String,
    repo: RepoName,
}

/// What a pull request merges.
#[derive(Deserialize)]
struct Head {
    sha: String,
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

/// Where a repo is now, in the answer of GitHub.
#[derive(Deserialize)]
struct RepoName {
    full_name: String,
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
        GitHub { cli }.list(
            &"github.com".parse().unwrap(),
            Some(&account.parse().unwrap()),
        )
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

    #[test]
    fn a_repo_is_found_by_an_old_name() {
        let cli = FakeCli::new(vec![output(true, &repo("Acme/new"), "")]);
        let host = "github.com".parse().unwrap();
        let find = |path| GitHub { cli: &cli }.find(&host, path);
        assert_eq!(find("acme/o?d"), Ok(Some("Acme/new".to_owned())));
        // These cannot be repos, so GitHub is not asked.
        for path in ["", "acme", "acme/", "/old", "../user", "acme/.."] {
            assert_eq!(find(path), Ok(None), "{path}");
        }
        assert_eq!(cli.calls(), ["api repos/acme/o%3Fd --hostname github.com"]);
    }

    #[test]
    fn merged_requests_are_found_by_a_commit() {
        let find = |path: &str, responses| {
            let cli = FakeCli::new(responses);
            let host = "github.com".parse().unwrap();
            let found = GitHub { cli: &cli }.merged_requests(&host, path, "12ab");
            let found = found.map(|requests| {
                requests
                    .into_iter()
                    .map(|request| request.name)
                    .collect::<Vec<_>>()
            });
            (found, cli.calls())
        };
        let requests = || {
            let request = |number: u64, merged_at: &str| {
                format!(
                    r#"{{"number":{number},"html_url":"https://x","merged_at":{merged_at},
                        "base":{{"ref":"main","repo":{{"full_name":"Acme/new"}}}},"head":{{"sha":"12ab"}}}}"#
                )
            };
            let requests = [request(1, "null"), request(2, r#""2026-12-01""#)].join(",");
            output(true, &format!("[{requests}]"), "")
        };
        let merged = Ok(vec!["#2".to_owned()]);

        let (found, calls) = find("acme/new", vec![requests()]);
        assert_eq!(found, merged);
        assert_eq!(
            calls,
            ["api repos/acme/new/commits/12ab/pulls?per_page=100 --hostname github.com"]
        );
        // A clone with the old name of the repo, and a fork of it.
        for (path, now, expected) in [
            ("acme/old", "Acme/new", merged),
            ("ana/new", "ana/new", Ok(Vec::new())),
        ] {
            let (found, calls) = find(path, vec![requests(), output(true, &repo(now), "")]);
            assert_eq!(found, expected);
            assert_eq!(calls[1], format!("api repos/{path} --hostname github.com"));
        }

        let failed = |stderr| find("acme/new", vec![output(false, "", stderr)]).0;
        assert_eq!(
            failed("gh: No commit found for SHA: 12ab (HTTP 422)"),
            Ok(Vec::new())
        );
        assert_eq!(
            failed("gh: Not Found (HTTP 404)"),
            Err("Not Found (HTTP 404)".to_owned())
        );
        assert_eq!(find("acme", Vec::new()), (Ok(Vec::new()), Vec::new()));
    }

    #[test]
    fn a_whole_host_has_the_repos_of_every_organization() {
        let whole_host =
            |cli: &FakeCli| GitHub { cli }.list(&"github.acme.dev".parse().unwrap(), None);
        let organizations = |names: &str| vec![output(true, "{}", ""), output(true, names, "")];

        let mut responses = organizations(r#"[{"login":"data"}][{"login":"platform"}]"#);
        responses.push(output(true, &format!("[{}]", repo("data/web")), ""));
        responses.push(output(true, &format!("[{}]", repo("platform/web")), ""));
        let cli = FakeCli::new(responses);
        assert_eq!(
            paths(&whole_host(&cli).unwrap()),
            ["data/web", "platform/web"]
        );
        assert_eq!(
            cli.calls()[1],
            "api organizations?per_page=100 --paginate --hostname github.acme.dev"
        );

        let mut responses = organizations(r#"[{"login":"data"},{"login":"platform"}]"#);
        responses.push(output(true, "[]", ""));
        responses.push(output(false, "", "gh: Forbidden (HTTP 403)"));
        let result = whole_host(&FakeCli::new(responses));
        assert!(
            matches!(&result, Err(ListFailure::Group(text)) if text == "the organization platform: Forbidden (HTTP 403)"),
            "{result:?}"
        );

        let mut responses = organizations(r#"[{"login":"data"}]"#);
        responses.push(output(true, "not a list", ""));
        let result = whole_host(&FakeCli::new(responses));
        assert!(matches!(result, Err(ListFailure::Output(_))), "{result:?}");

        // Nothing is asked with a name that could change the request.
        let result = whole_host(&FakeCli::new(organizations(r#"[{"login":"../user?x"}]"#)));
        assert!(matches!(result, Err(ListFailure::Group(_))), "{result:?}");
    }
}
