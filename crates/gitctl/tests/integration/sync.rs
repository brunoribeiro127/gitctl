//! Tests for `gitctl sync`. Each test names the acceptance criterion it
//! checks in its doc comment.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

use crate::common::{CONFIG, github_account, github_repo};
#[cfg(unix)]
use crate::sandbox::with_mode;
use crate::sandbox::{
    Remote, Sandbox, WHOLE_HOST, archived, company_project, entries, project, project_at, run,
    unfinished_clones,
};
use serde_json::{Value, json};

/// SYNC-001
#[test]
fn no_repos_reports_zero() {
    let sandbox = Sandbox::new();
    let run = sandbox.gitctl(&["sync"]);
    assert_eq!(run.code, 0);
    assert_eq!(run.stdout, "0 repos\n");
}

/// SYNC-002
#[test]
fn directory_flag_selects_the_folder() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    sandbox.clone(&remote, "api");
    let run = sandbox.gitctl_in(
        sandbox.dir.path(),
        &["-C", sandbox.root().to_str().unwrap(), "-o", "json", "sync"],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.outcomes().keys().collect::<Vec<_>>(), ["api"]);
}

/// Every command that works in a folder.
const COMMANDS: [&[&str]; 8] = [
    &["sync"],
    &["status"],
    &["list"],
    &["list", "--remote"],
    &["exec", "--", "git", "--version"],
    &["prune"],
    &["doctor"],
    &["doctor", "--fix"],
];

/// SYNC-002
#[test]
fn a_folder_that_does_not_exist_is_an_error() {
    let sandbox = Sandbox::new();
    let init: &[&str] = &["init", "gitlab.com/acme"];
    for command in COMMANDS.into_iter().chain([init]) {
        let mut args = vec!["-C", "typo"];
        args.extend(command);
        let run = sandbox.gitctl(&args);
        assert_eq!(run.code, 1, "{command:?}");
        assert_eq!(run.stderr, "error: typo is not a folder\n", "{command:?}");
    }
    assert!(!sandbox.path("root/typo").exists());
}

/// SYNC-002
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_read_is_an_error() {
    let sandbox = Sandbox::with_projects(&[]);
    let root = sandbox.root();
    for command in COMMANDS {
        let mut args = vec!["-C", root.to_str().unwrap()];
        args.extend(command);
        let run = || sandbox.gitctl_in(sandbox.dir.path(), &args);
        let Some(run) = with_mode(&root, 0o311, run) else {
            return;
        };
        assert_eq!(run.code, 1, "{command:?}: {}", run.stdout);
        assert_eq!(run.stdout, "", "{command:?}");
        let error = &run.stderr;
        assert!(
            error.starts_with("error: cannot read "),
            "{command:?}: {error}"
        );
        assert!(error.contains("denied"), "{command:?}: {error}");
    }
}

/// SYNC-003
#[test]
fn finds_repos_but_not_nested_ones_or_worktrees() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.clone(&remote, "group/billing");
    sandbox.git(&api, &["init", "--quiet", "inner"]);
    sandbox.git(
        &api,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "wt",
            sandbox.root().join("wt").to_str().unwrap(),
        ],
    );

    let run = sandbox.sync(&[]);
    assert_eq!(
        run.outcomes().keys().collect::<Vec<_>>(),
        ["api", "group/billing"]
    );

    let run = sandbox.gitctl_in(&api, &["-o", "json", "sync"]);
    assert_eq!(run.outcomes().keys().collect::<Vec<_>>(), ["."]);
}

/// SYNC-004
#[test]
fn only_and_exclude_select_repos() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("repo", "main");
    for path in ["platform/api", "platform/web", "tools/cli"] {
        sandbox.clone(&remote, path);
    }
    let run = sandbox.sync(&["--include", "platform/*", "--exclude", "*/web"]);
    assert_eq!(run.outcomes().keys().collect::<Vec<_>>(), ["platform/api"]);
}

/// SYNC-005
#[test]
fn uses_the_branch_origin_head_points_at() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "trunk");
    let api = sandbox.clone(&remote, "api");
    sandbox.push(&remote, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(run.message("api"), "fast-forwarded trunk 1 commit");
    assert_eq!(
        sandbox.commit_of(&api, "trunk"),
        sandbox.remote_tip(&remote)
    );
}

/// SYNC-006
#[test]
fn no_origin_or_no_default_branch_is_skipped() {
    let sandbox = Sandbox::new();
    let local = sandbox.root().join("local");
    fs::create_dir(&local).unwrap();
    sandbox.git(&local, &["init", "--quiet"]);
    let remote = sandbox.remote("api", "main");
    sandbox.clone(&remote, "headless");
    sandbox.git(&remote.path, &["symbolic-ref", "HEAD", "refs/heads/gone"]);

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("local"), "skipped:no-origin");
    assert_eq!(run.outcome("headless"), "skipped:no-default-branch");
    assert_eq!(run.code, 0);
}

/// SYNC-006
#[test]
fn single_branch_clone_without_the_default_branch_is_skipped() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    sandbox.git(
        &remote.pusher,
        &["push", "--quiet", "origin", "main:feature"],
    );
    let api = sandbox.root().join("api");
    sandbox.git(
        sandbox.dir.path(),
        &[
            "clone",
            "--quiet",
            "--single-branch",
            "--branch",
            "feature",
            remote.path.to_str().unwrap(),
            api.to_str().unwrap(),
        ],
    );

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:no-default-branch");
    assert_eq!(run.message("api"), "origin/main was not fetched");
}

/// SYNC-007
#[test]
fn dirty_feature_branch_updates_default_in_background() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    fs::write(api.join("README"), "my edit\n").unwrap();
    sandbox.push(&remote, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(
        run.message("api"),
        "fast-forwarded main 1 commit, stayed on feature (local edits)"
    );
    assert_eq!(sandbox.current_branch(&api), "feature");
    assert_eq!(sandbox.commit_of(&api, "main"), sandbox.remote_tip(&remote));
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-007
#[test]
fn dirty_feature_branch_with_a_current_default_is_up_to_date() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    fs::write(api.join("README"), "my edit\n").unwrap();

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "up-to-date");
    assert_eq!(sandbox.current_branch(&api), "feature");
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-007
#[test]
fn detached_head_updates_default_in_background() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "--detach"]);
    let detached_at = sandbox.commit_of(&api, "HEAD");
    sandbox.push(&remote, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(
        run.message("api"),
        "fast-forwarded main 1 commit, stayed on a detached HEAD"
    );
    assert_eq!(sandbox.commit_of(&api, "HEAD"), detached_at);
    assert_eq!(sandbox.current_branch(&api), "");
    assert_eq!(sandbox.commit_of(&api, "main"), sandbox.remote_tip(&remote));
}

/// A clean clone on `feature`, which has one unpushed commit, while the
/// remote's default branch moved on.
fn clean_feature_branch(sandbox: &Sandbox) -> (Remote, PathBuf) {
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    sandbox.commit(&api, "feature.txt", "work\n");
    sandbox.push(&remote, "README", "second\n");
    (remote, api)
}

/// SYNC-008
#[test]
fn clean_feature_branch_switches_to_default() {
    let sandbox = Sandbox::new();
    let (remote, api) = clean_feature_branch(&sandbox);
    let feature = sandbox.commit_of(&api, "feature");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "switched");
    assert_eq!(
        run.message("api"),
        "switched from feature (1 unpushed) to main, fast-forwarded 1 commit"
    );
    assert_eq!(sandbox.current_branch(&api), "main");
    assert_eq!(sandbox.commit_of(&api, "HEAD"), sandbox.remote_tip(&remote));
    assert_eq!(sandbox.commit_of(&api, "feature"), feature);
}

/// SYNC-008
#[test]
fn clean_feature_branch_with_nothing_unpushed_switches_to_a_current_default() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "switched");
    assert_eq!(run.message("api"), "switched from feature to main");
    assert_eq!(sandbox.current_branch(&api), "main");
}

/// SYNC-009
#[test]
fn no_switch_stays_on_the_branch() {
    let sandbox = Sandbox::new();
    let (remote, api) = clean_feature_branch(&sandbox);

    let run = sandbox.sync(&["--no-switch"]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(sandbox.current_branch(&api), "feature");
    assert_eq!(sandbox.commit_of(&api, "main"), sandbox.remote_tip(&remote));
}

/// SYNC-010
#[test]
fn edits_outside_the_incoming_changes_are_kept() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    fs::write(api.join("other"), "my edit\n").unwrap();
    sandbox.push(&remote, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(sandbox.commit_of(&api, "HEAD"), sandbox.remote_tip(&remote));
    assert_eq!(fs::read_to_string(api.join("other")).unwrap(), "my edit\n");
}

/// A clone on its default branch with an edit to the file the remote changed.
fn conflicting_edit(sandbox: &Sandbox) -> (Remote, PathBuf) {
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    fs::write(api.join("README"), "my edit\n").unwrap();
    sandbox.push(&remote, "README", "second\n");
    (remote, api)
}

/// SYNC-011
#[test]
fn edits_in_the_way_skip_the_repo() {
    let sandbox = Sandbox::new();
    let (_remote, api) = conflicting_edit(&sandbox);
    let before = sandbox.commit_of(&api, "HEAD");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(sandbox.commit_of(&api, "HEAD"), before);
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-012
#[test]
fn untracked_files_do_not_block_and_are_kept() {
    let sandbox = Sandbox::new();
    let (remote, api) = clean_feature_branch(&sandbox);
    fs::write(api.join("notes.txt"), "mine\n").unwrap();
    let on_default = sandbox.clone(&remote, "web");
    sandbox.push(&remote, "README", "third\n");
    fs::write(on_default.join("notes.txt"), "mine\n").unwrap();

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "switched");
    assert_eq!(run.outcome("web"), "updated");
    for repo in [&api, &on_default] {
        assert_eq!(
            fs::read_to_string(repo.join("notes.txt")).unwrap(),
            "mine\n"
        );
    }
}

/// SYNC-012
#[test]
fn untracked_file_in_the_way_of_a_switch_skips_the_repo() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    // `feature` deleted `other`, so switching back to main would overwrite
    // the untracked file of the same name.
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    sandbox.git(&api, &["rm", "--quiet", "other"]);
    sandbox.git(&api, &["commit", "--quiet", "-m", "drop other"]);
    fs::write(api.join("other"), "mine\n").unwrap();

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(sandbox.current_branch(&api), "feature");
    assert_eq!(fs::read_to_string(api.join("other")).unwrap(), "mine\n");
}

