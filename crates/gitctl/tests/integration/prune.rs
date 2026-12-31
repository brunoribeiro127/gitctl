//! Tests for `gitctl prune`. Each test names the acceptance criterion it
//! checks in its doc comment.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::github_repo;
use crate::sandbox::{Remote, Run, Sandbox, project_at};
use serde_json::{Value, json};

fn prune(sandbox: &Sandbox, args: &[&str]) -> Run {
    let mut all = vec!["-o", "json", "prune"];
    all.extend(args);
    sandbox.gitctl(&all)
}

/// A root with a clone of the project `acme/api` in `api`.
fn root_with_api() -> (Sandbox, Remote, PathBuf) {
    let sandbox = Sandbox::with_projects(&[]);
    let remote = sandbox.clone_project("acme/api", "api");
    let api = sandbox.path("root/api");
    (sandbox, remote, api)
}

/// Makes a branch with one commit of its own, and returns to the default branch.
/// Returns the commit.
fn branch(sandbox: &Sandbox, repo: &Path, name: &str) -> String {
    sandbox.git(repo, &["switch", "--quiet", "-c", name]);
    sandbox.commit(repo, &format!("file-{name}"), "mine\n");
    sandbox.git(repo, &["switch", "--quiet", "main"]);
    sandbox.commit_of(repo, name)
}

/// Merges `branch` into the default branch of `origin` without a new commit.
fn merge(sandbox: &Sandbox, repo: &Path, branch: &str) {
    let refspec = format!("{branch}:main");
    sandbox.git(repo, &["push", "--quiet", "origin", &refspec]);
}

/// Makes the fake `glab` answer with one merge request for `commit` of `acme/api`.
fn merge_request(sandbox: &Sandbox, commit: &str, state: &str, target: &str, last_commit: &str) {
    let request = json!([{
        "iid": 42,
        "state": state,
        "target_branch": target,
        "sha": last_commit,
        "web_url": "https://gitlab.com/acme/api/-/merge_requests/42",
    }]);
    sandbox.glab(&requests_file(commit), &request.to_string());
}

/// Makes the fake `glab` say that a merge request merged all commits up to `commit`
/// into the default branch.
fn merged_on_host(sandbox: &Sandbox, commit: &str) {
    merge_request(sandbox, commit, "merged", "main", commit);
}

fn requests_file(commit: &str) -> String {
    format!("project-acme-api-repository-commits-{commit}-merge_requests")
}

fn branches(sandbox: &Sandbox, repo: &Path) -> Vec<String> {
    sandbox
        .git(repo, &["branch", "--format=%(refname:short)"])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The names of the kept branches with the reason.
fn kept(run: &Run) -> Vec<(String, String)> {
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    document["repos"][0]["kept"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kept| (text(&kept["branch"]), text(&kept["reason"])))
        .collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(branch, reason)| ((*branch).to_owned(), (*reason).to_owned()))
        .collect()
}

/// PRUNE-001, PRUNE-010, PRUNE-012
#[test]
fn branches_in_the_default_branch_are_deleted() {
    let (sandbox, _, api) = root_with_api();
    let commit = branch(&sandbox, &api, "fix-login");
    merge(&sandbox, &api, "fix-login");
    // Without commits of its own, it looks the same as a merged one.
    sandbox.git(&api, &["branch", "--quiet", "new"]);
    let first = sandbox.commit_of(&api, "new");

    let run = prune(&sandbox, &[]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.outcome("api"), "pruned");
    assert_eq!(
        run.message("api"),
        format!(
            "deleted fix-login (in main, was {}), new (in main, was {})",
            &commit[..7],
            &first[..7]
        )
    );
    assert_eq!(branches(&sandbox, &api), ["main"]);

    let again = prune(&sandbox, &[]);
    assert_eq!(again.outcome("api"), "up-to-date");
    assert_eq!(again.message("api"), "");
    assert_eq!(sandbox.glab_calls(), "");
}

