//! Tests for `gitctl list`. Each test names the acceptance criterion it
//! checks in its doc comment.

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions also fail the test on a broken setup"
)]

#[expect(dead_code, reason = "the tests of init and sync need the rest")]
mod common;
#[expect(dead_code, reason = "only the tests of sync need all of it")]
mod sandbox;

use std::fs;

use sandbox::{Sandbox, archived, project};

/// The repos of a run with the outcome `code`.
fn with_code(run: &sandbox::Run, code: &str) -> Vec<String> {
    run.outcomes()
        .into_iter()
        .filter(|(_, (outcome, _))| outcome == code)
        .map(|(repo, _)| repo)
        .collect()
}

/// STATUS-009, STATUS-010, STATUS-012, STATUS-017, STATUS-018
#[test]
fn list_shows_what_is_on_disk() {
    let sandbox = Sandbox::with_projects(&[project("acme/web"), project("acme/missing")]);
    for path in ["web", "ana/notes", "legacy/api"] {
        sandbox.repo(path);
    }
    sandbox.configure("exclude = [\"legacy/*\"]");
    let expected = "ana/notes    cloned\n\
         legacy/api   excluded\n\
         web          cloned\n\
         3 repos: 2 cloned, 1 excluded\n";
    for command in ["list", "ls"] {
        for folder in ["root", "root/ana"] {
            let run = sandbox.gitctl_in(&sandbox.path(folder), &[command]);
            assert_eq!(run.code, 0);
            assert_eq!(run.stdout, expected);
        }
    }
    assert_eq!(
        sandbox.gitctl(&["list", "-q"]).stdout,
        "3 repos: 2 cloned, 1 excluded\n"
    );
    let selected = &["-o", "json", "ls", "--include", "*/*", "--exclude", "ana/*"];
    assert_eq!(sandbox.gitctl(selected).repos(), ["legacy/api"]);
    assert_eq!(sandbox.glab_calls(), "");

    fs::remove_dir_all(sandbox.path("root/.gitctl")).unwrap();
    let run = sandbox.gitctl_in(&sandbox.path("root/legacy"), &["list"]);
    assert_eq!(run.stdout, "api   cloned\n1 repo: 1 cloned\n");
}