/// SYNC-012
#[test]
fn untracked_file_in_the_way_of_incoming_commits_blocks_the_switch() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    sandbox.push(&remote, "new.txt", "theirs\n");
    fs::write(api.join("new.txt"), "mine\n").unwrap();
    let main_before = sandbox.commit_of(&api, "main");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(sandbox.current_branch(&api), "feature");
    assert_eq!(sandbox.commit_of(&api, "main"), main_before);
    assert_eq!(fs::read_to_string(api.join("new.txt")).unwrap(), "mine\n");
}

/// A clone whose default branch has a commit the remote lacks.
fn diverged(sandbox: &Sandbox) -> (Remote, PathBuf) {
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.commit(&api, "local.txt", "mine\n");
    sandbox.push(&remote, "README", "second\n");
    (remote, api)
}

/// SYNC-013
#[test]
fn diverged_default_branch_is_skipped() {
    let sandbox = Sandbox::new();
    let (_remote, api) = diverged(&sandbox);
    let before = sandbox.commit_of(&api, "main");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:diverged");
    assert_eq!(
        run.message("api"),
        "main has 1 commit that origin/main does not"
    );
    assert_eq!(sandbox.commit_of(&api, "main"), before);
}

/// SYNC-014
#[test]
fn operations_in_progress_are_named() {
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
    let bisecting = sandbox.clone(&remote, "bisecting");
    sandbox.git(&bisecting, &["bisect", "start"]);
    sandbox.push(&remote, "other", "second\n");

    let run = sandbox.sync(&[]);
    for (repo, outcome) in [
        ("merging", "skipped:merging"),
        ("cherry-picking", "skipped:cherry-picking"),
        ("rebasing", "skipped:rebasing"),
        ("reverting", "skipped:reverting"),
        ("bisecting", "skipped:bisecting"),
    ] {
        assert_eq!(run.outcome(repo), outcome, "{repo}");
    }
    // Only the fetch happened.
    let bisecting_dir = sandbox.root().join("bisecting");
    assert_eq!(
        sandbox.commit_of(&bisecting_dir, "origin/main"),
        sandbox.remote_tip(&remote)
    );
    assert_ne!(
        sandbox.commit_of(&bisecting_dir, "main"),
        sandbox.remote_tip(&remote)
    );
}

/// SYNC-015
#[test]
fn default_branch_in_another_worktree_is_skipped() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    sandbox.git(
        &api,
        &[
            "worktree",
            "add",
            "--quiet",
            sandbox.path("elsewhere").to_str().unwrap(),
            "main",
        ],
    );
    sandbox.push(&remote, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:checked-out-elsewhere");
}

/// SYNC-015
#[test]
fn reset_leaves_a_default_branch_in_another_worktree_alone() {
    let sandbox = Sandbox::new();
    let (_remote, api) = diverged(&sandbox);
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    sandbox.git(
        &api,
        &[
            "worktree",
            "add",
            "--quiet",
            sandbox.path("elsewhere").to_str().unwrap(),
            "main",
        ],
    );
    let before = sandbox.commit_of(&api, "main");

    let run = sandbox.sync(&["--reset", "--yes"]);
    assert_eq!(run.outcome("api"), "skipped:checked-out-elsewhere");
    assert_eq!(sandbox.commit_of(&api, "main"), before);
    assert_eq!(sandbox.git(&api, &["stash", "list"]), "");
}

/// SYNC-016
#[test]
fn fetch_failure_is_reported_and_others_continue() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let broken = sandbox.clone(&remote, "broken");
    sandbox.git(
        &broken,
        &[
            "remote",
            "set-url",
            "origin",
            sandbox.path("missing.git").to_str().unwrap(),
        ],
    );
    sandbox.clone(&remote, "fine");
    sandbox.push(&remote, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("broken"), "error:fetch");
    assert_eq!(run.outcome("fine"), "updated");
    assert_eq!(run.code, 1);
}

/// SYNC-017
#[test]
fn timeout_stops_git_and_everything_it_started() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    // A stand-in for an ssh that hangs, then leaves a mark if it lives on.
    // git runs it with its own shell, on Windows too.
    let marker = sandbox.path("ssh-still-ran");
    let marker_path = marker.to_str().unwrap().replace('\\', "/");
    sandbox.git(
        &api,
        &[
            "remote",
            "set-url",
            "origin",
            "ssh://example.invalid/api.git",
        ],
    );
    sandbox.git(&api, &["config", "ssh.variant", "simple"]);
    sandbox.git(
        &api,
        &[
            "config",
            "core.sshCommand",
            &format!("sleep 3; echo > '{marker_path}'"),
        ],
    );

    let run = sandbox.sync(&["--timeout", "1s"]);
    assert_eq!(run.outcome("api"), "error:timeout");
    assert_eq!(run.code, 1);

    thread::sleep(Duration::from_secs(4));
    assert!(!marker.exists(), "the ssh started by git kept running");
}

/// SYNC-018
#[test]
fn fetch_only_fetches_and_changes_nothing() {
    let sandbox = Sandbox::new();
    let (remote, api) = clean_feature_branch(&sandbox);
    let main_before = sandbox.commit_of(&api, "main");

    let run = sandbox.sync(&["--fetch-only"]);
    assert_eq!(run.outcome("api"), "fetched");
    assert_eq!(sandbox.current_branch(&api), "feature");
    assert_eq!(sandbox.commit_of(&api, "main"), main_before);
    assert_eq!(
        sandbox.commit_of(&api, "origin/main"),
        sandbox.remote_tip(&remote)
    );
}

/// SYNC-018
#[test]
fn fetch_only_with_autostash_or_reset_fails() {
    let sandbox = Sandbox::new();
    for flag in ["--autostash", "--reset"] {
        let run = sandbox.gitctl(&["sync", "--fetch-only", flag]);
        assert_eq!(run.code, 1, "{flag}");
    }
}

/// SYNC-019
#[test]
fn autostash_restores_edits() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    // The edit touches README, as does the incoming change, but not the same
    // lines, so it applies again after the fast-forward.
    fs::write(api.join("README"), "first\nmine\n").unwrap();
    sandbox.push(&remote, "README", "zero\nfirst\n");

    let run = sandbox.sync(&["--autostash"]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(sandbox.commit_of(&api, "HEAD"), sandbox.remote_tip(&remote));
    assert_eq!(
        fs::read_to_string(api.join("README")).unwrap(),
        "zero\nfirst\nmine\n"
    );
    assert_eq!(sandbox.git(&api, &["stash", "list"]), "");
}

/// SYNC-019
#[test]
fn autostash_keeps_conflicting_edits_in_the_stash() {
    let sandbox = Sandbox::new();
    let (remote, api) = conflicting_edit(&sandbox);

    let run = sandbox.sync(&["--autostash"]);
    assert_eq!(run.outcome("api"), "updated");
    assert!(
        run.message("api").contains("git stash pop"),
        "{}",
        run.message("api")
    );
    assert_eq!(sandbox.commit_of(&api, "HEAD"), sandbox.remote_tip(&remote));
    assert_eq!(sandbox.git(&api, &["status", "--porcelain"]), "");
    assert_eq!(sandbox.git(&api, &["show", "stash@{0}:README"]), "my edit");
}

/// SYNC-019
#[test]
fn autostash_leaves_other_stashes_alone() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    fs::write(api.join("other"), "older work\n").unwrap();
    sandbox.git(&api, &["stash", "push", "--quiet"]);
    // Only an untracked file is in the way of the incoming one.
    sandbox.push(&remote, "new.txt", "theirs\n");
    fs::write(api.join("new.txt"), "mine\n").unwrap();

    let run = sandbox.sync(&["--autostash"]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(
        sandbox.git(&api, &["show", "stash@{0}:other"]),
        "older work"
    );
    assert_eq!(fs::read_to_string(api.join("other")).unwrap(), "first\n");
}

/// SYNC-019
#[test]
fn autostash_restores_edits_when_an_untracked_file_still_blocks() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    let before = sandbox.commit_of(&api, "HEAD");
    sandbox.push(&remote, "new.txt", "theirs\n");
    fs::write(api.join("README"), "my edit\n").unwrap();
    fs::write(api.join("new.txt"), "mine\n").unwrap();

    let run = sandbox.sync(&["--autostash"]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(sandbox.commit_of(&api, "HEAD"), before);
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
    assert_eq!(sandbox.git(&api, &["stash", "list"]), "");
}