/// PRUNE-002
#[test]
fn squashed_branches_are_deleted_when_the_host_says_they_are_merged() {
    let (sandbox, _, api) = root_with_api();
    let commit = branch(&sandbox, &api, "my-name-for-it");
    merged_on_host(&sandbox, &commit);
    // Someone else added a commit before it was merged.
    let earlier = branch(&sandbox, &api, "shared");
    sandbox.git(&api, &["switch", "--quiet", "--detach", "shared"]);
    sandbox.commit(&api, "theirs", "theirs\n");
    let last = sandbox.commit_of(&api, "HEAD");
    sandbox.git(&api, &["switch", "--quiet", "main"]);
    merge_request(&sandbox, &earlier, "merged", "main", &last);

    let run = prune(&sandbox, &[]);
    assert_eq!(run.outcome("api"), "pruned", "{}", run.stderr);
    assert_eq!(
        run.message("api"),
        format!(
            "deleted my-name-for-it (merged in !42, was {}), shared (merged in !42, was {})",
            &commit[..7],
            &earlier[..7]
        )
    );
    assert_eq!(branches(&sandbox, &api), ["main"]);
}

/// PRUNE-002
#[test]
fn squashed_branches_are_deleted_on_github_too() {
    let sandbox = Sandbox::with_github("acme", "Organization", &[github_repo("acme/api")]);
    sandbox.remote("acme/api", "main");
    let url = "git@github.com:acme/api.git";
    sandbox.git(&sandbox.root(), &["clone", "--quiet", url]);
    let api = sandbox.path("root/api");
    let commit = branch(&sandbox, &api, "feature");
    let request = json!([{
        "number": 7,
        "html_url": "https://github.com/acme/api/pull/7",
        "merged_at": "2026-12-01T10:00:00Z",
        "base": { "ref": "main", "repo": { "full_name": "acme/api" } },
        "head": { "sha": commit },
    }]);
    sandbox.gh(
        &format!("repos-acme-api-commits-{commit}-pulls"),
        &request.to_string(),
    );
    branch(&sandbox, &api, "wip");

    let run = prune(&sandbox, &[]);
    assert_eq!(
        run.message("api"),
        format!(
            "deleted feature (merged in #7, was {}), kept wip",
            &commit[..7]
        )
    );
}

/// PRUNE-003, PRUNE-005
#[test]
fn branches_that_are_not_merged_are_kept() {
    let (sandbox, _, api) = root_with_api();
    branch(&sandbox, &api, "a-local");
    for (name, state, target) in [
        ("b-open", "opened", "main"),
        ("c-closed", "closed", "main"),
        ("d-elsewhere", "merged", "develop"),
    ] {
        let commit = branch(&sandbox, &api, name);
        merge_request(&sandbox, &commit, state, target, &commit);
    }
    branch(&sandbox, &api, "e-gone");
    sandbox.git(&api, &["push", "--quiet", "-u", "origin", "e-gone"]);
    sandbox.git(&api, &["push", "--quiet", "origin", "--delete", "e-gone"]);

    let run = prune(&sandbox, &[]);
    assert_eq!(run.outcome("api"), "up-to-date", "{}", run.stderr);
    assert_eq!(
        run.message("api"),
        "kept a-local, b-open, c-closed, d-elsewhere, e-gone"
    );
    assert!(kept(&run).iter().all(|(_, reason)| reason == "not-merged"));
    assert_eq!(branches(&sandbox, &api).len(), 6);
}

