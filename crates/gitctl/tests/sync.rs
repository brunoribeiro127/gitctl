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

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;

/// A folder holding the remotes and the root that is synced.
struct World {
    dir: TempDir,
}

/// A repo on the git host.
struct Remote {
    /// The bare repo that clones use as `origin`.
    path: PathBuf,
    /// A clone that [`World::push`] commits and pushes from, standing in for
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

    fn outcome(&self, repo: &str) -> String {
        self.outcomes()[repo].0.clone()
    }

    fn message(&self, repo: &str) -> String {
        self.outcomes()[repo].1.clone()
    }
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("gitconfig"), "").unwrap();
        fs::create_dir(dir.path().join("root")).unwrap();
        Self { dir }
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
                    .current_dir(dir),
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
    let world = World::new();
    let run = world.gitctl(&["sync"]);
    assert_eq!(run.code, 0);
    assert_eq!(run.stdout, "0 repos\n");
}

/// SYNC-002
#[test]
fn directory_flag_selects_the_folder() {
    let world = World::new();
    let remote = world.remote("api", "main");
    world.clone(&remote, "api");
    let run = world.gitctl_in(
        world.dir.path(),
        &["-C", world.root().to_str().unwrap(), "-o", "json", "sync"],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.outcomes().keys().collect::<Vec<_>>(), ["api"]);
}

/// SYNC-002
#[test]
fn missing_directory_fails() {
    let world = World::new();
    let run = world.gitctl(&["-C", world.path("nope").to_str().unwrap(), "sync"]);
    assert_eq!(run.code, 1);
}

/// SYNC-003
#[test]
fn finds_repos_but_not_nested_ones_or_worktrees() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.clone(&remote, "group/billing");
    world.git(&api, &["init", "--quiet", "inner"]);
    world.git(
        &api,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "wt",
            world.root().join("wt").to_str().unwrap(),
        ],
    );

    let run = world.sync(&[]);
    assert_eq!(
        run.outcomes().keys().collect::<Vec<_>>(),
        ["api", "group/billing"]
    );

    let run = world.gitctl_in(&api, &["-o", "json", "sync"]);
    assert_eq!(run.outcomes().keys().collect::<Vec<_>>(), ["."]);
}

/// SYNC-004
#[test]
fn only_and_exclude_select_repos() {
    let world = World::new();
    let remote = world.remote("repo", "main");
    for path in ["platform/api", "platform/web", "tools/cli"] {
        world.clone(&remote, path);
    }
    let run = world.sync(&["--only", "platform/*", "--exclude", "*/web"]);
    assert_eq!(run.outcomes().keys().collect::<Vec<_>>(), ["platform/api"]);
}

/// SYNC-005
#[test]
fn uses_the_branch_origin_head_points_at() {
    let world = World::new();
    let remote = world.remote("api", "trunk");
    let api = world.clone(&remote, "api");
    world.push(&remote, "README", "second\n");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(run.message("api"), "fast-forwarded trunk 1 commit");
    assert_eq!(world.commit_of(&api, "trunk"), world.remote_tip(&remote));
}

/// SYNC-006
#[test]
fn no_origin_or_no_default_branch_is_skipped() {
    let world = World::new();
    let local = world.root().join("local");
    fs::create_dir(&local).unwrap();
    world.git(&local, &["init", "--quiet"]);
    let remote = world.remote("api", "main");
    world.clone(&remote, "headless");
    world.git(&remote.path, &["symbolic-ref", "HEAD", "refs/heads/gone"]);

    let run = world.sync(&[]);
    assert_eq!(run.outcome("local"), "skipped:no-origin");
    assert_eq!(run.outcome("headless"), "skipped:no-default-branch");
    assert_eq!(run.code, 0);
}