/// SYNC-019
#[test]
fn autostash_with_reset_fails_and_changes_nothing() {
    let sandbox = Sandbox::new();
    let (_remote, api) = conflicting_edit(&sandbox);
    let before = sandbox.commit_of(&api, "origin/main");

    let run = sandbox.gitctl(&["sync", "--autostash", "--reset", "--yes"]);
    assert_eq!(run.code, 1);
    assert_eq!(
        sandbox.commit_of(&api, "origin/main"),
        before,
        "nothing should be fetched"
    );
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-020
#[test]
fn reset_stashes_and_names_dropped_commits() {
    let sandbox = Sandbox::new();
    let (remote, api) = diverged(&sandbox);
    let dropped = sandbox.git(&api, &["rev-parse", "--short", "main"]);
    fs::write(api.join("other"), "my edit\n").unwrap();
    fs::write(api.join("notes.txt"), "mine\n").unwrap();

    let run = sandbox.sync(&["--reset", "--yes"]);
    assert_eq!(run.outcome("api"), "reset");
    assert!(
        run.message("api").contains(&dropped),
        "{}",
        run.message("api")
    );
    assert_eq!(sandbox.commit_of(&api, "main"), sandbox.remote_tip(&remote));
    assert_eq!(sandbox.current_branch(&api), "main");
    assert_eq!(sandbox.git(&api, &["status", "--porcelain"]), "");
    assert_eq!(sandbox.git(&api, &["show", "stash@{0}:other"]), "my edit");
    assert_eq!(
        sandbox.git(&api, &["show", "stash@{0}^3:notes.txt"]),
        "mine"
    );
}

/// SYNC-020
#[test]
fn reset_handles_dirty_repos() {
    let sandbox = Sandbox::new();
    let (remote, api) = conflicting_edit(&sandbox);

    let run = sandbox.sync(&["--reset", "--yes"]);
    assert_eq!(run.outcome("api"), "reset");
    assert_eq!(sandbox.commit_of(&api, "HEAD"), sandbox.remote_tip(&remote));
    assert_eq!(sandbox.git(&api, &["show", "stash@{0}:README"]), "my edit");
}

/// SYNC-020
#[test]
fn reset_of_a_clean_diverged_repo_stashes_nothing() {
    let sandbox = Sandbox::new();
    let (remote, api) = diverged(&sandbox);

    let run = sandbox.sync(&["--reset", "--yes"]);
    assert_eq!(run.outcome("api"), "reset");
    assert!(
        !run.message("api").contains("stash"),
        "{}",
        run.message("api")
    );
    assert_eq!(sandbox.commit_of(&api, "main"), sandbox.remote_tip(&remote));
    assert_eq!(sandbox.git(&api, &["stash", "list"]), "");
}

/// SYNC-021
#[test]
fn reset_without_terminal_or_yes_fails() {
    let sandbox = Sandbox::new();
    let (_remote, api) = conflicting_edit(&sandbox);
    let before = sandbox.commit_of(&api, "origin/main");

    let run = sandbox.gitctl(&["sync", "--reset"]);
    assert_eq!(run.code, 1);
    assert_eq!(
        sandbox.commit_of(&api, "origin/main"),
        before,
        "nothing should be fetched"
    );
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-021
#[cfg(target_os = "macos")]
#[test]
fn reset_in_a_terminal_asks_first() {
    use std::io::{Read, Write};
    use std::process::Stdio;

    let sandbox = Sandbox::new();
    let (_remote, api) = conflicting_edit(&sandbox);
    let edit = || fs::read_to_string(api.join("README")).unwrap();
    // Returns the exit code and what the terminal shows.
    let reset = |answer: &str| {
        // `script` runs a command in a terminal of its own and types its input there.
        let gitctl = env!("CARGO_BIN_EXE_gitctl");
        let args = ["-q", "/dev/null", gitctl, "sync", "--reset"];
        let mut script = sandbox
            .command("script", &sandbox.root(), &args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = script.stdin.take().unwrap();
        let mut stdout = script.stdout.take().unwrap();
        let mut shown = Vec::new();
        let mut byte = [0];
        while !shown.ends_with(b"Continue? [y/N] ") {
            assert_eq!(stdout.read(&mut byte).unwrap(), 1, "it did not ask");
            shown.push(byte[0]);
        }
        stdin.write_all(answer.as_bytes()).unwrap();
        stdout.read_to_end(&mut shown).unwrap();
        let code = script.wait().unwrap().code().unwrap();
        (code, String::from_utf8(shown).unwrap())
    };

    let (code, _) = reset("n\n");
    assert_eq!(code, 1);
    assert_eq!(edit(), "my edit\n");

    let (code, shown) = reset("y\n");
    assert_eq!(code, 0, "{shown}");
    assert_ne!(edit(), "my edit\n");
    assert_eq!(sandbox.git(&api, &["stash", "list"]).lines().count(), 1);
}

/// SYNC-022
#[test]
fn second_run_changes_nothing() {
    let sandbox = Sandbox::new();
    let (_remote, api) = clean_feature_branch(&sandbox);
    sandbox.sync(&[]);
    let head = sandbox.commit_of(&api, "HEAD");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "up-to-date");
    assert_eq!(sandbox.commit_of(&api, "HEAD"), head);
}

/// SYNC-023
#[test]
fn text_and_json_report_the_same_run() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("repo", "main");
    for path in ["b", "a", "c"] {
        sandbox.clone(&remote, path);
    }
    let diverging = sandbox.root().join("c");
    sandbox.commit(&diverging, "local.txt", "mine\n");
    sandbox.push(&remote, "README", "second\n");
    sandbox.clone(&remote, "d");

    let json = sandbox.gitctl(&["-o", "json", "sync", "--fetch-only"]);
    let text = sandbox.gitctl(&["sync", "--fetch-only"]);
    assert_eq!(json.code, text.code);

    let lines: Vec<&str> = text.stdout.lines().collect();
    let repos: Vec<&str> = lines[..4]
        .iter()
        .map(|line| line.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(repos, ["a", "b", "c", "d"]);
    assert_eq!(lines[4], "4 repos: 4 fetched");

    let document: Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(document["version"], 1);
    assert_eq!(document["summary"]["repos"], 4);
    assert_eq!(document["summary"]["outcomes"]["fetched"], 4);
    assert_eq!(
        json.outcomes().keys().collect::<Vec<_>>(),
        ["a", "b", "c", "d"]
    );

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("a"), "updated");
    assert_eq!(run.outcome("c"), "skipped:diverged");
    assert_eq!(run.outcome("d"), "up-to-date");
    assert_eq!(run.code, 0);

    let quiet = sandbox.gitctl(&["-q", "sync"]);
    assert_eq!(
        quiet.stdout,
        "c   skipped:diverged   main has 1 commit that origin/main does not\n4 repos: 3 up-to-date, 1 skipped:diverged\n"
    );
}

/// SYNC-024
#[test]
fn piped_output_has_no_progress() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    sandbox.clone(&remote, "api");

    let run = sandbox.gitctl(&["sync"]);
    assert_eq!(run.stderr, "");
    assert!(!run.stdout.contains('\r'));
}

/// SYNC-025
#[test]
fn option_like_default_branch_is_never_an_option() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    let api = sandbox.clone(&remote, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "feature"]);
    sandbox.git(
        &remote.path,
        &["update-ref", "refs/heads/--orphan=evil", "main"],
    );
    sandbox.git(
        &remote.path,
        &["symbolic-ref", "HEAD", "refs/heads/--orphan=evil"],
    );

    let run = sandbox.sync(&[]);
    // git refuses the name as a branch, so the repo cannot be synced, but no
    // option was injected: no orphan branch, still on feature.
    assert_eq!(run.outcome("api"), "error:git");
    assert_eq!(sandbox.current_branch(&api), "feature");
    assert!(
        !sandbox
            .git_output(
                &api,
                &["rev-parse", "--verify", "--quiet", "refs/heads/evil"]
            )
            .status
            .success()
    );
}

/// SYNC-026
#[test]
fn sha256_repos_sync() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote_with_init_args("api", "main", &["--object-format=sha256"]);
    let api = sandbox.clone(&remote, "api");
    sandbox.push(&remote, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(sandbox.commit_of(&api, "HEAD").len(), 64);
}

/// ROOT-008
#[test]
fn sync_stops_on_a_config_it_cannot_use() {
    let two_sources = format!("{CONFIG}{CONFIG}");
    let unknown_key = format!("{CONFIG}\n[sync]\nexcludes = []\n");
    let invalid_value = format!("{CONFIG}\n[sync]\njobs = 0\n");
    for (config, problem) in [
        ("", "missing field `source`"),
        (two_sources.as_str(), "duplicate key"),
        (unknown_key.as_str(), "unknown field `excludes`"),
        (invalid_value.as_str(), "nonzero"),
        ("[source", "line 1"),
    ] {
        let sandbox = Sandbox::with_config(config);
        sandbox.repo("web");
        let run = sandbox.gitctl(&["sync"]);
        assert_eq!(run.code, 1, "{config}");
        assert_eq!(run.stdout, "", "{config}");
        assert!(run.stderr.contains("config.toml"), "{}", run.stderr);
        assert!(run.stderr.contains(problem), "{}", run.stderr);
    }
}

/// ROOT-008
#[test]
fn sync_stops_when_the_config_is_missing() {
    let sandbox = Sandbox::with_config(CONFIG);
    fs::remove_file(sandbox.path("root/.gitctl/config.toml")).unwrap();
    let run = sandbox.gitctl(&["sync"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.starts_with("error: cannot read"),
        "{}",
        run.stderr
    );
}

/// ROOT-009
#[test]
fn sync_applies_the_config_and_adds_the_excludes() {
    let sandbox = Sandbox::with_config(&format!(
        "{CONFIG}\nexclude = [\"archive/*\"]\n[sync]\njobs = 2\ntimeout = \"1m\"\n"
    ));
    for repo in ["archive/old", "tools/cli", "web"] {
        sandbox.repo(repo);
    }
    assert_eq!(
        sandbox.gitctl(&["-o", "json", "sync"]).repos(),
        ["tools/cli", "web"]
    );
    assert_eq!(
        sandbox
            .gitctl(&["-o", "json", "sync", "--exclude", "tools/*"])
            .repos(),
        ["web"]
    );
}

/// ROOT-009
#[cfg(unix)]
#[test]
fn the_timeout_flag_wins_over_the_config() {
    let sandbox = Sandbox::with_config(&format!("{CONFIG}\n[sync]\ntimeout = \"1s\"\n"));
    let repo = sandbox.repo("web");
    // A remote that takes 3 seconds to fail.
    sandbox.git(&repo, &["remote", "add", "origin", "ext::sleep 3"]);
    sandbox.git(&repo, &["config", "protocol.ext.allow", "always"]);

    let run = sandbox.gitctl(&["sync"]);
    assert!(run.stdout.contains("error:timeout"), "{}", run.stdout);
    let run = sandbox.gitctl(&["sync", "--timeout", "1m"]);
    assert!(run.stdout.contains("error:fetch"), "{}", run.stdout);
}

/// ROOT-009
#[cfg(unix)]
#[test]
fn the_jobs_flag_wins_over_the_config() {
    let sandbox = Sandbox::with_config(&format!("{CONFIG}\n[sync]\njobs = 1\n"));
    // Each fetch notes when it starts and ends, so overlaps can be seen.
    let log = sandbox.path("log");
    let script = sandbox.path("remote.sh");
    fs::write(
        &script,
        format!(
            "echo start >> {0}\nsleep 1\necho end >> {0}\n",
            log.display()
        ),
    )
    .unwrap();
    for name in ["a", "b"] {
        let repo = sandbox.repo(name);
        let url = format!("ext::sh {}", script.display());
        sandbox.git(&repo, &["remote", "add", "origin", &url]);
        sandbox.git(&repo, &["config", "protocol.ext.allow", "always"]);
    }

    sandbox.gitctl(&["sync"]);
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "start\nend\nstart\nend\n"
    );
    fs::remove_file(&log).unwrap();
    sandbox.gitctl(&["sync", "--jobs", "2"]);
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "start\nstart\nend\nend\n"
    );
}