/// PRUNE-004
#[test]
fn branches_with_commits_that_were_not_merged_are_kept() {
    let (sandbox, _, api) = root_with_api();
    // The host does not know the commit that came after the merge.
    let merged = branch(&sandbox, &api, "continued");
    merged_on_host(&sandbox, &merged);
    sandbox.git(&api, &["switch", "--quiet", "continued"]);
    sandbox.commit(&api, "more", "more\n");
    sandbox.git(&api, &["switch", "--quiet", "main"]);
    // The host still finds the request by a commit that was replaced in it.
    let replaced = branch(&sandbox, &api, "replaced");
    merge_request(&sandbox, &replaced, "merged", "main", &merged);
    // These last commits are not in the repo, or not even commits.
    for (name, last) in [
        ("unknown", "1111111111111111111111111111111111111111"),
        ("unsafe", "--all"),
    ] {
        let commit = branch(&sandbox, &api, name);
        merge_request(&sandbox, &commit, "merged", "main", last);
    }

    let run = prune(&sandbox, &[]);
    assert_eq!(run.outcome("api"), "up-to-date", "{}", run.stderr);
    assert_eq!(
        kept(&run),
        pairs(&[
            ("continued", "not-merged"),
            ("replaced", "not-merged"),
            ("unknown", "not-merged"),
            ("unsafe", "not-merged"),
        ])
    );
}

/// PRUNE-006
#[test]
fn branches_in_use_are_kept() {
    let (sandbox, _, api) = root_with_api();
    for name in ["rebasing", "elsewhere", "elsewhere-rebasing"] {
        sandbox.git(&api, &["branch", "--quiet", name]);
    }
    let worktree = |name: &str| {
        let path = sandbox.path(&format!("worktree-{name}"));
        let folder = path.to_str().unwrap();
        sandbox.git(&api, &["worktree", "add", "--quiet", folder, name]);
        path
    };
    worktree("elsewhere");
    // Stops the rebase before its first commit, with no branch checked out.
    let rebase = |repo: &Path| {
        let editor = "sequence.editor=echo break >";
        sandbox.git(repo, &["-c", editor, "rebase", "-i", "HEAD~1"]);
        assert_eq!(sandbox.current_branch(repo), "");
    };
    rebase(&worktree("elsewhere-rebasing"));
    sandbox.git(&api, &["switch", "--quiet", "rebasing"]);
    rebase(&api);

    let run = prune(&sandbox, &[]);
    assert_eq!(run.outcome("api"), "up-to-date", "{}", run.stderr);
    assert_eq!(
        kept(&run),
        pairs(&[
            ("elsewhere", "checked-out"),
            ("elsewhere-rebasing", "checked-out"),
            ("rebasing", "checked-out"),
        ])
    );
    // The default branch is not checked out here, and still there.
    assert!(branches(&sandbox, &api).contains(&"main".to_owned()));

    sandbox.git(&api, &["rebase", "--abort"]);
    assert_eq!(
        prune(&sandbox, &[]).message("api"),
        "kept elsewhere (checked out), elsewhere-rebasing (checked out), rebasing (checked out)"
    );
}

/// PRUNE-007
#[test]
fn commits_on_the_local_default_branch_are_not_merged() {
    let (sandbox, _, api) = root_with_api();
    sandbox.commit(&api, "mine", "mine\n");
    sandbox.git(&api, &["branch", "--quiet", "same"]);

    let run = prune(&sandbox, &[]);
    assert_eq!(run.outcome("api"), "up-to-date");
    assert_eq!(kept(&run), pairs(&[("same", "not-merged")]));
}

/// PRUNE-008
#[test]
fn a_host_that_cannot_be_asked_does_not_stop_the_rest() {
    let (sandbox, _, api) = root_with_api();
    branch(&sandbox, &api, "merged");
    merge(&sandbox, &api, "merged");
    let commit = branch(&sandbox, &api, "one");
    branch(&sandbox, &api, "two");
    sandbox.glab(
        &format!("{}.failure", requests_file(&commit)),
        "glab: 502 Bad Gateway (HTTP 502)",
    );

    let run = prune(&sandbox, &[]);
    assert_eq!(run.code, 0);
    assert_eq!(run.outcome("api"), "pruned");
    assert_eq!(branches(&sandbox, &api), ["main", "one", "two"]);
    assert_eq!(
        kept(&run),
        pairs(&[("one", "not-checked"), ("two", "not-checked")])
    );
    assert!(
        run.message("api")
            .ends_with(", kept one (not checked), two (not checked)")
    );
    assert_eq!(
        run.warnings(),
        [(
            "api".to_owned(),
            "not-checked".to_owned(),
            "could not ask gitlab.com about its branches: 502 Bad Gateway (HTTP 502)".to_owned()
        )]
    );
    assert_eq!(sandbox.glab_calls().lines().count(), 1);
}