/// SYNC-006
#[test]
fn single_branch_clone_without_the_default_branch_is_skipped() {
    let world = World::new();
    let remote = world.remote("api", "main");
    world.git(
        &remote.pusher,
        &["push", "--quiet", "origin", "main:feature"],
    );
    let api = world.root().join("api");
    world.git(
        world.dir.path(),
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

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:no-default-branch");
    assert_eq!(run.message("api"), "origin/main was not fetched");
}

/// SYNC-007
#[test]
fn dirty_feature_branch_updates_default_in_background() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);
    fs::write(api.join("README"), "my edit\n").unwrap();
    world.push(&remote, "README", "second\n");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(
        run.message("api"),
        "fast-forwarded main 1 commit, stayed on feature (local edits)"
    );
    assert_eq!(world.current_branch(&api), "feature");
    assert_eq!(world.commit_of(&api, "main"), world.remote_tip(&remote));
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-007
#[test]
fn dirty_feature_branch_with_a_current_default_is_up_to_date() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);
    fs::write(api.join("README"), "my edit\n").unwrap();

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "up-to-date");
    assert_eq!(world.current_branch(&api), "feature");
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-007
#[test]
fn detached_head_updates_default_in_background() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.git(&api, &["switch", "--quiet", "--detach"]);
    let detached_at = world.commit_of(&api, "HEAD");
    world.push(&remote, "README", "second\n");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(
        run.message("api"),
        "fast-forwarded main 1 commit, stayed on a detached HEAD"
    );
    assert_eq!(world.commit_of(&api, "HEAD"), detached_at);
    assert_eq!(world.current_branch(&api), "");
    assert_eq!(world.commit_of(&api, "main"), world.remote_tip(&remote));
}

/// A clean clone on `feature`, which has one unpushed commit, while the
/// remote's default branch moved on.
fn clean_feature_branch(world: &World) -> (Remote, PathBuf) {
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);
    world.commit(&api, "feature.txt", "work\n");
    world.push(&remote, "README", "second\n");
    (remote, api)
}

/// SYNC-008
#[test]
fn clean_feature_branch_switches_to_default() {
    let world = World::new();
    let (remote, api) = clean_feature_branch(&world);
    let feature = world.commit_of(&api, "feature");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "switched");
    assert_eq!(
        run.message("api"),
        "switched from feature (1 unpushed) to main, fast-forwarded 1 commit"
    );
    assert_eq!(world.current_branch(&api), "main");
    assert_eq!(world.commit_of(&api, "HEAD"), world.remote_tip(&remote));
    assert_eq!(world.commit_of(&api, "feature"), feature);
}

/// SYNC-008
#[test]
fn clean_feature_branch_with_nothing_unpushed_switches_to_a_current_default() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "switched");
    assert_eq!(run.message("api"), "switched from feature to main");
    assert_eq!(world.current_branch(&api), "main");
}

/// SYNC-009
#[test]
fn no_switch_stays_on_the_branch() {
    let world = World::new();
    let (remote, api) = clean_feature_branch(&world);

    let run = world.sync(&["--no-switch"]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(world.current_branch(&api), "feature");
    assert_eq!(world.commit_of(&api, "main"), world.remote_tip(&remote));
}

/// SYNC-010
#[test]
fn edits_outside_the_incoming_changes_are_kept() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    fs::write(api.join("other"), "my edit\n").unwrap();
    world.push(&remote, "README", "second\n");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(world.commit_of(&api, "HEAD"), world.remote_tip(&remote));
    assert_eq!(fs::read_to_string(api.join("other")).unwrap(), "my edit\n");
}

/// A clone on its default branch with an edit to the file the remote changed.
fn conflicting_edit(world: &World) -> (Remote, PathBuf) {
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    fs::write(api.join("README"), "my edit\n").unwrap();
    world.push(&remote, "README", "second\n");
    (remote, api)
}

