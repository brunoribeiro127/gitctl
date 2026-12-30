//! Tests for `gitctl status`. Each test names the acceptance criterion it
//! checks in its doc comment.

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions also fail the test on a broken setup"
)]

#[expect(dead_code, reason = "the tests of init and sync need the rest")]
mod common;
#[expect(dead_code, reason = "only the tests of sync need all of it")]
mod sandbox;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sandbox::{Remote, Run, Sandbox, project};
use serde_json::{Value, json};

fn status(sandbox: &Sandbox, args: &[&str]) -> Run {
    let mut all = vec!["-o", "json", "status"];
    all.extend(args);
    sandbox.gitctl(&all)
}

/// Asserts the code and message of every repo.
fn assert_status(run: &Run, expected: &[(&str, &str, &str)]) {
    let expected: BTreeMap<_, _> = expected
        .iter()
        .map(|(repo, code, message)| {
            (
                (*repo).to_owned(),
                ((*code).to_owned(), (*message).to_owned()),
            )
        })
        .collect();
    assert_eq!(run.outcomes(), expected, "{}", run.stderr);
}

/// Makes `trunk` the default branch of `remote`.
fn move_to_trunk(sandbox: &Sandbox, remote: &Remote) {
    sandbox.git(&remote.pusher, &["push", "--quiet", "origin", "main:trunk"]);
    sandbox.git(&remote.path, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
}

/// The content and time of every file below `folder`.
fn snapshot(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
        } else {
            let modified = path.metadata().unwrap().modified().unwrap();
            files.insert(path.clone(), (fs::read(&path).unwrap(), modified));
        }
    }
    files
}

/// STATUS-001, STATUS-002, STATUS-004
#[test]
fn each_state_has_its_code_and_counts() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("repo", "main");
    let clone = |path: &str| sandbox.clone(&remote, path);

    let behind = clone("behind");
    let dirty = clone("dirty");
    sandbox.push(&remote, "README", "second\n");
    for repo in [&behind, &dirty] {
        sandbox.git(repo, &["fetch", "--quiet"]);
    }
    sandbox.git(&dirty, &["switch", "--quiet", "-c", "feature-y"]);
    fs::write(dirty.join("README"), "mine\n").unwrap();
    fs::write(dirty.join("other"), "mine\n").unwrap();
    sandbox.git(&dirty, &["add", "other"]);
    fs::write(dirty.join("notes.txt"), "mine\n").unwrap();

    clone("clean");
    fs::write(clone("untracked").join("notes.txt"), "mine\n").unwrap();
    let detached = clone("detached");
    sandbox.git(&detached, &["switch", "--quiet", "--detach"]);
    let at = format!("at {}", &sandbox.commit_of(&detached, "HEAD")[..7]);
    let off_default = clone("off-default");
    sandbox.git(&off_default, &["switch", "--quiet", "-c", "feature-x"]);
    sandbox.commit(&off_default, "a", "a\n");
    sandbox.commit(&off_default, "b", "b\n");
    sandbox.commit(&clone("unpushed"), "a", "a\n");

    let run = status(&sandbox, &[]);
    assert_eq!(run.code, 0);
    assert_status(
        &run,
        &[
            ("behind", "behind", "main, 1 behind"),
            ("clean", "clean", "main"),
            ("detached", "detached", &at),
            (
                "dirty",
                "dirty",
                "feature-y, 2 edited, 1 untracked, main 1 behind",
            ),
            ("off-default", "off-default", "feature-x, 2 unpushed"),
            ("unpushed", "unpushed", "main, 1 unpushed"),
            ("untracked", "clean", "main, 1 untracked"),
        ],
    );
}