/// ROOT-010
#[test]
fn sync_covers_the_whole_root_from_any_folder_in_it() {
    let sandbox = Sandbox::with_config(CONFIG);
    let api = sandbox.repo("platform/api");
    sandbox.repo("web");
    let inside_repo = api.join("src");
    fs::create_dir(&inside_repo).unwrap();

    for dir in [
        sandbox.root(),
        sandbox.path("root/platform"),
        api,
        inside_repo,
    ] {
        let run = sandbox.gitctl_in(&dir, &["-o", "json", "sync"]);
        assert_eq!(run.repos(), ["platform/api", "web"], "{}", dir.display());
        let run = sandbox.gitctl_in(&dir, &["-o", "json", "sync", "--include", "platform/*"]);
        assert_eq!(run.repos(), ["platform/api"], "{}", dir.display());
    }
    let run = sandbox.gitctl_in(
        sandbox.dir.path(),
        &["-C", "root/platform", "-o", "json", "sync"],
    );
    assert_eq!(run.repos(), ["platform/api", "web"]);
}

/// ROOT-011
#[test]
fn sync_outside_a_root_works_on_the_folder_and_does_not_run_glab() {
    let sandbox = Sandbox::new();
    sandbox.repo("platform/api");
    sandbox.repo("web");
    let run = sandbox.gitctl_in(&sandbox.path("root/platform"), &["-o", "json", "sync"]);
    assert_eq!(run.repos(), ["api"]);
    assert_eq!(sandbox.glab_calls(), "");
}

/// ROOT-013
#[test]
fn sync_is_limited_to_the_include_of_the_config() {
    let sandbox = Sandbox::with_config(&format!(
        "{CONFIG}include = [\"platform/**\"]\nexclude = [\"platform/old\"]\n"
    ));
    for repo in ["platform/api", "platform/old", "platform/team/web", "tools"] {
        sandbox.repo(repo);
    }
    let sync = |args: &[&str]| {
        let mut all = vec!["-o", "json", "sync"];
        all.extend(args);
        sandbox.gitctl(&all).repos()
    };
    assert_eq!(sync(&[]), ["platform/api", "platform/team/web"]);
    assert_eq!(sync(&["--include", "**/api"]), ["platform/api"]);
    assert_eq!(sync(&["--include", "tools"]), Vec::<String>::new());
    assert_eq!(sync(&["--include", "platform/old"]), Vec::<String>::new());
}

/// CLONE-001
#[test]
fn sync_clones_the_whole_group() {
    let sandbox = Sandbox::with_projects(&[]);
    let mut fork = project("acme/a/b/fork");
    fork["forked_from_project"] = json!({ "id": 1 });
    // glab prints one array per page.
    let first = json!([project("acme/web"), project("acme/platform/api")]);
    sandbox.glab("projects.json", &format!("{first}{}", json!([fork])));
    let web = sandbox.remote("acme/web", "trunk");
    sandbox.remote("acme/platform/api", "main");
    sandbox.remote("acme/a/b/fork", "main");

    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["a/b/fork", "platform/api", "web"]);
    for repo in run.repos() {
        assert_eq!(run.outcome(&repo), "cloned", "{repo}");
    }
    assert_eq!(run.message("web"), "cloned trunk");
    let clone = sandbox.root().join("web");
    assert_eq!(sandbox.current_branch(&clone), "trunk");
    assert_eq!(sandbox.commit_of(&clone, "HEAD"), sandbox.remote_tip(&web));
    assert_eq!(sandbox.git(&clone, &["remote"]), "origin");
    assert_eq!(sandbox.git(&clone, &["status", "--porcelain"]), "");
    assert_eq!(
        entries(&sandbox.root()),
        [".gitctl", "a", "platform", "web"]
    );
}

/// CLONE-002
#[test]
fn archived_deleted_and_shared_projects_are_not_cloned() {
    let mut deleted = project("acme/deleted");
    deleted["marked_for_deletion_on"] = json!("2026-12-01");
    let sandbox =
        Sandbox::with_projects(&[archived("acme/old"), archived("acme/on-disk"), deleted]);
    for name in ["acme/old", "acme/deleted"] {
        sandbox.remote(name, "main");
    }
    let on_disk = sandbox.remote("acme/on-disk", "main");
    sandbox.clone(&on_disk, "on-disk");
    sandbox.push(&on_disk, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["on-disk"]);
    assert_eq!(run.outcome("on-disk"), "updated");
    // Shared projects are left out by GitLab itself.
    assert!(sandbox.glab_calls().contains("with_shared=false"));
}

/// CLONE-003
#[test]
fn a_group_that_cannot_be_listed_stops_the_sync() {
    let sandbox = Sandbox::with_projects(&[project("acme/new"), project("acme/web")]);
    sandbox.remote("acme/new", "main");
    let remote = sandbox.remote("acme/web", "main");
    let web = sandbox.clone(&remote, "web");
    let before = sandbox.commit_of(&web, "origin/main");
    sandbox.push(&remote, "README", "second\n");
    let fails = |command: Command, advice: &str| {
        let run = run(command);
        assert_eq!(run.code, 1);
        assert_eq!(run.stdout, "");
        assert!(run.stderr.contains(advice), "{}", run.stderr);
        assert!(run.stderr.contains("--no-clone"), "{}", run.stderr);
        assert_eq!(sandbox.commit_of(&web, "origin/main"), before);
        assert_eq!(entries(&sandbox.root()), [".gitctl", "web"]);
    };
    let sync = || sandbox.gitctl_command(&sandbox.root(), &["sync"]);

    let mut without_glab = sync();
    without_glab.env("PATH", sandbox.path("glab"));
    fails(without_glab, "glab is not installed");

    sandbox.glab("failure", "glab: 502 Bad Gateway (HTTP 502)");
    fails(sync(), "try again");

    sandbox.glab("logged-out", "glab: 401 Unauthorized (HTTP 401)");
    fails(sync(), "glab auth login --hostname gitlab.com");
}

/// CLONE-003
#[test]
fn a_glab_that_answers_something_else_is_an_error_that_says_what_to_do() {
    let sandbox = Sandbox::with_projects(&[project("acme/web")]);
    let fails = || {
        let run = sandbox.gitctl(&["sync"]);
        assert_eq!(run.code, 1);
        assert!(!sandbox.path("root/web").exists());
        run.stderr
    };
    sandbox.glab("protocol-failure", "glab: cannot read its config");
    let error = fails();
    for part in [
        "whether to clone over SSH or HTTPS: cannot read its config",
        "Run `glab config set git_protocol ssh --host gitlab.com`",
    ] {
        assert!(error.contains(part), "{error}");
    }

    sandbox.glab("projects.json", "<html>Sign in</html>");
    let error = fails();
    for part in [
        "cannot read the list of gitlab.com/acme that glab printed",
        "Update glab",
    ] {
        assert!(error.contains(part), "{error}");
    }
}

/// CLONE-004
#[test]
fn missing_repos_are_cloned_and_the_others_synced() {
    let sandbox = Sandbox::with_projects(&[project("acme/new"), project("acme/web")]);
    sandbox.remote("acme/new", "main");
    let remote = sandbox.remote("acme/web", "main");
    sandbox.clone(&remote, "web");
    sandbox.push(&remote, "README", "second\n");
    sandbox.repo("mine");

    let run = sandbox.gitctl(&["sync"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "mine   skipped:no-origin   no remote named origin\n\
         new    cloned              cloned main\n\
         web    updated             fast-forwarded main 1 commit\n\
         3 repos: 1 cloned, 1 updated, 1 skipped:no-origin\n"
    );
}

/// CLONE-005
#[test]
fn projects_left_out_are_not_cloned() {
    let names = ["acme/platform/api", "acme/platform/web", "acme/tools"];
    let sandbox = Sandbox::with_projects(&names.map(project));
    for name in names {
        sandbox.remote(name, "main");
    }
    let run = sandbox.sync(&["--include", "platform/*", "--exclude", "*/web"]);
    assert_eq!(run.repos(), ["platform/api"]);

    sandbox.configure("include = [\"platform/**\"]\nexclude = [\"platform/web\"]");
    assert_eq!(sandbox.sync(&[]).repos(), ["platform/api"]);
    assert_eq!(entries(&sandbox.root()), [".gitctl", "platform"]);
    assert_eq!(entries(&sandbox.path("root/platform")), ["api"]);
}

/// CLONE-006
#[test]
fn an_empty_folder_is_cloned_into() {
    let sandbox = Sandbox::with_projects(&[project("acme/platform/api")]);
    sandbox.remote("acme/platform/api", "main");
    let target = sandbox.path("root/platform/api");
    fs::create_dir_all(&target).unwrap();

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("platform/api"), "cloned");
    assert!(target.join("README").is_file());
}

/// CLONE-007
#[test]
fn a_path_that_is_taken_is_left_alone() {
    let names = ["acme/file", "acme/folder", "acme/worktree", "acme/repo/in"];
    let sandbox = Sandbox::with_projects(&names.map(project));
    for name in names {
        sandbox.remote(name, "main");
    }
    let root = sandbox.root();
    fs::write(root.join("file"), "mine").unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join("folder/notes"), "mine").unwrap();
    let other = sandbox.remote("other", "main");
    let repo = sandbox.clone(&other, "repo");
    sandbox.git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "wt", "../worktree"],
    );

    let run = sandbox.sync(&[]);
    assert_eq!(run.code, 0);
    for (name, reason) in [
        ("file", "file exists and is not a folder"),
        ("folder", "folder exists and is not a repo"),
        ("worktree", "worktree is a linked worktree"),
        ("repo/in", "repo is a repo and would hold it"),
    ] {
        assert_eq!(run.outcome(name), "skipped:path-taken", "{name}");
        assert_eq!(run.message(name), reason);
    }
    assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "mine");
    assert_eq!(entries(&root.join("folder")), ["notes"]);
    assert_eq!(sandbox.current_branch(&root.join("worktree")), "wt");
    assert!(!root.join("repo/in").exists());
}

/// CLONE-008
#[test]
fn a_failed_clone_leaves_nothing_and_others_continue() {
    let sandbox = Sandbox::with_projects(&[
        project("acme/fine"),
        project("acme/gone"),
        project_at("acme/slow", "ssh://git@example.invalid/acme/slow.git"),
    ]);
    sandbox.remote("acme/fine", "main");
    let marker = sandbox.slow_ssh();

    let run = sandbox.sync(&["--timeout", "2s"]);
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("fine"), "cloned");
    assert_eq!(run.outcome("gone"), "error:clone");
    assert_eq!(run.outcome("slow"), "error:timeout");
    let message = run.message("slow");
    assert!(message.contains("--timeout"), "{message}");
    assert_eq!(entries(&sandbox.root()), [".gitctl", "fine"]);

    thread::sleep(Duration::from_secs(4));
    assert!(!marker.exists(), "the ssh started by git kept running");
}