/// STATUS-010, STATUS-013, STATUS-015, STATUS-016
#[test]
fn list_remote_says_where_each_repo_of_the_group_is() {
    let sandbox = Sandbox::with_projects(&[
        project("acme/data/etl"),
        project("acme/moved"),
        project("acme/platform/api"),
        archived("acme/platform/named"),
        archived("acme/platform/old"),
        archived("acme/platform/retired"),
        project("acme/sandbox/demo"),
        project("acme/sandbox/local"),
    ]);
    for name in ["data/etl", "moved", "platform/named"] {
        sandbox.remote(&format!("acme/{name}"), "main");
    }
    for path in ["platform/api", "platform/retired", "sandbox/local", "mine"] {
        sandbox.repo(path);
    }
    let url = "git@gitlab.com:acme/moved.git";
    sandbox.git(&sandbox.root(), &["clone", "--quiet", url, "elsewhere"]);
    sandbox.configure("include = [\"**\", \"platform/named\"]\nexclude = [\"sandbox/*\"]");

    let run = sandbox.gitctl(&["list", "--remote"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let summary = "9 repos: 2 missing, 3 cloned, 1 archived, 2 excluded, 1 not-listed\n";
    assert_eq!(
        run.stdout,
        format!(
            "data/etl           missing\n\
             mine               not-listed   no origin\n\
             moved              cloned       at elsewhere\n\
             platform/api       cloned\n\
             platform/named     missing\n\
             platform/old       archived\n\
             platform/retired   cloned       archived on the host\n\
             sandbox/demo       excluded\n\
             sandbox/local      excluded     on disk\n\
             {summary}"
        )
    );
    assert_eq!(
        sandbox.gitctl(&["list", "--remote", "-q"]).stdout,
        format!("data/etl         missing\nplatform/named   missing\n{summary}")
    );

    let run = sandbox.gitctl(&["-o", "json", "list", "--remote"]);
    let missing = with_code(&run, "missing");
    assert_eq!(missing, ["data/etl", "platform/named"]);
    assert_eq!(with_code(&sandbox.sync(&[]), "cloned"), missing);
}

/// STATUS-012, STATUS-013
#[test]
fn list_remote_names_an_archived_repo_the_flags_ask_for() {
    let sandbox = Sandbox::with_projects(&[archived("acme/old"), project("acme/web")]);
    let list = |args: &[&str]| {
        let mut all = vec!["list", "--remote"];
        all.extend(args);
        sandbox.gitctl(&all).stdout
    };
    assert_eq!(
        list(&["--include", "o*"]),
        "old   archived\n1 repo: 1 archived\n"
    );
    assert_eq!(
        list(&["--include", "old"]),
        "old   missing\n1 repo: 1 missing\n"
    );
}

/// STATUS-013
#[test]
fn list_remote_and_sync_refuse_the_same_repos() {
    let sandbox = Sandbox::with_projects(&[
        project("acme/../evil"),
        project("acme/web\u{1b}"),
        project("other/api"),
    ]);
    let list = sandbox.gitctl(&["-o", "json", "list", "--remote"]);
    assert_eq!(list.code, 1);
    let refused = with_code(&list, "error:unsafe-remote");
    assert_eq!(refused, ["../evil", "other/api", "web?"]);
    assert_eq!(
        with_code(&sandbox.sync(&[]), "error:unsafe-remote"),
        refused
    );

    let run = sandbox.gitctl(&["list", "--remote", "-q"]);
    assert_eq!(run.stdout.lines().count(), 4, "{}", run.stdout);
}

/// STATUS-013
#[test]
fn an_unsafe_url_matters_only_if_sync_would_use_it() {
    let unsafe_url = |path: &str| sandbox::project_at(path, "ext::sh -c true");
    let mut retired = unsafe_url("acme/retired");
    retired["archived"] = true.into();
    let sandbox = Sandbox::with_projects(&[retired, unsafe_url("acme/web")]);
    sandbox.repo("retired");
    sandbox.repo("web");

    let list = sandbox.gitctl(&["-o", "json", "list", "--remote"]);
    assert_eq!(list.outcome("retired"), "cloned");
    assert_eq!(list.message("retired"), "archived on the host");
    assert_eq!(list.outcome("web"), "error:unsafe-remote");
    let sync = sandbox.sync(&[]);
    assert_eq!(sync.outcome("retired"), "skipped:no-origin");
    assert_eq!(sync.outcome("web"), "error:unsafe-remote");
}

/// STATUS-014
#[test]
fn list_remote_that_cannot_ask_the_host_fails() {
    let sandbox = Sandbox::new();
    let run = sandbox.gitctl(&["list", "--remote"]);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    assert!(run.stderr.contains("gitctl init"), "{}", run.stderr);
    assert_eq!(sandbox.glab_calls(), "");

    let sandbox = Sandbox::with_projects(&[project("acme/web")]);
    sandbox.glab("logged-out", "not logged in");
    let run = sandbox.gitctl(&["list", "--remote"]);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    assert!(run.stderr.contains("glab auth login"), "{}", run.stderr);
}

/// MATCH-007, MATCH-010, MATCH-011, MATCH-013
#[test]
fn list_remote_shows_what_the_host_does_not_list() {
    let sandbox = Sandbox::with_projects(&[project("acme/new-name"), project("acme/web")]);
    for (path, folder) in [
        ("acme/gone", "gone"),
        ("acme/left", "left"),
        ("acme/odd", "odd"),
        ("acme/old-name", "old-name"),
        ("acme/unknown", "unknown"),
        ("ana/notes", "ana/notes"),
        ("ana/hidden", "ana/hidden"),
    ] {
        sandbox.clone_project(path, folder);
    }
    sandbox.answers("acme/old-name", &project("acme/new-name"));
    sandbox.answers("acme/left", &project("other/left"));
    sandbox.answers("acme/odd", &project("other/\u{1b}[31m../odd"));
    sandbox.answers("ana/notes", &project("ana/notes"));
    sandbox.glab(
        "project-acme-unknown.failure",
        "glab: Bad Gateway (HTTP 502)",
    );
    sandbox.configure("exclude = [\"ana/hidden\"]");

    let run = sandbox.gitctl(&["list", "--remote"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let summary = "8 repos: 1 missing, 1 cloned, 1 excluded, 5 not-listed\n";
    assert_eq!(
        run.stdout,
        format!(
            "ana/hidden   excluded     on disk\n\
             ana/notes    not-listed   not in acme, its origin is gitlab.com/ana/notes\n\
             gone         not-listed   deleted on the host, or your login cannot see it\n\
             left         not-listed   renamed to other/left on the host\n\
             new-name     cloned       at old-name\n\
             odd          not-listed   renamed to other/?[31m../odd on the host\n\
             unknown      not-listed   could not ask gitlab.com about it: Bad Gateway (HTTP 502)\n\
             web          missing\n\
             {summary}"
        )
    );
    assert_eq!(
        sandbox.gitctl(&["list", "--remote", "-q"]).stdout,
        format!("web   missing\n{summary}")
    );
}

/// MATCH-012
#[test]
fn list_remote_says_that_a_group_may_have_been_renamed() {
    let sandbox = Sandbox::with_projects(&[]);
    sandbox.glab("failure", "glab: 404 Group Not Found (HTTP 404)");
    let run = sandbox.gitctl(&["list", "--remote"]);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    assert!(run.stderr.contains("was renamed"), "{}", run.stderr);
}

/// STATUS-013
#[test]
fn list_remote_says_when_another_repo_is_at_the_path_of_a_project() {
    let sandbox = Sandbox::with_projects(&[project("acme/api"), project("acme/web")]);
    sandbox.clone_project("acme/web", "api");
    let run = sandbox.gitctl(&["list", "--remote"]);
    assert_eq!(
        run.stdout,
        "api   cloned   its origin is gitlab.com/acme/web, expected gitlab.com/acme/api\n\
         web   cloned   at api\n\
         2 repos: 2 cloned\n"
    );
}