/// SYNC-011
#[test]
fn edits_in_the_way_skip_the_repo() {
    let world = World::new();
    let (_remote, api) = conflicting_edit(&world);
    let before = world.commit_of(&api, "HEAD");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(world.commit_of(&api, "HEAD"), before);
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-012
#[test]
fn untracked_files_do_not_block_and_are_kept() {
    let world = World::new();
    let (remote, api) = clean_feature_branch(&world);
    fs::write(api.join("notes.txt"), "mine\n").unwrap();
    let on_default = world.clone(&remote, "web");
    world.push(&remote, "README", "third\n");
    fs::write(on_default.join("notes.txt"), "mine\n").unwrap();

    let run = world.sync(&[]);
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
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    // `feature` deleted `other`, so switching back to main would overwrite
    // the untracked file of the same name.
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);
    world.git(&api, &["rm", "--quiet", "other"]);
    world.git(&api, &["commit", "--quiet", "-m", "drop other"]);
    fs::write(api.join("other"), "mine\n").unwrap();

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(world.current_branch(&api), "feature");
    assert_eq!(fs::read_to_string(api.join("other")).unwrap(), "mine\n");
}

/// SYNC-012
#[test]
fn untracked_file_in_the_way_of_incoming_commits_blocks_the_switch() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);
    world.push(&remote, "new.txt", "theirs\n");
    fs::write(api.join("new.txt"), "mine\n").unwrap();
    let main_before = world.commit_of(&api, "main");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(world.current_branch(&api), "feature");
    assert_eq!(world.commit_of(&api, "main"), main_before);
    assert_eq!(fs::read_to_string(api.join("new.txt")).unwrap(), "mine\n");
}

/// A clone whose default branch has a commit the remote lacks.
fn diverged(world: &World) -> (Remote, PathBuf) {
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.commit(&api, "local.txt", "mine\n");
    world.push(&remote, "README", "second\n");
    (remote, api)
}

/// SYNC-013
#[test]
fn diverged_default_branch_is_skipped() {
    let world = World::new();
    let (_remote, api) = diverged(&world);
    let before = world.commit_of(&api, "main");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:diverged");
    assert_eq!(
        run.message("api"),
        "main has 1 commit that origin/main does not"
    );
    assert_eq!(world.commit_of(&api, "main"), before);
}

/// SYNC-014
#[test]
fn operations_in_progress_are_named() {
    let world = World::new();
    let remote = world.remote("repo", "main");

    // A side branch and main both change README, so combining them conflicts.
    let conflicted = |path: &str| {
        let repo = world.clone(&remote, path);
        world.git(&repo, &["switch", "--quiet", "-c", "side"]);
        world.commit(&repo, "README", "side\n");
        world.git(&repo, &["switch", "--quiet", "main"]);
        world.commit(&repo, "README", "main\n");
        repo
    };
    world.git_fails(&conflicted("merging"), &["merge", "side"]);
    world.git_fails(&conflicted("cherry-picking"), &["cherry-pick", "side"]);
    let rebasing = conflicted("rebasing");
    world.git(&rebasing, &["switch", "--quiet", "side"]);
    world.git_fails(&rebasing, &["rebase", "main"]);
    let reverting = conflicted("reverting");
    world.commit(&reverting, "README", "again\n");
    world.git_fails(&reverting, &["revert", "--no-edit", "HEAD~1"]);
    let bisecting = world.clone(&remote, "bisecting");
    world.git(&bisecting, &["bisect", "start"]);
    world.push(&remote, "other", "second\n");

    let run = world.sync(&[]);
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
    let bisecting_dir = world.root().join("bisecting");
    assert_eq!(
        world.commit_of(&bisecting_dir, "origin/main"),
        world.remote_tip(&remote)
    );
    assert_ne!(
        world.commit_of(&bisecting_dir, "main"),
        world.remote_tip(&remote)
    );
}

/// SYNC-015
#[test]
fn default_branch_in_another_worktree_is_skipped() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);
    world.git(
        &api,
        &[
            "worktree",
            "add",
            "--quiet",
            world.path("elsewhere").to_str().unwrap(),
            "main",
        ],
    );
    world.push(&remote, "README", "second\n");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "skipped:checked-out-elsewhere");
}