/// PRUNE-009
#[test]
fn without_a_host_to_ask_only_git_decides() {
    let (sandbox, _, api) = root_with_api();
    let commit = branch(&sandbox, &api, "squashed");
    merged_on_host(&sandbox, &commit);
    branch(&sandbox, &api, "merged");
    merge(&sandbox, &api, "merged");
    let other = sandbox.clone(&sandbox.remote("other", "main"), "other");
    branch(&sandbox, &other, "wip");

    let run = prune(&sandbox, &["--include", "other"]);
    assert_eq!(kept(&run), pairs(&[("wip", "not-merged")]));
    fs::remove_dir_all(sandbox.path("root/.gitctl")).unwrap();
    let run = prune(&sandbox, &["--include", "api"]);
    assert_eq!(run.outcome("api"), "pruned");
    assert_eq!(kept(&run), pairs(&[("squashed", "not-merged")]));
    assert_eq!(sandbox.glab_calls(), "");
}

/// PRUNE-011
#[test]
fn a_dry_run_deletes_nothing() {
    let (sandbox, _, api) = root_with_api();
    let commit = branch(&sandbox, &api, "merged");
    merge(&sandbox, &api, "merged");
    branch(&sandbox, &api, "wip");
    let before = sandbox.git(&api, &["for-each-ref"]);

    let run = prune(&sandbox, &["--dry-run"]);
    assert_eq!(run.code, 0);
    assert_eq!(run.outcome("api"), "would-prune");
    assert_eq!(
        run.message("api"),
        format!(
            "would delete merged (in main, at {}), kept wip",
            &commit[..7]
        )
    );
    assert_eq!(sandbox.git(&api, &["for-each-ref"]), before);
}

/// PRUNE-013
#[test]
fn repos_that_are_left_out_are_not_touched() {
    let sandbox = Sandbox::with_projects(&[]);
    let remote = sandbox.remote("acme/api", "main");
    for path in ["platform/api", "platform/old", "tools/ci"] {
        let repo = sandbox.clone(&remote, path);
        sandbox.git(&repo, &["branch", "--quiet", "merged"]);
    }
    sandbox.configure("include = [\"**\"]\nexclude = [\"platform/old\"]");
    let count = |path: &str| branches(&sandbox, &sandbox.root().join(path)).len();

    let run = prune(&sandbox, &["--exclude", "tools/*"]);
    assert_eq!(run.repos(), ["platform/api"]);
    assert_eq!(
        [
            count("platform/api"),
            count("platform/old"),
            count("tools/ci")
        ],
        [1, 2, 2]
    );
    let run = prune(&sandbox, &["--include", "tools/*"]);
    assert_eq!(run.repos(), ["tools/ci"]);
    assert_eq!([count("platform/old"), count("tools/ci")], [2, 1]);
}

/// PRUNE-014
#[test]
fn without_a_known_default_branch_nothing_is_deleted() {
    let sandbox = Sandbox::new();
    let local = sandbox.repo("local");
    sandbox.commit(&local, "a", "a\n");
    sandbox.git(&local, &["branch", "--quiet", "same"]);
    let unknown = sandbox.clone(&sandbox.remote("api", "main"), "unknown");
    sandbox.git(&unknown, &["remote", "set-head", "origin", "--delete"]);
    sandbox.git(&unknown, &["branch", "--quiet", "same"]);

    let run = prune(&sandbox, &[]);
    assert_eq!(run.code, 0);
    assert_eq!(run.outcome("local"), "skipped:no-origin");
    assert_eq!(run.message("local"), "no remote named origin");
    assert_eq!(run.outcome("unknown"), "skipped:no-default-branch");
    assert_eq!(
        run.message("unknown"),
        "default branch not known, `gitctl sync` asks the host for it"
    );
    for repo in [local, unknown] {
        assert_eq!(branches(&sandbox, &repo).len(), 2);
    }
}

