//! Tests for `gitctl sync`. Each test names the acceptance criterion it
//! checks in its doc comment.
//!
//! Every test builds real git repos in a temporary folder: a bare repo plays
//! the git host, a clone of it pushes new commits there, and clones
//! below `root/` are what gitctl syncs. git runs with an empty global config,
//! so the user's own setup never leaks in.

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions also fail the test on a broken setup"
)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::Duration;

use common::{CONFIG, path_with_fake_glab};
use serde_json::Value;
use tempfile::TempDir;

/// A folder holding the remotes and the root that is synced.
struct Sandbox {
    dir: TempDir,
}

/// A repo on the git host.
struct Remote {
    /// The bare repo that clones use as `origin`.
    path: PathBuf,
    /// A clone that [`Sandbox::push`] commits and pushes from, standing in for
    /// whoever else works on the repo.
    pusher: PathBuf,
    branch: String,
}

/// The result of one gitctl run.
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    /// Outcome and message per repo, from `-o json` output.
    fn outcomes(&self) -> BTreeMap<String, (String, String)> {
        let document: Value = serde_json::from_str(&self.stdout).unwrap();
        document["repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|repo| {
                (
                    repo["repo"].as_str().unwrap().to_owned(),
                    (
                        repo["outcome"].as_str().unwrap().to_owned(),
                        repo["message"].as_str().unwrap().to_owned(),
                    ),
                )
            })
            .collect()
    }

    /// The paths of the synced repos.
    fn repos(&self) -> Vec<String> {
        assert_eq!(self.code, 0, "{}", self.stderr);
        self.outcomes().into_keys().collect()
    }

    fn outcome(&self, repo: &str) -> String {
        self.outcomes()[repo].0.clone()
    }

    fn message(&self, repo: &str) -> String {
        self.outcomes()[repo].1.clone()
    }
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("gitconfig"), "").unwrap();
        fs::create_dir(dir.path().join("root")).unwrap();
        fs::create_dir(dir.path().join("glab")).unwrap();
        Self { dir }
    }

    /// A sandbox where `root/` is a root with `config`.
    fn with_config(config: &str) -> Self {
        let sandbox = Self::new();
        fs::create_dir(sandbox.path("root/.gitctl")).unwrap();
        fs::write(sandbox.path("root/.gitctl/config.toml"), config).unwrap();
        sandbox
    }

    /// The calls made to the fake `glab`.
    fn glab_calls(&self) -> String {
        fs::read_to_string(self.path("glab/calls")).unwrap_or_default()
    }

    /// Creates a repo in `root/<path>`. It has no `origin`, which is enough to
    /// see whether sync finds it.
    fn repo(&self, path: &str) -> PathBuf {
        let repo = self.root().join(path);
        fs::create_dir_all(&repo).unwrap();
        self.git(&repo, &["init", "--quiet"]);
        repo
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn root(&self) -> PathBuf {
        self.path("root")
    }

    /// Applies the isolated git environment to a command.
    fn isolate<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command
            .env("GIT_CONFIG_GLOBAL", self.path("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::null())
    }

    fn git_output(&self, dir: &Path, args: &[&str]) -> Output {
        self.isolate(Command::new("git").args(args).current_dir(dir))
            .output()
            .unwrap()
    }

    /// Runs git and returns its trimmed stdout, failing the test if git fails.
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.git_output(dir, args);
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// Runs git expecting it to fail, e.g. to leave a conflict behind.
    fn git_fails(&self, dir: &Path, args: &[&str]) {
        assert!(
            !self.git_output(dir, args).status.success(),
            "git {args:?} succeeded"
        );
    }

    /// A remote whose default branch is `branch`, with one commit.
    fn remote(&self, name: &str, branch: &str) -> Remote {
        self.remote_with_init_args(name, branch, &[])
    }

    fn remote_with_init_args(&self, name: &str, branch: &str, init_args: &[&str]) -> Remote {
        let path = self.path(&format!("remotes/{name}.git"));
        let pusher = self.path(&format!("pushers/{name}"));
        for (dir, bare) in [(&path, true), (&pusher, false)] {
            fs::create_dir_all(dir).unwrap();
            let mut args = vec!["init", "--quiet", "--initial-branch", branch];
            if bare {
                args.push("--bare");
            }
            args.extend(init_args);
            self.git(dir, &args);
        }
        let remote = Remote {
            path,
            pusher,
            branch: branch.to_owned(),
        };
        self.git(
            &remote.pusher,
            &["remote", "add", "origin", remote.path.to_str().unwrap()],
        );
        self.push(&remote, "other", "first\n");
        self.push(&remote, "README", "first\n");
        remote
    }

    /// Pushes a commit to `remote` that sets `file` to `content`, as someone
    /// else working on the repo would.
    fn push(&self, remote: &Remote, file: &str, content: &str) {
        fs::write(remote.pusher.join(file), content).unwrap();
        self.git(&remote.pusher, &["add", file]);
        self.git(
            &remote.pusher,
            &["commit", "--quiet", "-m", &format!("change {file}")],
        );
        self.git(
            &remote.pusher,
            &["push", "--quiet", "origin", &remote.branch],
        );
    }

    /// The commit the remote's default branch points at.
    fn remote_tip(&self, remote: &Remote) -> String {
        self.commit_of(&remote.path, &format!("refs/heads/{}", remote.branch))
    }

    /// Clones `remote` to `root/<path>`.
    fn clone(&self, remote: &Remote, path: &str) -> PathBuf {
        let target = self.root().join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        self.git(
            self.dir.path(),
            &[
                "clone",
                "--quiet",
                remote.path.to_str().unwrap(),
                target.to_str().unwrap(),
            ],
        );
        target
    }

    /// Commits `file` with `content` in a clone.
    fn commit(&self, repo: &Path, file: &str, content: &str) {
        fs::write(repo.join(file), content).unwrap();
        self.git(repo, &["add", file]);
        self.git(repo, &["commit", "--quiet", "-m", &format!("local {file}")]);
    }

    fn commit_of(&self, repo: &Path, reference: &str) -> String {
        self.git(repo, &["rev-parse", reference])
    }

    fn current_branch(&self, repo: &Path) -> String {
        self.git(repo, &["branch", "--show-current"])
    }

    /// Runs gitctl in `root/` with `args`.
    fn gitctl(&self, args: &[&str]) -> Run {
        self.gitctl_in(&self.root(), args)
    }

    fn gitctl_in(&self, dir: &Path, args: &[&str]) -> Run {
        let output = self
            .isolate(
                Command::new(env!("CARGO_BIN_EXE_gitctl"))
                    .args(args)
                    .current_dir(dir)
                    .env("PATH", path_with_fake_glab())
                    .env("FAKE_GLAB", self.path("glab")),
            )
            .output()
            .unwrap();
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    /// Runs `gitctl -o json sync` with extra sync arguments.
    fn sync(&self, args: &[&str]) -> Run {
        let mut all = vec!["-o", "json", "sync"];
        all.extend(args);
        self.gitctl(&all)
    }
}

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

/// SYNC-002
#[test]
fn missing_directory_fails() {
    let sandbox = Sandbox::new();
    let run = sandbox.gitctl(&["-C", sandbox.path("nope").to_str().unwrap(), "sync"]);
    assert_eq!(run.code, 1);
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
        ("", "exactly one [[sources]], found 0"),
        (two_sources.as_str(), "exactly one [[sources]], found 2"),
        (unknown_key.as_str(), "unknown field `excludes`"),
        (invalid_value.as_str(), "nonzero"),
        ("[[sources]", "line 1"),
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
        "{CONFIG}\n[sync]\nexclude = [\"archive/*\"]\njobs = 2\ntimeout = \"1m\"\n"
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
        "{CONFIG}\n[sync]\ninclude = [\"platform/**\"]\nexclude = [\"platform/old\"]\n"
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