/// SYNC-015
#[test]
fn reset_leaves_a_default_branch_in_another_worktree_alone() {
    let world = World::new();
    let (_remote, api) = diverged(&world);
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);
    world.git(
        &api,
        &[
            "worktree",
            "add",
            "--quiet",
            world.path("elsewhere").to_str().unwrap(),
            "main",
        ],
    );
    let before = world.commit_of(&api, "main");

    let run = world.sync(&["--reset", "--yes"]);
    assert_eq!(run.outcome("api"), "skipped:checked-out-elsewhere");
    assert_eq!(world.commit_of(&api, "main"), before);
    assert_eq!(world.git(&api, &["stash", "list"]), "");
}

/// SYNC-016
#[test]
fn fetch_failure_is_reported_and_others_continue() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let broken = world.clone(&remote, "broken");
    world.git(
        &broken,
        &[
            "remote",
            "set-url",
            "origin",
            world.path("missing.git").to_str().unwrap(),
        ],
    );
    world.clone(&remote, "fine");
    world.push(&remote, "README", "second\n");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("broken"), "error:fetch");
    assert_eq!(run.outcome("fine"), "updated");
    assert_eq!(run.code, 1);
}

/// SYNC-017
#[test]
fn timeout_stops_git_and_everything_it_started() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    // A stand-in for an ssh that hangs, then leaves a mark if it lives on.
    // git runs it with its own shell, on Windows too.
    let marker = world.path("ssh-still-ran");
    let marker_path = marker.to_str().unwrap().replace('\\', "/");
    world.git(
        &api,
        &[
            "remote",
            "set-url",
            "origin",
            "ssh://example.invalid/api.git",
        ],
    );
    world.git(&api, &["config", "ssh.variant", "simple"]);
    world.git(
        &api,
        &[
            "config",
            "core.sshCommand",
            &format!("sleep 3; echo > '{marker_path}'"),
        ],
    );

    let run = world.sync(&["--timeout", "1s"]);
    assert_eq!(run.outcome("api"), "error:timeout");
    assert_eq!(run.code, 1);

    thread::sleep(Duration::from_secs(4));
    assert!(!marker.exists(), "the ssh started by git kept running");
}

/// SYNC-018
#[test]
fn fetch_only_fetches_and_changes_nothing() {
    let world = World::new();
    let (remote, api) = clean_feature_branch(&world);
    let main_before = world.commit_of(&api, "main");

    let run = world.sync(&["--fetch-only"]);
    assert_eq!(run.outcome("api"), "fetched");
    assert_eq!(world.current_branch(&api), "feature");
    assert_eq!(world.commit_of(&api, "main"), main_before);
    assert_eq!(
        world.commit_of(&api, "origin/main"),
        world.remote_tip(&remote)
    );
}

/// SYNC-018
#[test]
fn fetch_only_with_autostash_or_reset_fails() {
    let world = World::new();
    for flag in ["--autostash", "--reset"] {
        let run = world.gitctl(&["sync", "--fetch-only", flag]);
        assert_eq!(run.code, 1, "{flag}");
    }
}

/// SYNC-019
#[test]
fn autostash_restores_edits() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    // The edit touches README, as does the incoming change, but not the same
    // lines, so it applies again after the fast-forward.
    fs::write(api.join("README"), "first\nmine\n").unwrap();
    world.push(&remote, "README", "zero\nfirst\n");

    let run = world.sync(&["--autostash"]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(world.commit_of(&api, "HEAD"), world.remote_tip(&remote));
    assert_eq!(
        fs::read_to_string(api.join("README")).unwrap(),
        "zero\nfirst\nmine\n"
    );
    assert_eq!(world.git(&api, &["stash", "list"]), "");
}