/// STATUS-001
#[test]
fn operations_in_progress_are_named_with_their_branch() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("repo", "main");
    // A side branch and main both change README, so combining them conflicts.
    let conflicted = |path: &str| {
        let repo = sandbox.clone(&remote, path);
        sandbox.git(&repo, &["switch", "--quiet", "-c", "side"]);
        sandbox.commit(&repo, "README", "side\n");
        sandbox.git(&repo, &["switch", "--quiet", "main"]);
        sandbox.commit(&repo, "README", "main\n");
        repo
    };
    sandbox.git_fails(&conflicted("merging"), &["merge", "side"]);
    sandbox.git_fails(&conflicted("cherry-picking"), &["cherry-pick", "side"]);
    let rebasing = conflicted("rebasing");
    sandbox.git(&rebasing, &["switch", "--quiet", "side"]);
    sandbox.git_fails(&rebasing, &["rebase", "main"]);
    let reverting = conflicted("reverting");
    sandbox.commit(&reverting, "README", "again\n");
    sandbox.git_fails(&reverting, &["revert", "--no-edit", "HEAD~1"]);
    // Three commits, so that git checks out the one in the middle.
    sandbox.push(&remote, "README", "second\n");
    let bisecting = sandbox.clone(&remote, "bisecting");
    sandbox.git(&bisecting, &["bisect", "start", "HEAD", "HEAD~2"]);

    let run = status(&sandbox, &[]);
    assert_eq!(run.code, 0);
    assert_status(
        &run,
        &[
            ("bisecting", "bisecting", "main"),
            (
                "cherry-picking",
                "cherry-picking",
                "main, 1 edited, 1 unpushed",
            ),
            ("merging", "merging", "main, 1 edited, 1 unpushed"),
            ("rebasing", "rebasing", "side, 1 edited, 1 unpushed"),
            ("reverting", "reverting", "main, 1 edited, 2 unpushed"),
        ],
    );
}

/// STATUS-003
#[test]
fn without_a_known_default_branch_the_message_says_why() {
    let sandbox = Sandbox::new();
    sandbox.repo("empty");
    let local = sandbox.repo("local");
    sandbox.git(&local, &["switch", "--quiet", "-c", "work"]);
    sandbox.commit(&local, "a", "a\n");
    let remote = sandbox.remote("api", "main");
    let unknown = sandbox.clone(&remote, "unknown");
    sandbox.git(&unknown, &["remote", "set-head", "origin", "--delete"]);
    sandbox.git(&unknown, &["switch", "--quiet", "-c", "feature"]);
    // The host deleted the branch that `origin/HEAD` still points at.
    let gone = sandbox.clone(&remote, "gone");
    sandbox.git(&gone, &["update-ref", "-d", "refs/remotes/origin/main"]);
    let no_local = sandbox.clone(&remote, "no-local");
    sandbox.git(&no_local, &["switch", "--quiet", "-c", "feature"]);
    sandbox.git(&no_local, &["branch", "--quiet", "-D", "main"]);
    // The name of the first branch is a setting of the user.
    let first = sandbox.git(&sandbox.path("root/empty"), &["branch", "--show-current"]);

    assert_status(
        &status(&sandbox, &[]),
        &[
            (
                "empty",
                "clean",
                &format!("{first}, no remote named origin"),
            ),
            (
                "gone",
                "unpushed",
                "main, 2 unpushed, default branch not known",
            ),
            (
                "local",
                "unpushed",
                "work, 1 unpushed, no remote named origin",
            ),
            ("no-local", "off-default", "feature"),
            ("unknown", "clean", "feature, default branch not known"),
        ],
    );
}

/// STATUS-005
#[test]
fn a_repo_that_cannot_be_read_is_an_error() {
    let sandbox = Sandbox::new();
    let broken = sandbox.repo("broken");
    fs::write(broken.join(".git/HEAD"), "nonsense\n").unwrap();
    let remote = sandbox.remote("api", "main");
    sandbox.clone(&remote, "fine");

    let run = status(&sandbox, &[]);
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("broken"), "error:git");
    assert!(
        run.message("broken")
            .starts_with("git status failed: fatal:"),
        "{}",
        run.message("broken")
    );
    assert_eq!(run.outcome("fine"), "clean");
}

/// STATUS-006, STATUS-007
#[test]
fn status_and_list_change_nothing_and_do_not_ask_the_host() {
    let sandbox = Sandbox::with_projects(&[project("acme/api")]);
    let remote = sandbox.remote("acme/api", "main");
    let api = sandbox.clone(&remote, "api");
    fs::remove_dir_all(&remote.path).unwrap();
    // git would save that this file is still the same.
    fs::write(api.join("README"), "first\n").unwrap();
    fs::write(api.join("other"), "mine\n").unwrap();

    let before = snapshot(&sandbox.root());
    assert_status(
        &status(&sandbox, &[]),
        &[("api", "dirty", "main, 1 edited")],
    );
    assert_eq!(sandbox.gitctl(&["list"]).code, 0);
    assert_eq!(snapshot(&sandbox.root()), before);
    assert_eq!(sandbox.glab_calls(), "");
}