/// PRUNE-015
#[test]
fn nothing_is_fetched_or_deleted_on_the_host() {
    let (sandbox, remote, api) = root_with_api();
    branch(&sandbox, &api, "feature");
    sandbox.git(&api, &["push", "--quiet", "origin", "feature"]);
    merge(&sandbox, &api, "feature");
    sandbox.git(&remote.pusher, &["pull", "--quiet", "origin", "main"]);
    sandbox.push(&remote, "README", "second\n");
    let refs = |repo: &Path, prefix: &str| sandbox.git(repo, &["for-each-ref", prefix]);
    let on_host = refs(&remote.path, "refs");
    let known = refs(&api, "refs/remotes");

    assert_eq!(prune(&sandbox, &[]).outcome("api"), "pruned");
    assert_eq!(refs(&remote.path, "refs"), on_host);
    assert_eq!(refs(&api, "refs/remotes"), known);
}

/// PRUNE-016
#[test]
fn a_repo_where_git_fails_does_not_stop_the_others() {
    let (sandbox, _, api) = root_with_api();
    sandbox.git(&api, &["branch", "--quiet", "merged"]);
    let broken = sandbox.repo("broken");
    fs::write(broken.join(".git/HEAD"), "nonsense\n").unwrap();

    let run = prune(&sandbox, &[]);
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("broken"), "error:git");
    assert!(
        run.message("broken")
            .starts_with("git for-each-ref failed: fatal:"),
        "{}",
        run.message("broken")
    );
    assert_eq!(run.outcome("api"), "pruned");
}

/// PRUNE-017
#[test]
fn prune_works_during_a_sync() {
    let (sandbox, _, api) = root_with_api();
    sandbox.git(&api, &["branch", "--quiet", "merged"]);
    sandbox.lists(&[project_at("acme/slow", "git@slow.test:acme/slow.git")]);
    sandbox.slow_ssh();
    let mut sync = sandbox.start_cloning();

    let run = prune(&sandbox, &[]);
    assert!(sync.try_wait().unwrap().is_none(), "sync ended too early");
    assert_eq!(run.repos(), ["api"]);
    assert_eq!(run.outcome("api"), "pruned");
    assert_eq!(branches(&sandbox, &api), ["main"]);
    sync.wait().unwrap();
}

/// PRUNE-018
#[test]
fn text_and_json_show_the_same_branches() {
    let (sandbox, _, api) = root_with_api();
    let merged = branch(&sandbox, &api, "fix-login");
    merge(&sandbox, &api, "fix-login");
    let squashed = branch(&sandbox, &api, "new-api");
    merged_on_host(&sandbox, &squashed);
    branch(&sandbox, &api, "wip");
    sandbox.clone_project("acme/web", "web");

    let run = prune(&sandbox, &["--dry-run"]);
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(
        document["repos"][0],
        json!({
            "repo": "api",
            "outcome": "would-prune",
            "message": run.message("api"),
            "warnings": [],
            "deleted": [
                {
                    "branch": "fix-login",
                    "commit": merged,
                    "reason": "merged",
                    "merge_request": null,
                },
                {
                    "branch": "new-api",
                    "commit": squashed,
                    "reason": "merge-request",
                    "merge_request": "https://gitlab.com/acme/api/-/merge_requests/42",
                },
            ],
            "kept": [{ "branch": "wip", "reason": "not-merged" }],
        })
    );
    assert_eq!(document["repos"][1]["deleted"], json!([]));
    assert_eq!(document["repos"][1]["kept"], json!([]));

    assert_eq!(
        sandbox.gitctl(&["prune", "-q"]).stdout,
        format!(
            "api   pruned   deleted fix-login (in main, was {}), new-api (merged in !42, was {}), kept wip\n\
             2 repos: 1 pruned, 1 up-to-date\n",
            &merged[..7],
            &squashed[..7]
        )
    );
}
