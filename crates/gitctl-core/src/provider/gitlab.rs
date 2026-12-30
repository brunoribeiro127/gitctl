//! The GitLab provider, which lists projects through the user's `glab`.

use serde::Deserialize;

use crate::provider::{
    CliInfo, HostCli, ListFailure, Project, ProjectList, Protocol, Provider, SystemHostCli, encode,
    error_text, git_protocol, read_pages, read_repo,
};
use crate::source::{Group, Host};

/// GitLab, on `gitlab.com` or self-hosted.
pub(crate) struct GitLab<C> {
    cli: C,
}

impl GitLab<SystemHostCli> {
    /// GitLab through the `glab` found on `PATH`.
    pub(crate) fn new() -> Self {
        Self {
            cli: SystemHostCli {
                program: "glab",
                // Its messages are quoted in errors, without colors.
                env: &[("NO_COLOR", "1"), ("GLAB_CHECK_UPDATE", "false")],
            },
        }
    }
}

impl<C: HostCli> Provider for GitLab<C> {
    fn cli_info(&self) -> CliInfo {
        CliInfo {
            program: "glab",
            website: "https://gitlab.com/gitlab-org/cli",
        }
    }

    fn list(&self, host: &Host, group: Option<&Group>) -> Result<ProjectList, ListFailure> {
        // Without a login, GitLab lists the public projects of a group and says
        // nothing about the others, so the login is checked first.
        let login = self
            .cli
            .run(&["api", "user", "--hostname", host.as_str()])?;
        if !login.success {
            return Err(ListFailure::Access(error_text("glab", &login.stderr)));
        }

        // Sorted by ID, so a project created meanwhile does not shift the pages.
        let endpoint = match group {
            Some(group) => format!(
                "groups/{}/projects?include_subgroups=true&with_shared=false&order_by=id&sort=asc&per_page=100",
                group.as_str().replace('/', "%2F")
            ),
            // GitLab refuses to number the pages of more than 50,000 projects, so
            // each page is asked for by the last ID of the one before.
            None => "projects?pagination=keyset&order_by=id&sort=asc&per_page=100".to_owned(),
        };
        let output =
            self.cli
                .run(&["api", &endpoint, "--paginate", "--hostname", host.as_str()])?;
        if !output.success {
            return Err(ListFailure::Group(error_text("glab", &output.stderr)));
        }
        read_projects(&output.stdout).map_err(ListFailure::Output)
    }

    fn find(&self, host: &Host, path: &str) -> Result<Option<String>, String> {
        let endpoint = format!("projects/{}", encode(path));
        let project = read_repo::<GitLabProject>(&self.cli, "glab", host, &endpoint)?;
        // A project gets another name when it is scheduled for deletion.
        Ok(project
            .filter(|project| !project.is_being_deleted())
            .map(|project| project.path_with_namespace))
    }

    fn protocol(&self, host: &Host) -> Result<Protocol, ListFailure> {
        git_protocol(&self.cli, "glab", host)
    }
}

/// A project in the answer of GitLab.
#[derive(Deserialize)]
struct GitLabProject {
    path_with_namespace: String,
    archived: bool,
    namespace: Option<Namespace>,
    ssh_url_to_repo: Option<String>,
    http_url_to_repo: Option<String>,
    // GitLab is renaming the first to the second. Both are missing on
    // instances without delayed deletion.
    marked_for_deletion_at: Option<String>,
    marked_for_deletion_on: Option<String>,
}

/// What a project belongs to.
#[derive(Deserialize)]
struct Namespace {
    kind: String,
}

impl GitLabProject {
    fn is_being_deleted(&self) -> bool {
        self.marked_for_deletion_at.is_some() || self.marked_for_deletion_on.is_some()
    }

    /// Whether it belongs to a person instead of a group. The list of a group has
    /// none of these.
    fn is_personal(&self) -> bool {
        self.namespace
            .as_ref()
            .is_some_and(|namespace| namespace.kind == "user")
    }
}