/// CLONE-008
#[test]
fn a_clone_that_needs_a_password_fails_without_asking() {
    use std::io::{Read, Write};

    let sandbox = Sandbox::with_projects(&[project("acme/private")]);
    // A host that wants a login for everything.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\n\
                  Content-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    sandbox.add_git_config(&format!(
        "[url \"http://{address}/\"]\ninsteadOf = git@gitlab.com:acme/\n"
    ));

    let run = sandbox.sync(&["--timeout", "20s"]);
    assert_eq!(run.outcome("private"), "error:clone");
    let message = run.message("private");
    assert!(message.contains("could not read Username"), "{message}");
    assert_eq!(entries(&sandbox.root()), [".gitctl"]);
}

/// CLONE-008
#[cfg(unix)]
#[test]
fn a_clone_that_cannot_be_written_does_not_stop_the_others() {
    let sandbox = Sandbox::with_projects(&[project("acme/closed/api"), project("acme/web")]);
    for path in ["acme/closed/api", "acme/web"] {
        sandbox.remote(path, "main");
    }
    let closed = sandbox.path("root/closed");
    fs::create_dir(&closed).unwrap();
    let Some(run) = with_mode(&closed, 0o555, || sandbox.sync(&[])) else {
        return;
    };
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("web"), "cloned");
    assert_eq!(run.outcome("closed/api"), "error:clone");
    let message = run.message("closed/api");
    assert!(
        message.starts_with("cannot write to its folder: "),
        "{message}"
    );
}

/// CLONE-009
#[test]
fn unfinished_clones_are_removed_by_the_next_sync() {
    let sandbox = Sandbox::with_projects(&[project("acme/platform/api")]);
    sandbox.remote("acme/platform/api", "main");
    let left = sandbox.repo("platform/.gitctl-clone-1-0");
    fs::write(left.join("half"), "").unwrap();

    // Not a repo for the runs that do not clone either.
    assert_eq!(sandbox.sync(&["--no-clone"]).repos(), Vec::<String>::new());
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["platform/api"]);
    assert_eq!(run.outcome("platform/api"), "cloned");
    assert_eq!(entries(&sandbox.path("root/platform")), ["api"]);
}

/// CLONE-009
#[test]
fn a_killed_sync_can_be_run_again() {
    let slow = "ssh://git@example.invalid/acme/platform/api.git";
    let sandbox = Sandbox::with_projects(&[project_at("acme/platform/api", slow)]);
    sandbox.remote("acme/platform/api", "main");
    sandbox.slow_ssh();
    let platform = sandbox.path("root/platform");
    let mut killed = sandbox.start_cloning();
    killed.kill().unwrap();
    killed.wait().unwrap();
    assert!(!platform.join("api").exists());
    if cfg!(windows) {
        // git, which outlives gitctl here, keeps its folder from being removed.
        thread::sleep(Duration::from_secs(5));
    }

    sandbox.lists(&[project("acme/platform/api")]);
    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("platform/api"), "cloned");
    assert_eq!(entries(&platform), ["api"]);
}

/// CLONE-010
#[test]
fn a_second_sync_in_the_same_root_stops() {
    let slow = "ssh://git@example.invalid/acme/slow.git";
    let sandbox = Sandbox::with_projects(&[project_at("acme/slow", slow)]);
    sandbox.slow_ssh();
    let inside = sandbox.path("root/inside");
    fs::create_dir(&inside).unwrap();
    let mut first = sandbox.start_cloning();
    let calls = sandbox.glab_calls();

    for args in [vec!["sync"], vec!["sync", "--fetch-only"]] {
        let run = sandbox.gitctl_in(&inside, &args);
        assert_eq!(run.code, 1);
        assert_eq!(run.stdout, "");
        assert!(
            run.stderr.contains("another gitctl command"),
            "{}",
            run.stderr
        );
    }
    assert_eq!(sandbox.glab_calls(), calls);
    assert_eq!(unfinished_clones(&sandbox.root()).len(), 1);

    first.wait().unwrap();
    // The lock file stays and means nothing on its own.
    assert!(sandbox.path("root/.gitctl/root.lock").exists());
    assert_eq!(sandbox.sync(&["--no-clone"]).code, 0);
}

/// CLONE-010
#[cfg(unix)]
#[test]
fn a_root_that_cannot_be_locked_is_not_changed() {
    let sandbox = Sandbox::with_projects(&[project("acme/web")]);
    sandbox.remote("acme/web", "main");
    for args in [&["sync"][..], &["doctor", "--fix"]] {
        let run = || sandbox.gitctl(args);
        let Some(run) = with_mode(&sandbox.path("root/.gitctl"), 0o555, run) else {
            return;
        };
        assert_eq!(run.code, 1);
        assert!(
            run.stderr.starts_with("error: cannot lock "),
            "{}",
            run.stderr
        );
        assert!(!sandbox.path("root/web").exists());
    }
}

/// MATCH-008, which replaces CLONE-011 and GITHUB-010
#[test]
fn nothing_is_cloned_when_asked_not_to() {
    let sandbox = Sandbox::with_projects(&[project("acme/new"), project("acme/web")]);
    sandbox.remote("acme/new", "main");
    let web = sandbox.clone_project("acme/web", "web");
    sandbox.clone_project("ana/notes", "notes");
    sandbox.push(&web, "README", "second\n");
    sandbox.answers("ana/notes", &project("ana/notes"));

    for (args, outcome) in [
        (vec!["--fetch-only"], "fetched"),
        (vec!["--fetch-only", "--no-clone"], "fetched"),
        (vec!["--no-clone"], "updated"),
    ] {
        let run = sandbox.sync(&args);
        assert_eq!(run.repos(), ["notes", "web"]);
        assert_eq!(run.outcome("web"), outcome);
        assert_eq!(run.stderr, "");
        let warnings = run.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!((&*warnings[0].0, &*warnings[0].1), ("notes", "not-listed"));
    }
}

/// MATCH-008
#[test]
fn what_is_on_disk_is_synced_without_a_login_if_nothing_is_to_be_cloned() {
    let sandbox = Sandbox::with_projects(&[project("acme/new"), project("acme/web")]);
    let web = sandbox.clone_project("acme/web", "web");
    sandbox.clone_project("ana/notes", "notes");
    sandbox.push(&web, "README", "second\n");
    sandbox.glab("logged-out", "not logged in");

    for (arg, outcome) in [("--fetch-only", "fetched"), ("--no-clone", "updated")] {
        let run = sandbox.sync(&[arg]);
        assert_eq!(run.repos(), ["notes", "web"]);
        assert_eq!(run.outcome("web"), outcome);
        assert_eq!(run.warnings(), []);
        for text in ["not compared", "not logged in"] {
            assert!(run.stderr.contains(text), "{}", run.stderr);
        }
    }
}

/// CLONE-012
#[test]
fn a_project_without_commits_is_cloned() {
    let sandbox = Sandbox::with_projects(&[project("acme/empty")]);
    let remote = sandbox.path("remotes/acme/empty.git");
    fs::create_dir_all(&remote).unwrap();
    sandbox.git(&remote, &["init", "--quiet", "--bare"]);

    let run = sandbox.sync(&[]);
    assert_eq!(run.code, 0);
    assert_eq!(run.outcome("empty"), "cloned");
    assert_eq!(run.message("empty"), "cloned, with no commits to check out");
    assert!(sandbox.path("root/empty/.git").is_dir());
}

/// CLONE-013
#[test]
fn unsafe_paths_and_urls_are_refused() {
    let sandbox = Sandbox::with_projects(&[]);
    let marker = sandbox.path("ran");
    let touch = format!("touch {}", marker.to_str().unwrap().replace('\\', "/"));
    let paths = [
        "acme/../evil",
        "acme//evil",
        "acme/./evil",
        "acme/a/.git/hooks",
        "acme/.gitctl/evil",
        "/etc/evil",
        "other/evil",
    ];
    let urls = [
        ("acme/ext", format!("ext::sh -c '{touch}'")),
        ("acme/option", format!("--upload-pack={touch}")),
        ("acme/ssh", format!("ssh://-oProxyCommand={touch}/x")),
        (
            "acme/local",
            sandbox
                .path("remotes/acme/fine.git")
                .to_str()
                .unwrap()
                .to_owned(),
        ),
    ];
    let good_url = "git@gitlab.com:acme/fine.git";
    let mut projects = vec![project("acme/fine")];
    projects.extend(paths.map(|path| project_at(path, good_url)));
    projects.extend(urls.iter().map(|(path, url)| project_at(path, url)));
    sandbox.lists(&projects);
    sandbox.remote("acme/fine", "main");
    sandbox.add_git_config("[protocol \"ext\"]\nallow = always\n");
    let around = entries(sandbox.dir.path());

    let run = sandbox.sync(&[]);
    assert_eq!(run.code, 1);
    let outcomes = run.outcomes();
    assert_eq!(outcomes.len(), projects.len());
    for (repo, (outcome, message)) in outcomes {
        let expected = if repo == "fine" {
            "cloned"
        } else {
            "error:unsafe-remote"
        };
        assert_eq!(outcome, expected, "{repo}: {message}");
    }
    assert!(!marker.exists());
    assert_eq!(entries(&sandbox.root()), [".gitctl", "fine"]);
    assert_eq!(entries(sandbox.dir.path()), around);
}

/// CLONE-013
#[cfg(unix)]
#[test]
fn a_symbolic_link_does_not_lead_a_clone_outside() {
    let sandbox = Sandbox::with_projects(&[project("acme/link/api")]);
    sandbox.remote("acme/link/api", "main");
    let outside = sandbox.path("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, sandbox.path("root/link")).unwrap();

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("link/api"), "error:unsafe-remote");
    assert_eq!(entries(&outside), Vec::<String>::new());
}

