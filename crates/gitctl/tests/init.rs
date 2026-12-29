//! Tests for `gitctl init`. Each test names the acceptance criterion it checks
//! in its doc comment.
//!
//! A fake `glab` plays the git host's CLI, so no test needs a network or a
//! login.

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions also fail the test on a broken setup"
)]

mod common;

use std::fs;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::{Command, Stdio};

use common::{CONFIG, path_with_fake_glab};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Two pages: 3 repos, one of them a fork, 2 archived ones, and one that is
/// scheduled for deletion.
const PROJECTS: &str = r#"[
  {"path_with_namespace": "acme/web", "archived": false},
  {"path_with_namespace": "acme/platform/api", "archived": false},
  {"path_with_namespace": "acme/old", "archived": true}
][
  {"path_with_namespace": "acme/a/b/fork", "archived": false, "forked_from_project": {"id": 1}},
  {"path_with_namespace": "acme/a/older", "archived": true},
  {"path_with_namespace": "acme/gone", "archived": false, "marked_for_deletion_on": "2026-12-01"}
]"#;

/// The result of one gitctl run.
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A folder with what the fake `glab` answers in `glab/`, and `work/` to run
/// gitctl in.
struct Sandbox {
    dir: TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let sandbox = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::write(sandbox.path("gitconfig"), "").unwrap();
        fs::create_dir(sandbox.path("glab")).unwrap();
        fs::create_dir(sandbox.work()).unwrap();
        sandbox.glab("projects.json", PROJECTS);
        sandbox
    }

    /// A sandbox where `work/` is a root with `config`.
    fn with_root(config: &str) -> Self {
        let sandbox = Self::new();
        fs::create_dir(sandbox.path("work/.gitctl")).unwrap();
        fs::write(sandbox.path("work/.gitctl/config.toml"), config).unwrap();
        sandbox
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn work(&self) -> PathBuf {
        self.path("work")
    }

    /// Sets one of the files the fake `glab` answers from.
    fn glab(&self, file: &str, content: &str) {
        fs::write(self.path("glab").join(file), content).unwrap();
    }

    fn glab_calls(&self) -> String {
        fs::read_to_string(self.path("glab/calls")).unwrap_or_default()
    }

    fn command(&self, program: &str, dir: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(dir)
            .env("PATH", path_with_fake_glab())
            .env("FAKE_GLAB", self.path("glab"))
            .env("GIT_CONFIG_GLOBAL", self.path("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::null());
        command
    }

    fn git(&self, dir: &Path, args: &[&str]) {
        let output = self.command("git", dir, args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Creates a repo in `work/<path>`.
    fn repo(&self, path: &str) -> PathBuf {
        let repo = self.work().join(path);
        fs::create_dir_all(&repo).unwrap();
        self.git(&repo, &["init", "--quiet"]);
        repo
    }

    fn gitctl_in(&self, dir: &Path, args: &[&str]) -> Run {
        run(self.command(env!("CARGO_BIN_EXE_gitctl"), dir, args))
    }

    fn gitctl(&self, args: &[&str]) -> Run {
        self.gitctl_in(&self.work(), args)
    }

    /// Runs init in `dir`, expecting it to fail without creating a root there.
    /// Returns the error.
    fn init_fails(&self, dir: &Path, args: &[&str]) -> String {
        let marker = dir.join(".gitctl");
        let existed = marker.exists();
        let run = self.gitctl_in(dir, args);
        assert_eq!(run.code, 1, "{}", run.stdout);
        assert_eq!(run.stdout, "");
        assert_eq!(marker.exists(), existed);
        run.stderr
    }
}

fn run(mut command: Command) -> Run {
    let output = command.output().unwrap();
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

/// The path of the config file below `folder`, as gitctl prints it.
fn printed_config(folder: &str) -> String {
    format!("{folder}.gitctl{MAIN_SEPARATOR}config.toml")
}

/// ROOT-001
#[test]
fn init_writes_the_source_and_reports_the_repos() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.path("work/notes.txt"), "mine").unwrap();
    sandbox.repo("web");

    let run = sandbox.gitctl(&["init", "gitlab.com/acme"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!(
            "created {} for gitlab.com/acme: 3 repos (2 archived left out), run `gitctl sync` to clone them\n",
            printed_config("")
        )
    );
    assert_eq!(
        fs::read_to_string(sandbox.path("work/.gitctl/config.toml")).unwrap(),
        CONFIG
    );

    // Nothing was cloned, and what was there is untouched.
    let mut entries: Vec<_> = fs::read_dir(sandbox.work())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    entries.sort();
    assert_eq!(entries, [".gitctl", "notes.txt", "web"]);
    assert_eq!(
        fs::read_to_string(sandbox.path("work/notes.txt")).unwrap(),
        "mine"
    );
}

/// ROOT-001
#[test]
fn init_reports_as_json() {
    let sandbox = Sandbox::new();
    let run = sandbox.gitctl(&["-o", "json", "init", "gitlab.com/acme/platform"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    let root = document["root"].as_str().unwrap();
    assert!(Path::new(root).is_absolute(), "{root}");
    assert_eq!(
        fs::canonicalize(root).unwrap(),
        fs::canonicalize(sandbox.work()).unwrap()
    );
    assert_eq!(
        document,
        json!({
            "version": 1,
            "root": root,
            "source": { "provider": "gitlab", "host": "gitlab.com", "group": "acme/platform" },
            "repos_found": 3,
            "archived_left_out": 2,
        })
    );
}

/// ROOT-001
#[test]
fn init_says_nothing_about_archived_repos_when_there_are_none() {
    let sandbox = Sandbox::new();
    sandbox.glab(
        "projects.json",
        r#"[{"path_with_namespace": "acme/web", "archived": false}]"#,
    );
    let run = sandbox.gitctl(&["init", "gitlab.com/acme"]);
    assert_eq!(
        run.stdout,
        format!(
            "created {} for gitlab.com/acme: 1 repo, run `gitctl sync` to clone it\n",
            printed_config("")
        )
    );
}

/// ROOT-002
#[test]
fn init_creates_the_folder_it_is_given() {
    let sandbox = Sandbox::new();
    let run = sandbox.gitctl(&["init", "gitlab.com/acme", "new/deep"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(sandbox.path("work/new/deep/.gitctl/config.toml").is_file());
    assert!(!sandbox.path("work/.gitctl").exists());

    let run = sandbox.gitctl_in(
        sandbox.dir.path(),
        &["-C", "work", "init", "gitlab.com/acme", "other"],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(sandbox.path("work/other/.gitctl/config.toml").is_file());
}

/// ROOT-003
#[test]
fn init_refuses_a_root_and_folders_inside_one() {
    let sandbox = Sandbox::with_root(CONFIG);
    let inside = sandbox.path("work/platform");
    fs::create_dir(&inside).unwrap();

    for (dir, args) in [
        (sandbox.work(), vec!["init", "gitlab.com/other"]),
        (inside, vec!["init", "gitlab.com/other"]),
        (sandbox.work(), vec!["init", "gitlab.com/other", "new"]),
    ] {
        let error = sandbox.init_fails(&dir, &args);
        assert!(error.contains("is already a root"), "{error}");
    }
    assert!(!sandbox.path("work/new").exists());
    assert_eq!(
        fs::read_to_string(sandbox.path("work/.gitctl/config.toml")).unwrap(),
        CONFIG
    );
}

/// ROOT-004
#[test]
fn init_refuses_repos_worktrees_and_folders_inside_them() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("repo");
    let author = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    let mut commit = author.to_vec();
    commit.extend(["commit", "--quiet", "--allow-empty", "-m", "first"]);
    sandbox.git(&repo, &commit);
    sandbox.git(&repo, &["worktree", "add", "--quiet", "../worktree"]);
    let worktree = sandbox.path("work/worktree");
    assert!(worktree.join(".git").is_file());

    for checkout in [repo, worktree] {
        let inside = checkout.join("src");
        fs::create_dir(&inside).unwrap();
        for dir in [checkout, inside] {
            let error = sandbox.init_fails(&dir, &["init", "gitlab.com/acme"]);
            assert!(error.contains("is a git repository"), "{error}");
        }
    }
}

/// ROOT-005
#[test]
fn init_refuses_github_and_groups_it_cannot_list() {
    let sandbox = Sandbox::new();
    let error = sandbox.init_fails(&sandbox.work(), &["init", "github.com/acme", "new"]);
    assert_eq!(error, "error: GitHub is not supported yet\n");
    assert_eq!(sandbox.glab_calls(), "");

    sandbox.glab("projects.json", r#"{"message":"404 Group Not Found"}"#);
    sandbox.glab("failure", "glab: 404 Group Not Found (HTTP 404)");
    let error = sandbox.init_fails(&sandbox.work(), &["init", "gitlab.com/nope", "new"]);
    assert_eq!(
        error,
        "error: cannot list gitlab.com/nope: 404 Group Not Found (HTTP 404). \
         Check that the group exists and that your account can read it, then try again\n"
    );
    assert!(!sandbox.path("work/new").exists());
}

/// ROOT-006
#[test]
fn init_without_glab_says_to_install_it() {
    let sandbox = Sandbox::new();
    let mut command = sandbox.command(
        env!("CARGO_BIN_EXE_gitctl"),
        &sandbox.work(),
        &["init", "gitlab.com/acme"],
    );
    command.env("PATH", sandbox.path("glab"));
    let run = run(command);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.starts_with("error: glab is not installed"),
        "{}",
        run.stderr
    );
    assert!(!sandbox.path("work/.gitctl").exists());
}

/// ROOT-006
#[test]
fn init_without_a_login_says_to_log_in() {
    // glab would still list the public repos of the group.
    let sandbox = Sandbox::new();
    sandbox.glab("logged-out", "glab: 401 Unauthorized (HTTP 401)");
    let error = sandbox.init_fails(&sandbox.work(), &["init", "git.acme.dev/acme"]);
    assert_eq!(
        error,
        "error: cannot access git.acme.dev through glab: 401 Unauthorized (HTTP 401). \
         If you are not logged in, run `glab auth login --hostname git.acme.dev`\n"
    );
    assert_eq!(sandbox.glab_calls(), "api user --hostname git.acme.dev\n");
}

/// ROOT-006
#[test]
fn init_does_not_repeat_how_to_log_in() {
    let sandbox = Sandbox::new();
    sandbox.glab(
        "logged-out",
        "no token; run `glab auth login --hostname gitlab.com`",
    );
    let error = sandbox.init_fails(&sandbox.work(), &["init", "gitlab.com/acme"]);
    assert_eq!(
        error,
        "error: cannot access gitlab.com through glab: no token; run `glab auth login --hostname gitlab.com`\n"
    );
}

/// ROOT-006
#[test]
fn init_fails_when_the_list_is_cut_short() {
    let sandbox = Sandbox::new();
    sandbox.glab("failure", "glab: 502 Bad Gateway (HTTP 502)");
    let error = sandbox.init_fails(&sandbox.work(), &["init", "gitlab.com/acme"]);
    assert!(error.contains("502 Bad Gateway"), "{error}");
    assert!(error.contains("try again"), "{error}");
}

/// ROOT-007
#[test]
fn init_asks_for_every_page_with_subgroups_and_without_shared_projects() {
    let sandbox = Sandbox::new();
    let run = sandbox.gitctl(&["-o", "json", "init", "gitlab.com/acme/platform"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(document["repos_found"], 3);

    let calls = sandbox.glab_calls();
    let list = calls.lines().last().unwrap();
    for part in [
        "groups/acme%2Fplatform/projects?",
        "include_subgroups=true",
        "with_shared=false",
        "--paginate",
        "--hostname gitlab.com",
    ] {
        assert!(list.contains(part), "{part} is not in {list}");
    }
}

/// ROOT-012
#[test]
fn init_has_no_listing_line_when_piped() {
    let sandbox = Sandbox::new();
    for args in [
        vec!["init", "gitlab.com/acme", "text"],
        vec!["-o", "json", "init", "gitlab.com/acme", "json"],
    ] {
        let run = sandbox.gitctl(&args);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert_eq!(run.stderr, "");
        assert!(!run.stdout.contains("listing"), "{}", run.stdout);
    }
}

/// ROOT-012
#[cfg(target_os = "macos")]
#[test]
fn init_shows_a_listing_line_in_a_terminal() {
    let sandbox = Sandbox::new();
    // `script` runs a command in a terminal of its own and prints what it shows.
    let gitctl = env!("CARGO_BIN_EXE_gitctl");
    let args = ["-q", "/dev/null", gitctl, "init", "gitlab.com/acme"];
    let run = run(sandbox.command("script", &sandbox.work(), &args));
    assert_eq!(run.code, 0, "{}", run.stdout);
    let (before, after) = run.stdout.split_once("\r\x1b[2K").unwrap();
    assert!(before.ends_with("listing gitlab.com/acme..."), "{before}");
    assert!(after.starts_with("created "), "{after}");
}