/// The projects of groups in what `glab` printed.
fn read_projects(pages: &str) -> Result<ProjectList, serde_json::Error> {
    let projects = read_pages::<GitLabProject>(pages)?
        .into_iter()
        .filter(|project| !project.is_being_deleted() && !project.is_personal())
        .map(|project| Project {
            path: project.path_with_namespace,
            archived: project.archived,
            // A missing URL is refused like any other that is not valid.
            ssh_url: project.ssh_url_to_repo.unwrap_or_default(),
            https_url: project.http_url_to_repo.unwrap_or_default(),
        })
        .collect();
    Ok(ProjectList { projects })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testing::{FakeCli, output};

    fn list(cli: &FakeCli) -> Result<ProjectList, ListFailure> {
        GitLab { cli }.list(
            &"git.acme.dev".parse().unwrap(),
            Some(&"acme/platform".parse().unwrap()),
        )
    }

    #[test]
    fn reads_every_page_without_the_projects_scheduled_for_deletion() {
        let glab = FakeCli::new(vec![
            output(true, "{}", ""),
            output(
                true,
                r#"[{"path_with_namespace":"acme/platform/api","archived":false,
                     "ssh_url_to_repo":"git@git.acme.dev:acme/platform/api.git",
                     "http_url_to_repo":"https://git.acme.dev/acme/platform/api.git",
                     "forked_from_project":{"id":1}}]
                   [{"path_with_namespace":"acme/platform/old","archived":true,"marked_for_deletion_on":null},
                    {"path_with_namespace":"acme/platform/x","archived":false,"marked_for_deletion_on":"2026-12-01"},
                    {"path_with_namespace":"acme/platform/y","archived":true,"marked_for_deletion_at":"2026-12-01"}][]"#,
                "",
            ),
        ]);
        let listing = list(&glab).unwrap();
        assert_eq!((listing.repos(), listing.archived()), (1, 1));
        assert_eq!(
            listing.projects,
            [
                Project {
                    path: "acme/platform/api".to_owned(),
                    archived: false,
                    ssh_url: "git@git.acme.dev:acme/platform/api.git".to_owned(),
                    https_url: "https://git.acme.dev/acme/platform/api.git".to_owned(),
                },
                Project {
                    path: "acme/platform/old".to_owned(),
                    archived: true,
                    ssh_url: String::new(),
                    https_url: String::new(),
                },
            ]
        );
        assert_eq!(
            glab.calls(),
            [
                "api user --hostname git.acme.dev",
                "api groups/acme%2Fplatform/projects?include_subgroups=true&with_shared=false&order_by=id&sort=asc&per_page=100 --paginate --hostname git.acme.dev",
            ]
        );
    }

    #[test]
    fn a_whole_host_has_the_projects_of_groups_but_not_of_people() {
        let glab = FakeCli::new(vec![
            output(true, "{}", ""),
            output(
                true,
                r#"[{"path_with_namespace":"platform/web","archived":false,"namespace":{"kind":"group"}}]
                   [{"path_with_namespace":"ana/web","archived":false,"namespace":{"kind":"user"}}]"#,
                "",
            ),
        ]);
        let listing = GitLab { cli: &glab }
            .list(&"git.acme.dev".parse().unwrap(), None)
            .unwrap();
        assert_eq!(listing.projects.len(), 1);
        assert_eq!(listing.projects[0].path, "platform/web");
        assert_eq!(
            glab.calls()[1],
            "api projects?pagination=keyset&order_by=id&sort=asc&per_page=100 --paginate --hostname git.acme.dev"
        );
    }

    #[test]
    fn the_protocol_is_the_one_set_in_glab() {
        let protocol = |response| {
            let glab = FakeCli::new(vec![response]);
            GitLab { cli: &glab }.protocol(&"git.acme.dev".parse().unwrap())
        };
        assert_eq!(protocol(output(true, "ssh\n", "")).unwrap(), Protocol::Ssh);
        assert_eq!(
            protocol(output(true, "https\n", "")).unwrap(),
            Protocol::Https
        );
        for response in [
            output(true, "", ""),
            output(true, "ftp\n", ""),
            output(false, "", "ERROR"),
        ] {
            assert!(matches!(protocol(response), Err(ListFailure::Protocol(_))));
        }
    }

    #[test]
    fn an_empty_group_has_no_repos() {
        let glab = FakeCli::new(vec![output(true, "{}", ""), output(true, "[]", "")]);
        assert_eq!(list(&glab).unwrap(), ProjectList::default());
    }

    #[test]
    fn a_failed_login_stops_before_listing() {
        let glab = FakeCli::new(vec![output(
            false,
            "",
            "glab: 401 Unauthorized (HTTP 401)\n",
        )]);
        let result = list(&glab);
        assert!(
            matches!(&result, Err(ListFailure::Access(text)) if text == "401 Unauthorized (HTTP 401)"),
            "{result:?}"
        );
        assert_eq!(glab.calls().len(), 1);
    }

    #[test]
    fn a_list_that_is_cut_short_is_an_error() {
        let failed = FakeCli::new(vec![
            output(true, "{}", ""),
            output(
                false,
                r#"[{"path_with_namespace":"acme/a","archived":false}]"#,
                "glab: 502 Bad Gateway",
            ),
        ]);
        assert!(matches!(list(&failed), Err(ListFailure::Group(_))));

        for printed in [
            "",
            r#"[{"path_with_namespace":"acme/a","archived":false}][{"archi"#,
            r#"{"message":"no"}"#,
        ] {
            let glab = FakeCli::new(vec![output(true, "{}", ""), output(true, printed, "")]);
            assert!(
                matches!(list(&glab), Err(ListFailure::Output(_))),
                "{printed}"
            );
        }
    }
}