/// CLONE-014
#[test]
fn git_config_for_a_folder_applies_to_clones_in_it() {
    let sandbox = Sandbox::with_projects(&[
        project_at("acme/platform/api", "ssh://git@example.invalid/api.git"),
        project_at("acme/web", "ssh://git@example.invalid/web.git"),
    ]);
    let used = |name: &str| sandbox.path(name).to_str().unwrap().replace('\\', "/");
    sandbox.fake_ssh(&format!("echo >> '{}'; false", used("default-ssh")));
    let own = format!(
        "[core]\nsshCommand = \"echo >> '{}'; false\"\n",
        used("platform-ssh")
    );
    fs::write(sandbox.path("platform-config"), own).unwrap();
    sandbox.add_git_config("[includeIf \"gitdir:**/root/platform/\"]\npath = platform-config\n");

    sandbox.sync(&["--include", "platform/api"]);
    assert!(sandbox.path("platform-ssh").exists());
    assert!(!sandbox.path("default-ssh").exists());
    sandbox.sync(&["--include", "web"]);
    assert!(sandbox.path("default-ssh").exists());
}

/// CLONE-015
#[test]
fn clones_use_the_protocol_set_in_glab() {
    let sandbox = Sandbox::with_projects(&[project("acme/web")]);
    sandbox.remote("acme/web", "main");
    let web = sandbox.path("root/web");
    for (protocol, url) in [
        ("ssh", "git@gitlab.com:acme/web.git"),
        ("https", "https://gitlab.com/acme/web.git"),
    ] {
        sandbox.glab("protocol", protocol);
        // That it can be cloned at all is due to an `insteadOf` rule.
        assert_eq!(sandbox.sync(&[]).outcome("web"), "cloned");
        assert_eq!(
            sandbox.git(&web, &["config", "--get", "remote.origin.url"]),
            url
        );
        fs::remove_dir_all(&web).unwrap();
    }
    assert!(
        sandbox
            .glab_calls()
            .contains("config get git_protocol --host gitlab.com")
    );
}

/// CLONE-016
#[test]
fn a_repo_that_is_elsewhere_in_the_root_is_not_cloned_again() {
    let sandbox = Sandbox::with_projects(&[project("acme/platform/api"), project("acme/web")]);
    for (path, url) in [
        ("old/api", "https://gitlab.com/acme/platform/api"),
        ("old/web", "ssh://git@GitLab.com:22/acme/web.git"),
    ] {
        let repo = sandbox.repo(path);
        sandbox.git(&repo, &["remote", "add", "origin", url]);
    }
    // Without the rules, the URLs are compared as they are. The clones are left
    // out, so nothing connects to the real host.
    fs::write(sandbox.path("gitconfig"), "").unwrap();

    let run = sandbox.sync(&["--exclude", "old/*"]);
    assert_eq!(run.repos(), ["platform/api", "web"]);
    for (repo, place) in [("platform/api", "old/api"), ("web", "old/web")] {
        assert_eq!(run.outcome(repo), "skipped:cloned-elsewhere");
        assert_eq!(run.message(repo), format!("already cloned at {place}"));
    }
    assert_eq!(entries(&sandbox.root()), [".gitctl", "old"]);
}

fn warning(repo: &str, code: &str, message: &str) -> (String, String, String) {
    (repo.to_owned(), code.to_owned(), message.to_owned())
}

/// CLONE-016
#[test]
fn a_repo_that_is_elsewhere_is_synced_as_usual() {
    let sandbox = Sandbox::with_projects(&[project("acme/platform/api")]);
    let remote = sandbox.remote("acme/platform/api", "main");
    let clone = sandbox.clone(&remote, "mine");
    sandbox.git(
        &clone,
        &[
            "remote",
            "set-url",
            "origin",
            "https://gitlab.com/acme/platform/api.git",
        ],
    );
    sandbox.push(&remote, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("mine"), "updated");
    assert_eq!(run.outcome("platform/api"), "skipped:cloned-elsewhere");
}

/// CLONE-017
#[test]
fn a_second_sync_of_a_root_changes_nothing() {
    let sandbox = Sandbox::with_projects(&[project("acme/a/api"), project("acme/web")]);
    sandbox.remote("acme/a/api", "main");
    sandbox.remote("acme/web", "main");
    sandbox.sync(&[]);
    let web = sandbox.path("root/web");
    let head = sandbox.commit_of(&web, "HEAD");

    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["a/api", "web"]);
    assert_eq!(run.outcome("a/api"), "up-to-date");
    assert_eq!(run.outcome("web"), "up-to-date");
    assert_eq!(sandbox.commit_of(&web, "HEAD"), head);
}

/// CLONE-018
#[test]
fn an_archived_project_is_cloned_when_named() {
    let sandbox = Sandbox::with_projects(&[archived("acme/platform/old")]);
    sandbox.remote("acme/platform/old", "main");
    let none = Vec::<String>::new();
    let old = "platform/old";

    assert_eq!(sandbox.sync(&["--include", "platform/*"]).repos(), none);
    assert_eq!(
        sandbox.sync(&["--include", old, "--exclude", old]).repos(),
        none
    );
    sandbox.configure("include = [\"tools/**\"]");
    assert_eq!(sandbox.sync(&["--include", old]).repos(), none);

    sandbox.configure("");
    assert_eq!(sandbox.sync(&["--include", old]).outcome(old), "cloned");
    fs::remove_dir_all(sandbox.path("root/platform")).unwrap();
    sandbox.configure("include = [\"**\", \"platform/old\"]");
    assert_eq!(sandbox.sync(&[]).outcome(old), "cloned");
}

/// CLONE-019
#[test]
fn a_deleted_repo_is_cloned_again_unless_excluded() {
    let sandbox = Sandbox::with_projects(&[project("acme/web")]);
    sandbox.remote("acme/web", "main");
    let web = sandbox.path("root/web");
    sandbox.sync(&[]);
    fs::remove_dir_all(&web).unwrap();
    assert_eq!(sandbox.sync(&[]).outcome("web"), "cloned");

    fs::remove_dir_all(&web).unwrap();
    sandbox.configure("exclude = [\"web\"]");
    assert_eq!(sandbox.sync(&[]).repos(), Vec::<String>::new());
    assert!(!web.exists());
}

/// CLONE-020
#[test]
fn y_is_short_for_yes() {
    let sandbox = Sandbox::new();
    let (remote, api) = conflicting_edit(&sandbox);
    let run = sandbox.sync(&["--reset", "-y"]);
    assert_eq!(run.outcome("api"), "reset");
    assert_eq!(sandbox.commit_of(&api, "HEAD"), sandbox.remote_tip(&remote));
}

/// CLONE-021
#[test]
fn sync_has_no_listing_line_when_piped() {
    let sandbox = Sandbox::with_projects(&[]);
    for args in [vec!["sync"], vec!["-o", "json", "sync"]] {
        let run = sandbox.gitctl(&args);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert_eq!(run.stderr, "");
        assert!(!run.stdout.contains("listing"), "{}", run.stdout);
    }
}

/// CLONE-021
#[cfg(target_os = "macos")]
#[test]
fn sync_shows_a_listing_line_in_a_terminal() {
    let sandbox = Sandbox::with_projects(&[]);
    // `script` runs a command in a terminal of its own and prints what it shows.
    let gitctl = env!("CARGO_BIN_EXE_gitctl");
    let args = ["-q", "/dev/null", gitctl, "sync"];
    let run = run(sandbox.command("script", &sandbox.root(), &args));
    assert_eq!(run.code, 0, "{}", run.stdout);
    let (_, after) = run.stdout.split_once("listing gitlab.com/acme...").unwrap();
    assert!(after.starts_with("\r\x1b[2K"), "{after}");
}