/// SYNC-019
#[test]
fn autostash_keeps_conflicting_edits_in_the_stash() {
    let world = World::new();
    let (remote, api) = conflicting_edit(&world);

    let run = world.sync(&["--autostash"]);
    assert_eq!(run.outcome("api"), "updated");
    assert!(
        run.message("api").contains("git stash pop"),
        "{}",
        run.message("api")
    );
    assert_eq!(world.commit_of(&api, "HEAD"), world.remote_tip(&remote));
    assert_eq!(world.git(&api, &["status", "--porcelain"]), "");
    assert_eq!(world.git(&api, &["show", "stash@{0}:README"]), "my edit");
}

/// SYNC-019
#[test]
fn autostash_leaves_other_stashes_alone() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    fs::write(api.join("other"), "older work\n").unwrap();
    world.git(&api, &["stash", "push", "--quiet"]);
    // Only an untracked file is in the way of the incoming one.
    world.push(&remote, "new.txt", "theirs\n");
    fs::write(api.join("new.txt"), "mine\n").unwrap();

    let run = world.sync(&["--autostash"]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(world.git(&api, &["show", "stash@{0}:other"]), "older work");
    assert_eq!(fs::read_to_string(api.join("other")).unwrap(), "first\n");
}

/// SYNC-019
#[test]
fn autostash_restores_edits_when_an_untracked_file_still_blocks() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    let before = world.commit_of(&api, "HEAD");
    world.push(&remote, "new.txt", "theirs\n");
    fs::write(api.join("README"), "my edit\n").unwrap();
    fs::write(api.join("new.txt"), "mine\n").unwrap();

    let run = world.sync(&["--autostash"]);
    assert_eq!(run.outcome("api"), "skipped:dirty");
    assert_eq!(world.commit_of(&api, "HEAD"), before);
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
    assert_eq!(world.git(&api, &["stash", "list"]), "");
}

/// SYNC-019
#[test]
fn autostash_with_reset_fails_and_changes_nothing() {
    let world = World::new();
    let (_remote, api) = conflicting_edit(&world);
    let before = world.commit_of(&api, "origin/main");

    let run = world.gitctl(&["sync", "--autostash", "--reset", "--yes"]);
    assert_eq!(run.code, 1);
    assert_eq!(
        world.commit_of(&api, "origin/main"),
        before,
        "nothing should be fetched"
    );
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-020
#[test]
fn reset_stashes_and_names_dropped_commits() {
    let world = World::new();
    let (remote, api) = diverged(&world);
    let dropped = world.git(&api, &["rev-parse", "--short", "main"]);
    fs::write(api.join("other"), "my edit\n").unwrap();
    fs::write(api.join("notes.txt"), "mine\n").unwrap();

    let run = world.sync(&["--reset", "--yes"]);
    assert_eq!(run.outcome("api"), "reset");
    assert!(
        run.message("api").contains(&dropped),
        "{}",
        run.message("api")
    );
    assert_eq!(world.commit_of(&api, "main"), world.remote_tip(&remote));
    assert_eq!(world.current_branch(&api), "main");
    assert_eq!(world.git(&api, &["status", "--porcelain"]), "");
    assert_eq!(world.git(&api, &["show", "stash@{0}:other"]), "my edit");
    assert_eq!(world.git(&api, &["show", "stash@{0}^3:notes.txt"]), "mine");
}

/// SYNC-020
#[test]
fn reset_handles_dirty_repos() {
    let world = World::new();
    let (remote, api) = conflicting_edit(&world);

    let run = world.sync(&["--reset", "--yes"]);
    assert_eq!(run.outcome("api"), "reset");
    assert_eq!(world.commit_of(&api, "HEAD"), world.remote_tip(&remote));
    assert_eq!(world.git(&api, &["show", "stash@{0}:README"]), "my edit");
}

/// SYNC-020
#[test]
fn reset_of_a_clean_diverged_repo_stashes_nothing() {
    let world = World::new();
    let (remote, api) = diverged(&world);

    let run = world.sync(&["--reset", "--yes"]);
    assert_eq!(run.outcome("api"), "reset");
    assert!(
        !run.message("api").contains("stash"),
        "{}",
        run.message("api")
    );
    assert_eq!(world.commit_of(&api, "main"), world.remote_tip(&remote));
    assert_eq!(world.git(&api, &["stash", "list"]), "");
}

/// SYNC-021
#[test]
fn reset_without_terminal_or_yes_fails() {
    let world = World::new();
    let (_remote, api) = conflicting_edit(&world);
    let before = world.commit_of(&api, "origin/main");

    let run = world.gitctl(&["sync", "--reset"]);
    assert_eq!(run.code, 1);
    assert_eq!(
        world.commit_of(&api, "origin/main"),
        before,
        "nothing should be fetched"
    );
    assert_eq!(fs::read_to_string(api.join("README")).unwrap(), "my edit\n");
}

/// SYNC-022
#[test]
fn second_run_changes_nothing() {
    let world = World::new();
    let (_remote, api) = clean_feature_branch(&world);
    world.sync(&[]);
    let head = world.commit_of(&api, "HEAD");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "up-to-date");
    assert_eq!(world.commit_of(&api, "HEAD"), head);
}

