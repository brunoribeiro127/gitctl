//! The GitLab provider, which lists groups through the user's `glab`.

use serde::Deserialize;

use crate::provider::{CliInfo, HostCli, ListFailure, Listing, Provider, SystemHostCli};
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

    fn list(&self, host: &Host, group: &Group) -> Result<Listing, ListFailure> {
        // Without a login, GitLab lists the public projects of a group and says
        // nothing about the others, so the login is checked first.
        let login = self
            .cli
            .run(&["api", "user", "--hostname", host.as_str()])?;
        if !login.success {
            return Err(ListFailure::Access(error_text(&login.stderr)));
        }

        // Sorted by ID, so a project created meanwhile does not shift the pages.
        let endpoint = format!(
            "groups/{}/projects?include_subgroups=true&with_shared=false&order_by=id&sort=asc&per_page=100",
            group.as_str().replace('/', "%2F")
        );
        let output =
            self.cli
                .run(&["api", &endpoint, "--paginate", "--hostname", host.as_str()])?;
        if !output.success {
            return Err(ListFailure::Group(error_text(&output.stderr)));
        }
        count_projects(&output.stdout).map_err(ListFailure::Output)
    }
}

#[derive(Deserialize)]
struct Project {
    archived: bool,
    // GitLab is renaming the first to the second. Both are missing on
    // instances without delayed deletion.
    marked_for_deletion_at: Option<String>,
    marked_for_deletion_on: Option<String>,
}

/// Counts the projects in what `glab` printed: one JSON array per page.
fn count_projects(pages: &str) -> Result<Listing, serde_json::Error> {
    let mut listing = Listing::default();
    let mut read_any = false;
    for page in serde_json::Deserializer::from_str(pages).into_iter::<Vec<Project>>() {
        read_any = true;
        for project in page? {
            if project.marked_for_deletion_at.is_some() || project.marked_for_deletion_on.is_some()
            {
                continue;
            }
            if project.archived {
                listing.archived += 1;
            } else {
                listing.repos += 1;
            }
        }
    }
    if read_any {
        Ok(listing)
    } else {
        // An empty group is an empty array, so no output at all is a failure.
        Err(serde::de::Error::custom("no output"))
    }
}

/// What `glab` said went wrong, on one line and without its `ERROR` banner.
/// Part of it can come from the host, so control characters are dropped.
fn error_text(stderr: &str) -> String {
    let text = stderr
        .lines()
        .map(str::trim)
        .filter(|line| *line != "ERROR")
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
        .replace(char::is_control, "");
    let text = text.strip_prefix("glab: ").unwrap_or(&text);
    if text.is_empty() {
        "no details from glab".to_owned()
    } else {
        text.trim_end_matches('.').to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::process::{Output, RunError};

    /// Answers each call with the next response and records the arguments.
    struct FakeGlab {
        responses: Mutex<Vec<Output>>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeGlab {
        fn new(mut responses: Vec<Output>) -> Self {
            responses.reverse();
            Self {
                responses: Mutex::new(responses),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn list(&self) -> Result<Listing, ListFailure> {
            GitLab { cli: self }.list(
                &"git.acme.dev".parse().unwrap(),
                &"acme/platform".parse().unwrap(),
            )
        }
    }

    impl HostCli for &FakeGlab {
        fn run(&self, args: &[&str]) -> Result<Output, RunError> {
            self.calls.lock().unwrap().push(args.join(" "));
            Ok(self.responses.lock().unwrap().pop().unwrap())
        }
    }

    fn output(success: bool, stdout: &str, stderr: &str) -> Output {
        Output {
            success,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }
    }

    #[test]
    fn counts_every_page_and_leaves_out_archived_and_deleted_projects() {
        let glab = FakeGlab::new(vec![
            output(true, "{}", ""),
            output(
                true,
                r#"[{"archived":false,"forked_from_project":{"id":1}},{"archived":true}]
                   [{"archived":false,"marked_for_deletion_on":null},
                    {"archived":false,"marked_for_deletion_on":"2026-12-01"},
                    {"archived":true,"marked_for_deletion_at":"2026-12-01"}][]"#,
                "",
            ),
        ]);
        assert_eq!(
            glab.list().unwrap(),
            Listing {
                repos: 2,
                archived: 1
            }
        );
        assert_eq!(
            *glab.calls.lock().unwrap(),
            [
                "api user --hostname git.acme.dev",
                "api groups/acme%2Fplatform/projects?include_subgroups=true&with_shared=false&order_by=id&sort=asc&per_page=100 --paginate --hostname git.acme.dev",
            ]
        );
    }

    #[test]
    fn an_empty_group_has_no_repos() {
        let glab = FakeGlab::new(vec![output(true, "{}", ""), output(true, "[]", "")]);
        assert_eq!(glab.list().unwrap(), Listing::default());
    }

    #[test]
    fn a_failed_login_stops_before_listing() {
        let glab = FakeGlab::new(vec![output(
            false,
            "",
            "glab: 401 Unauthorized (HTTP 401)\n",
        )]);
        let result = glab.list();
        assert!(
            matches!(&result, Err(ListFailure::Access(text)) if text == "401 Unauthorized (HTTP 401)"),
            "{result:?}"
        );
        assert_eq!(glab.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_list_that_is_cut_short_is_an_error() {
        let failed = FakeGlab::new(vec![
            output(true, "{}", ""),
            output(false, r#"[{"archived":false}]"#, "glab: 502 Bad Gateway"),
        ]);
        assert!(matches!(failed.list(), Err(ListFailure::Group(_))));

        for printed in ["", r#"[{"archived":false}][{"archi"#, r#"{"message":"no"}"#] {
            let glab = FakeGlab::new(vec![output(true, "{}", ""), output(true, printed, "")]);
            assert!(
                matches!(glab.list(), Err(ListFailure::Output(_))),
                "{printed}"
            );
        }
    }

    #[test]
    fn error_text_is_one_clean_line() {
        assert_eq!(
            error_text("\n   ERROR  \n\n  Get \"https://x\": no\n  such host.   \n\n"),
            "Get \"https://x\": no such host"
        );
        assert_eq!(error_text("glab: \u{1b}[31mbad"), "[31mbad");
        assert_eq!(error_text(""), "no details from glab");
    }
}