/// CLONE-022
#[cfg(unix)]
#[test]
fn an_interrupted_sync_stops_git_too() {
    for signal in ["-INT", "-TERM"] {
        let slow = "ssh://git@example.invalid/acme/slow.git";
        let sandbox = Sandbox::with_projects(&[project_at("acme/slow", slow)]);
        let marker = sandbox.slow_ssh();
        let mut sync = sandbox.start_cloning();
        let status = Command::new("kill")
            .args([signal, &sync.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(sync.wait().unwrap().code(), Some(1), "{signal}");
        assert!(!sandbox.path("root/slow").exists());

        thread::sleep(Duration::from_secs(4));
        assert!(!marker.exists(), "the ssh started by git kept running");
    }
}

/// A clone that git takes 5 seconds to fast-forward, holding its index lock.
/// The file `update-started` appears once it does.
#[cfg(unix)]
fn slow_update(sandbox: &Sandbox) -> PathBuf {
    let remote = sandbox.remote("api", "main");
    sandbox.push(&remote, ".gitattributes", "README filter=slow\n");
    let api = sandbox.clone(&remote, "api");
    sandbox.push(&remote, "README", "second\n");
    let started = sandbox.path("update-started");
    sandbox.add_git_config(&format!(
        "[filter \"slow\"]\nsmudge = \"echo > '{}'; sleep 5; cat\"\n",
        started.display()
    ));
    api
}

/// CLONE-022
#[cfg(unix)]
#[test]
fn an_interrupted_update_leaves_no_git_lock() {
    let sandbox = Sandbox::new();
    let api = slow_update(&sandbox);
    let mut sync = sandbox.start_sync("update-started");
    assert!(api.join(".git/index.lock").exists());
    let status = Command::new("kill")
        .args(["-INT", &sync.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(sync.wait().unwrap().code(), Some(1));
    assert!(!api.join(".git/index.lock").exists());
}

/// SYNC-017
#[cfg(unix)]
#[test]
fn an_update_that_times_out_leaves_no_git_lock() {
    let sandbox = Sandbox::new();
    let api = slow_update(&sandbox);
    let run = sandbox.sync(&["--timeout", "2s"]);
    assert_eq!(run.outcome("api"), "error:timeout");
    assert!(sandbox.path("update-started").exists());
    assert!(!api.join(".git/index.lock").exists());
}

/// GITHUB-002
#[test]
fn sync_clones_the_private_repos_of_the_users_own_account() {
    let sandbox = Sandbox::with_github("ana", "User", &[github_repo("ana/public")]);
    let readable = ["ana/public", "ana/private", "acme/web"];
    sandbox.gh("user-repos", &json!(readable.map(github_repo)).to_string());
    for name in readable {
        sandbox.remote(name, "main");
    }
    assert_eq!(sandbox.sync(&[]).repos(), ["private", "public"]);
}

/// GITHUB-003
#[test]
fn sync_clones_what_someone_else_shares_once() {
    let public = [github_repo("Ben/public"), github_repo("Ben/joint")];
    // Hosts ignore case in the names of accounts.
    let sandbox = Sandbox::with_github("ben", "User", &public);
    let readable = ["ana/mine", "Ben/joint", "Ben/secret"];
    sandbox.gh("user-repos", &json!(readable.map(github_repo)).to_string());
    for name in ["Ben/public", "Ben/joint", "Ben/secret", "ana/mine"] {
        sandbox.remote(name, "main");
    }
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["joint", "public", "secret"]);
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(document["repos"].as_array().unwrap().len(), 3);
}

/// GITHUB-006, GITHUB-007
#[test]
fn a_github_group_that_cannot_be_listed_stops_the_sync() {
    let repos = [github_repo("acme/new"), github_repo("acme/web")];
    let sandbox = Sandbox::with_github("acme", "Organization", &repos);
    sandbox.remote("acme/new", "main");
    let remote = sandbox.remote("acme/web", "main");
    let web = sandbox.clone(&remote, "web");
    let before = sandbox.commit_of(&web, "origin/main");
    sandbox.push(&remote, "README", "second\n");
    let fails = |command: Command, advice: &str| {
        let run = run(command);
        assert_eq!(run.code, 1);
        assert_eq!(run.stdout, "");
        assert!(run.stderr.contains(advice), "{}", run.stderr);
        assert_eq!(sandbox.commit_of(&web, "origin/main"), before);
        assert_eq!(entries(&sandbox.root()), [".gitctl", "web"]);
    };
    let sync = || sandbox.gitctl_command(&sandbox.root(), &["sync"]);

    let mut without_gh = sync();
    without_gh.env("PATH", sandbox.path("gh"));
    fails(without_gh, "gh is not installed");

    sandbox.gh("orgs-acme-repos.failure", "gh: Bad Gateway (HTTP 502)");
    fails(sync(), "try again");

    fs::remove_file(sandbox.path("gh/users-acme")).unwrap();
    fails(
        sync(),
        "Not Found (HTTP 404). It may not exist, or your gh login may not have access to it",
    );

    sandbox.gh("logged-out", "gh: Bad credentials (HTTP 401)");
    fails(sync(), "gh auth login --hostname github.com");
}

/// GITHUB-008
#[test]
fn sync_clones_github_repos_directly_into_the_root() {
    let names = ["acme/.github", "acme/new", "acme/web"];
    let sandbox = Sandbox::with_github("acme", "Organization", &names.map(github_repo));
    sandbox.remote("acme/.github", "main");
    sandbox.remote("acme/new", "main");
    let web = sandbox.remote("acme/web", "main");
    sandbox.clone(&web, "web");
    sandbox.push(&web, "README", "second\n");

    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), [".github", "new", "web"]);
    assert_eq!(run.outcome(".github"), "cloned");
    assert_eq!(run.outcome("new"), "cloned");
    assert_eq!(run.outcome("web"), "updated");
    assert_eq!(
        entries(&sandbox.root()),
        [".gitctl", ".github", "new", "web"]
    );
    // Once on disk, it is synced like the others.
    assert_eq!(sandbox.sync(&[]).outcome(".github"), "up-to-date");
}

/// GITHUB-009
#[test]
fn clones_use_the_protocol_set_in_gh() {
    let sandbox = Sandbox::with_github("acme", "Organization", &[github_repo("acme/web")]);
    sandbox.remote("acme/web", "main");
    let web = sandbox.path("root/web");
    for (protocol, url) in [
        ("ssh", "git@github.com:acme/web.git"),
        ("https", "https://github.com/acme/web.git"),
    ] {
        sandbox.gh("protocol", protocol);
        assert_eq!(sandbox.sync(&[]).outcome("web"), "cloned");
        assert_eq!(
            sandbox.git(&web, &["config", "--get", "remote.origin.url"]),
            url
        );
        fs::remove_dir_all(&web).unwrap();
    }
    assert!(
        sandbox
            .gh_calls()
            .contains("config get git_protocol --host github.com")
    );
}

/// MATCH-001, MATCH-003, MATCH-008
#[test]
fn github_is_asked_about_repos_it_does_not_list() {
    let sandbox = Sandbox::with_github("acme", "Organization", &[github_repo("acme/new")]);
    for name in ["old", "gone"] {
        sandbox.remote(&format!("acme/{name}"), "main");
        let url = format!("https://github.com/acme/{name}");
        sandbox.git(&sandbox.root(), &["clone", "--quiet", &url]);
    }
    sandbox.gh("repos-acme-old", &github_repo("acme/new").to_string());

    let expected = [
        warning(
            "gone",
            "gone",
            "deleted on the host, or your login cannot see it",
        ),
        warning("old", "renamed", "renamed to new on the host"),
    ];
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["gone", "new", "old"]);
    assert_eq!(run.outcome("new"), "skipped:cloned-elsewhere");
    assert_eq!(run.warnings(), expected);
    assert_eq!(sandbox.sync(&["--no-clone"]).warnings(), expected);
}

/// GITHUB-005, GITHUB-012
#[test]
fn sync_uses_the_provider_that_init_wrote() {
    for (host, args) in [
        ("github.acme.dev", vec![]),
        ("git.acme.dev", vec!["--provider", "github"]),
        ("gitlab.acme.dev", vec!["--provider", "github"]),
    ] {
        let sandbox = Sandbox::new();
        github_account(&sandbox.path("gh"), "acme", "Organization", &[]);
        let address = format!("{host}/acme");
        let mut init = vec!["init", &address];
        init.extend(args);
        let run = sandbox.gitctl(&init);
        assert_eq!(run.code, 0, "{}", run.stderr);
        fs::remove_file(sandbox.path("gh/calls")).unwrap();

        assert_eq!(sandbox.sync(&[]).code, 0);
        assert!(
            sandbox.gh_calls().contains(&format!("--hostname {host}")),
            "{}",
            sandbox.gh_calls()
        );
        assert_eq!(sandbox.glab_calls(), "");
    }
}

/// HOST-003, HOST-006, HOST-007, HOST-009
#[test]
fn a_whole_host_is_cloned_with_the_groups_in_the_paths() {
    let web = company_project("platform/web", "group");
    let sandbox = Sandbox::with_whole_host(std::slice::from_ref(&web));
    let remote = sandbox.remote("platform/web", "main");
    for name in ["data/web", "data/etl/jobs", "ana/web"] {
        sandbox.remote(name, "main");
    }
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["platform/web"]);
    assert_eq!(run.outcome("platform/web"), "cloned");

    // A new group, and the fork of a person.
    sandbox.push(&remote, "README", "second\n");
    sandbox.lists(&[
        web,
        company_project("data/web", "group"),
        company_project("data/etl/jobs", "group"),
        company_project("ana/web", "user"),
    ]);
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["data/etl/jobs", "data/web", "platform/web"]);
    assert_eq!(run.outcome("data/etl/jobs"), "cloned");
    assert_eq!(run.outcome("data/web"), "cloned");
    assert_eq!(run.outcome("platform/web"), "updated");
}

/// HOST-002, HOST-006, HOST-010
#[test]
fn a_whole_github_host_is_cloned_unless_part_of_it_cannot_be_listed() {
    let sandbox =
        Sandbox::with_config("[source]\nprovider = \"github\"\nhost = \"github.acme.dev\"\n");
    // The URLs in the answers of the fake are on github.com.
    sandbox.serve("github.com");
    for (account, name) in [("data", "data/web"), ("platform", "platform/web")] {
        let repos = [github_repo(name)];
        github_account(&sandbox.path("gh"), account, "Organization", &repos);
        sandbox.remote(name, "main");
    }
    sandbox.gh(
        "organizations",
        r#"[{"login": "data"}, {"login": "platform"}]"#,
    );
    sandbox.gh("orgs-platform-repos.failure", "gh: Forbidden (HTTP 403)");
    let run = sandbox.gitctl(&["sync"]);
    assert_eq!(run.code, 1);
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("the organization platform: Forbidden"),
        "{}",
        run.stderr
    );
    assert_eq!(entries(&sandbox.root()), [".gitctl"]);

    fs::remove_file(sandbox.path("gh/orgs-platform-repos.failure")).unwrap();
    assert_eq!(sandbox.sync(&[]).repos(), ["data/web", "platform/web"]);
}

/// HOST-005
#[test]
fn sync_stops_when_a_public_host_has_no_group() {
    for (provider, host) in [("github", "github.com"), ("gitlab", "gitlab.com")] {
        let sandbox = Sandbox::with_config(&format!(
            "[source]\nprovider = \"{provider}\"\nhost = \"{host}\"\n"
        ));
        sandbox.repo("web");
        let run = sandbox.gitctl(&["sync"]);
        assert_eq!(run.code, 1);
        assert_eq!(run.stdout, "");
        assert!(run.stderr.contains("config.toml"), "{}", run.stderr);
        assert!(
            run.stderr.contains(&format!("{host} needs a group")),
            "{}",
            run.stderr
        );
        assert_eq!(sandbox.gh_calls() + &sandbox.glab_calls(), "");
    }
}

/// HOST-008
#[test]
fn groups_of_a_whole_host_can_be_selected() {
    let names = ["data/etl/jobs", "data/web", "platform/web", "tools/ci"];
    let sandbox = Sandbox::with_whole_host(&names.map(|name| company_project(name, "group")));
    for name in names {
        sandbox.remote(name, "main");
    }
    let config = format!(
        "{WHOLE_HOST}include = [\"platform/**\", \"data/**\"]\nexclude = [\"data/etl/**\"]\n"
    );
    fs::write(sandbox.path("root/.gitctl/config.toml"), config).unwrap();
    assert_eq!(sandbox.sync(&[]).repos(), ["data/web", "platform/web"]);
    assert_eq!(entries(&sandbox.root()), [".gitctl", "data", "platform"]);
}

/// HOST-011
#[test]
fn a_repo_the_host_no_longer_lists_is_kept() {
    let projects = ["data/etl", "platform/web"].map(|name| company_project(name, "group"));
    let sandbox = Sandbox::with_whole_host(&projects);
    let gone = sandbox.remote("data/etl", "main");
    let web = sandbox.remote("platform/web", "main");
    assert_eq!(sandbox.sync(&[]).repos(), ["data/etl", "platform/web"]);

    sandbox.lists(&projects[1..]);
    fs::remove_dir_all(&gone.path).unwrap();
    sandbox.push(&web, "README", "second\n");
    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("data/etl"), "error:fetch");
    assert_eq!(run.outcome("platform/web"), "updated");
    assert!(sandbox.path("root/data/etl/README").is_file());
}