/// SYNC-023
#[test]
fn text_and_json_report_the_same_run() {
    let world = World::new();
    let remote = world.remote("repo", "main");
    for path in ["b", "a", "c"] {
        world.clone(&remote, path);
    }
    let diverging = world.root().join("c");
    world.commit(&diverging, "local.txt", "mine\n");
    world.push(&remote, "README", "second\n");
    world.clone(&remote, "d");

    let json = world.gitctl(&["-o", "json", "sync", "--fetch-only"]);
    let text = world.gitctl(&["sync", "--fetch-only"]);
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

    let run = world.sync(&[]);
    assert_eq!(run.outcome("a"), "updated");
    assert_eq!(run.outcome("c"), "skipped:diverged");
    assert_eq!(run.outcome("d"), "up-to-date");
    assert_eq!(run.code, 0);

    let quiet = world.gitctl(&["-q", "sync"]);
    assert_eq!(
        quiet.stdout,
        "c   skipped:diverged   main has 1 commit that origin/main does not\n4 repos: 3 up-to-date, 1 skipped:diverged\n"
    );
}

/// SYNC-024
#[test]
fn piped_output_has_no_progress() {
    let world = World::new();
    let remote = world.remote("api", "main");
    world.clone(&remote, "api");

    let run = world.gitctl(&["sync"]);
    assert_eq!(run.stderr, "");
    assert!(!run.stdout.contains('\r'));
}

/// SYNC-025
#[test]
fn option_like_default_branch_is_never_an_option() {
    let world = World::new();
    let remote = world.remote("api", "main");
    let api = world.clone(&remote, "api");
    world.git(&api, &["switch", "--quiet", "-c", "feature"]);
    world.git(
        &remote.path,
        &["update-ref", "refs/heads/--orphan=evil", "main"],
    );
    world.git(
        &remote.path,
        &["symbolic-ref", "HEAD", "refs/heads/--orphan=evil"],
    );

    let run = world.sync(&[]);
    // git refuses the name as a branch, so the repo cannot be synced, but no
    // option was injected: no orphan branch, still on feature.
    assert_eq!(run.outcome("api"), "error:git");
    assert_eq!(world.current_branch(&api), "feature");
    assert!(
        !world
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
    let world = World::new();
    let remote = world.remote_with_init_args("api", "main", &["--object-format=sha256"]);
    let api = world.clone(&remote, "api");
    world.push(&remote, "README", "second\n");

    let run = world.sync(&[]);
    assert_eq!(run.outcome("api"), "updated");
    assert_eq!(world.commit_of(&api, "HEAD").len(), 64);
}