/// STATUS-007
#[test]
fn status_and_list_work_during_a_sync() {
    let sandbox = Sandbox::with_projects(&[]);
    let remote = sandbox.remote("acme/api", "main");
    sandbox.clone(&remote, "api");
    sandbox.lists(&[sandbox::project_at(
        "acme/slow",
        "git@slow.test:acme/slow.git",
    )]);
    sandbox.slow_ssh();
    let mut sync = sandbox.start_cloning();

    assert_status(&status(&sandbox, &[]), &[("api", "clean", "main")]);
    let list = sandbox.gitctl(&["list"]);
    assert_eq!(list.stdout, "api   cloned\n1 repo: 1 cloned\n");
    assert!(sync.try_wait().unwrap().is_none(), "sync ended too early");
    sync.wait().unwrap();
}

/// STATUS-008
#[test]
fn sync_and_status_follow_the_default_branch_of_the_host() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    move_to_trunk(&sandbox, &remote);
    assert_status(&status(&sandbox, &[]), &[("api", "clean", "main")]);

    assert_eq!(sandbox.sync(&["--fetch-only"]).outcome("api"), "fetched");
    assert_status(&status(&sandbox, &[]), &[("api", "off-default", "main")]);

    assert_eq!(sandbox.sync(&[]).outcome("api"), "switched");
    assert_eq!(sandbox.current_branch(&api), "trunk");
    assert_status(&status(&sandbox, &[]), &[("api", "clean", "trunk")]);
}

/// STATUS-008
#[test]
fn a_host_that_cannot_be_asked_leaves_the_repo_alone() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    fs::remove_dir_all(&remote.path).unwrap();

    for args in [&[][..], &["--fetch-only"]] {
        let run = sandbox.sync(args);
        assert_eq!(run.outcome("api"), "error:fetch");
        assert_eq!(run.code, 1);
        assert_eq!(sandbox.current_branch(&api), "feature");
    }
}

/// STATUS-009, STATUS-010, STATUS-012
#[test]
fn status_covers_the_repos_of_the_root_that_are_selected() {
    let sandbox = Sandbox::with_projects(&[]);
    for path in ["platform/api", "platform/old", "tools/ci"] {
        sandbox.repo(path);
    }
    sandbox.configure("include = [\"**\"]\nexclude = [\"platform/old\"]");
    let repos = |folder: &str, args: &[&str]| {
        let mut all = vec!["-o", "json", "status"];
        all.extend(args);
        sandbox.gitctl_in(&sandbox.path(folder), &all).repos()
    };
    assert_eq!(repos("root", &[]), ["platform/api", "tools/ci"]);
    assert_eq!(
        repos("root/platform/api", &[]),
        ["platform/api", "tools/ci"]
    );
    assert_eq!(
        repos("root", &["--include", "platform/*"]),
        ["platform/api"]
    );
    assert_eq!(repos("root", &["--exclude", "platform/*"]), ["tools/ci"]);

    fs::remove_dir_all(sandbox.path("root/.gitctl")).unwrap();
    assert_eq!(repos("root/platform", &[]), ["api", "old"]);
}

/// STATUS-015, STATUS-016
#[test]
fn text_and_json_show_the_same_status() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let ledger = sandbox.clone(&remote, "ledger");
    sandbox.git(&ledger, &["switch", "--quiet", "-c", "feature"]);
    fs::write(ledger.join("README"), "mine\n").unwrap();
    sandbox.clone(&remote, "api");
    let web = sandbox.clone(&remote, "web");
    sandbox.git(&web, &["switch", "--quiet", "--detach"]);
    sandbox.git(&web, &["remote", "remove", "origin"]);
    let at = &sandbox.commit_of(&web, "HEAD")[..7];

    let rest = format!(
        "ledger   dirty      feature, 1 edited\n\
         web      detached   at {at}, 2 unpushed, no remote named origin\n\
         3 repos: 1 dirty, 1 detached, 1 clean\n"
    );
    assert_eq!(
        sandbox.gitctl(&["status"]).stdout,
        format!("api      clean      main\n{rest}")
    );
    assert_eq!(sandbox.gitctl(&["status", "-q"]).stdout, rest);

    let document: Value = serde_json::from_str(&status(&sandbox, &[]).stdout).unwrap();
    assert_eq!(
        document["summary"],
        json!({ "repos": 3, "outcomes": { "clean": 1, "detached": 1, "dirty": 1 } })
    );
    assert_eq!(
        document["repos"][1],
        json!({
            "repo": "ledger",
            "outcome": "dirty",
            "message": "feature, 1 edited",
            "warnings": [],
            "branch": "feature",
            "default_branch": "main",
            "edited": 1,
            "untracked": 0,
            "unpushed": 0,
            "behind": 0,
        })
    );
    for unknown in ["branch", "default_branch", "behind"] {
        assert_eq!(document["repos"][2][unknown], Value::Null, "{unknown}");
    }
}