/// MATCH-001, MATCH-009, MATCH-015
#[test]
fn a_renamed_repo_is_not_cloned_again() {
    let sandbox =
        Sandbox::with_projects(&[project("acme/platform/api-gateway"), project("acme/web")]);
    let old = sandbox.clone_project("acme/platform/gateway", "platform/gateway");
    sandbox.clone_project("acme/web", "web");
    sandbox.remote("acme/platform/api-gateway", "main");
    sandbox.push(&old, "README", "second\n");
    sandbox.answers(
        "acme/platform/gateway",
        &project("acme/platform/api-gateway"),
    );

    let (new, clone) = ("platform/api-gateway", "platform/gateway");
    let renamed = [warning(
        clone,
        "renamed",
        "renamed to platform/api-gateway on the host",
    )];
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), [new, clone, "web"]);
    assert_eq!(run.outcome(new), "skipped:cloned-elsewhere");
    assert_eq!(
        run.message(new),
        "already cloned at platform/gateway, under its old name"
    );
    assert_eq!(run.outcome(clone), "updated");
    assert_eq!(run.warnings(), renamed);

    let run = sandbox.gitctl(&["-q", "sync"]);
    assert_eq!(run.code, 0);
    assert_eq!(
        run.stdout,
        "platform/api-gateway   skipped:cloned-elsewhere   already cloned at platform/gateway, under its old name\n\
         platform/gateway       up-to-date                 warning: renamed to platform/api-gateway on the host\n\
         3 repos: 2 up-to-date, 1 skipped:cloned-elsewhere (1 with warnings)\n"
    );

    for (excluded, shown, warnings) in [(clone, new, &[][..]), (new, clone, &renamed[..])] {
        let run = sandbox.sync(&["--exclude", excluded]);
        assert_eq!(run.repos(), [shown, "web"]);
        assert_eq!(run.warnings(), warnings);
        let run = sandbox.sync(&["--include", shown]);
        assert_eq!(run.repos(), [shown]);
    }
    assert_eq!(entries(&sandbox.path("root/platform")), ["gateway"]);
}

/// MATCH-001
#[test]
fn a_renamed_repo_at_its_new_path_still_has_the_old_origin() {
    let sandbox = Sandbox::with_projects(&[project("acme/new")]);
    sandbox.clone_project("acme/old", "new");
    sandbox.answers("acme/old", &project("acme/new"));
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["new"]);
    let message = "its origin still has the old name, gitlab.com/acme/old";
    assert_eq!(run.warnings(), [warning("new", "renamed", message)]);
}

/// MATCH-002, MATCH-003, MATCH-013
#[test]
fn repos_that_left_the_group_are_synced_with_a_warning() {
    let sandbox = Sandbox::with_projects(&[]);
    for name in ["deleted", "deleting", "moved", "odd"] {
        sandbox.clone_project(&format!("acme/{name}"), name);
    }
    fs::remove_dir_all(sandbox.path("remotes/acme/deleted.git")).unwrap();
    let mut deleting = project("acme/deleting-deletion_scheduled-1");
    deleting["marked_for_deletion_on"] = json!("2026-12-01");
    sandbox.answers("acme/deleting", &deleting);
    sandbox.answers("acme/moved", &project("other/team/moved"));
    sandbox.answers("acme/odd", &project("acme/../\u{1b}odd"));

    let run = sandbox.sync(&[]);
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("deleted"), "error:fetch");
    for repo in ["deleting", "moved", "odd"] {
        assert_eq!(run.outcome(repo), "up-to-date");
    }
    let gone = "deleted on the host, or your login cannot see it";
    assert_eq!(
        run.warnings(),
        [
            warning("deleted", "gone", gone),
            warning("deleting", "gone", gone),
            warning(
                "moved",
                "renamed",
                "renamed to other/team/moved on the host"
            ),
            warning("odd", "renamed", "renamed to acme/../?odd on the host"),
        ]
    );
}

/// MATCH-004, MATCH-005
#[test]
fn repos_that_do_not_belong_where_they_are_have_a_warning() {
    let sandbox = Sandbox::with_projects(&[
        project("acme/alias"),
        project("acme/api"),
        project("acme/no-origin"),
        project("acme/web"),
    ]);
    sandbox.serve("git.example.com");
    // Leads to a folder of its own, so only the path tells which project it is.
    let work = sandbox
        .path("remotes/work")
        .to_str()
        .unwrap()
        .replace('\\', "/");
    sandbox.add_git_config(&format!("[url \"{work}/\"]\ninsteadOf = git@work:\n"));
    // One repo of the group where another belongs, and one from elsewhere.
    sandbox.clone_project("acme/web", "api");
    sandbox.clone_project("ana/notes", "ana/notes");
    sandbox.answers("ana/notes", &project("ana/notes"));
    for (path, url, folder) in [
        ("work/acme/alias", "git@work:acme/alias.git", "alias"),
        ("x/tool", "https://git.example.com/x/tool", "tool"),
    ] {
        sandbox.remote(path, "main");
        sandbox.git(&sandbox.root(), &["clone", "--quiet", url, folder]);
    }
    sandbox.repo("no-origin");

    let not_listed = |repo: &str, origin: &str| {
        let message = format!("not in acme, its origin is {origin}");
        warning(repo, "not-listed", &message)
    };
    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("tool"), "up-to-date");
    assert_eq!(run.outcome("no-origin"), "skipped:no-origin");
    assert_eq!(
        run.warnings(),
        [
            not_listed("ana/notes", "gitlab.com/ana/notes"),
            warning(
                "api",
                "remote-mismatch",
                "its origin is gitlab.com/acme/web, expected gitlab.com/acme/api"
            ),
            not_listed("tool", "git.example.com/x/tool"),
        ]
    );
    let run = sandbox.sync(&["--exclude", "ana/*", "--exclude", "tool"]);
    assert_eq!(run.warnings().len(), 1);
    assert!(!run.outcomes().contains_key("tool"));
}

/// MATCH-006
#[test]
fn the_host_is_not_asked_about_listed_repos() {
    let sandbox = Sandbox::with_projects(&[project("acme/api"), project("acme/web")]);
    sandbox.clone_project("acme/api", "api");
    sandbox.clone_project("acme/web", "elsewhere");
    let run = sandbox.sync(&[]);
    assert_eq!(run.warnings(), []);
    let calls = sandbox.glab_calls();
    assert!(!calls.contains("projects/"), "{calls}");
}

/// MATCH-005
#[test]
fn a_repo_that_is_left_out_is_not_asked_about() {
    let sandbox = Sandbox::with_projects(&[project("acme/web")]);
    sandbox.clone_project("acme/web", "web");
    sandbox.clone_project("ana/notes", "notes");
    let run = sandbox.sync(&["--exclude", "notes"]);
    assert_eq!(run.repos(), ["web"]);
    assert_eq!(run.warnings(), []);
    let calls = sandbox.glab_calls();
    assert!(!calls.contains("projects/"), "{calls}");
}

/// MATCH-005
#[test]
fn a_personal_repo_is_not_in_a_group_of_the_host() {
    let personal = company_project("ana/web", "user");
    let sandbox = Sandbox::with_whole_host(std::slice::from_ref(&personal));
    sandbox.remote("ana/web", "main");
    let url = "git@gitlab.acme.dev:ana/web.git";
    sandbox.git(&sandbox.root(), &["clone", "--quiet", url, "ana/web"]);
    sandbox.answers("ana/web", &personal);
    let message = "not in a group of gitlab.acme.dev, its origin is gitlab.acme.dev/ana/web";
    let run = sandbox.sync(&[]);
    assert_eq!(run.warnings(), [warning("ana/web", "not-listed", message)]);
}

/// MATCH-007
#[test]
fn a_repo_the_host_cannot_be_asked_about_does_not_stop_the_others() {
    let sandbox = Sandbox::with_projects(&[project("acme/new"), project("acme/web")]);
    sandbox.remote("acme/new", "main");
    sandbox.clone_project("acme/odd", "odd");
    let web = sandbox.clone_project("acme/web", "web");
    sandbox.push(&web, "README", "second\n");
    sandbox.glab("project-acme-odd.failure", "glab: Bad Gateway (HTTP 502)");

    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["new", "odd", "web"]);
    assert_eq!(run.outcome("new"), "cloned");
    assert_eq!(run.outcome("odd"), "up-to-date");
    assert_eq!(run.outcome("web"), "updated");
    let message = "could not ask gitlab.com about it: Bad Gateway (HTTP 502)";
    assert_eq!(run.warnings(), [warning("odd", "not-checked", message)]);
}

/// MATCH-008
#[test]
fn the_host_is_not_asked_outside_a_root() {
    let sandbox = Sandbox::with_projects(&[project("acme/web")]);
    sandbox.clone_project("ana/notes", "notes");
    fs::remove_dir_all(sandbox.path("root/.gitctl")).unwrap();
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["notes"]);
    assert_eq!(run.warnings(), []);
    assert_eq!(sandbox.glab_calls(), "");
}

/// MATCH-012
#[test]
fn a_group_that_is_not_found_may_have_been_renamed() {
    let sandbox = Sandbox::with_projects(&[]);
    sandbox.clone_project("acme/web", "web");
    sandbox.glab("failure", "glab: 404 Group Not Found (HTTP 404)");
    let run = sandbox.sync(&[]);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    for text in ["was renamed", "config.toml"] {
        assert!(run.stderr.contains(text), "{}", run.stderr);
    }
}

/// MATCH-014
#[test]
fn an_archived_repo_has_a_warning_unless_it_is_named() {
    let sandbox = Sandbox::with_projects(&[archived("acme/old")]);
    let old = sandbox.clone_project("acme/old", "old");
    sandbox.push(&old, "README", "second\n");
    let expected = [warning("old", "archived", "archived on the host")];

    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("old"), "updated");
    assert_eq!(run.warnings(), expected);
    assert_eq!(sandbox.sync(&["--include", "o*"]).warnings(), expected);
    assert_eq!(sandbox.sync(&["--include", "old"]).warnings(), []);
    sandbox.configure("include = [\"**\", \"old\"]");
    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["old"]);
    assert_eq!(run.warnings(), []);
    sandbox.configure("exclude = [\"old\"]");
    assert_eq!(sandbox.sync(&[]).repos(), Vec::<String>::new());
}
