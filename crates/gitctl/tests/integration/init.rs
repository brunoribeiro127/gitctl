//! Tests for `gitctl init`. Each test names the acceptance criterion it checks
//! in its doc comment.
//!
//! Fakes of `glab` and `gh` play the git host's CLI, so no test needs a network or a
//! login.

use std::fs;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::common::{CONFIG, github_account, github_repo, path_with_fake_clis};
use crate::terminal::Terminal;
use gitctl_core::testing::{Denied, while_denied};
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

/// A folder with what the fake CLIs answer in `glab/` and `gh/`, and `work/` to run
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
        fs::create_dir(sandbox.path("gh")).unwrap();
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

    /// Sets one of the files the fake `gh` answers from.
    fn gh(&self, file: &str, content: &str) {
        fs::write(self.path("gh").join(file), content).unwrap();
    }

    fn gh_calls(&self) -> String {
        fs::read_to_string(self.path("gh/calls")).unwrap_or_default()
    }

    /// Runs init in `work/`, expecting it to succeed, and returns the config.
    fn init(&self, args: &[&str]) -> String {
        let mut all = vec!["init"];
        all.extend(args);
        let run = self.gitctl(&all);
        assert_eq!(run.code, 0, "{}", run.stderr);
        let config = self.path("work/.gitctl");
        let content = fs::read_to_string(config.join("config.toml")).unwrap();
        fs::remove_dir_all(config).unwrap();
        content
    }

    fn command(&self, program: &str, dir: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(dir)
            .env("PATH", path_with_fake_clis())
            .env("FAKE_GLAB", self.path("glab"))
            .env("FAKE_GH", self.path("gh"))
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

/// ROOT-001, ROOT-014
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
        format!("{CONFIG}include = [\"**\"]\n")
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

/// ROOT-002
#[test]
fn init_refuses_a_file() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.path("work/notes"), "mine").unwrap();
    let error = sandbox.init_fails(&sandbox.work(), &["init", "gitlab.com/acme", "notes"]);
    assert!(error.starts_with("error: cannot use "), "{error}");
    assert!(error.contains("notes as a root: "), "{error}");
    assert_eq!(
        fs::read_to_string(sandbox.path("work/notes")).unwrap(),
        "mine"
    );
    assert_eq!(sandbox.glab_calls(), "");
}

/// ROOT-002
#[test]
fn init_in_a_folder_that_cannot_be_written_fails() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    for args in [
        &["init", "gitlab.com/acme"][..],
        &["init", "gitlab.com/acme", "new"],
    ] {
        let init = || sandbox.init_fails(&work, args);
        let Some(error) = while_denied(Denied::Write, &work, init) else {
            return;
        };
        assert!(
            error.starts_with("error: cannot create a root in "),
            "{error}"
        );
        assert!(!sandbox.path("work/new").exists());
    }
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
fn init_refuses_groups_it_cannot_list() {
    let sandbox = Sandbox::new();
    sandbox.glab("projects.json", r#"{"message":"404 Group Not Found"}"#);
    sandbox.glab("failure", "glab: 404 Group Not Found (HTTP 404)");
    let error = sandbox.init_fails(&sandbox.work(), &["init", "gitlab.com/nope", "new"]);
    assert_eq!(
        error,
        "error: cannot list gitlab.com/nope: 404 Group Not Found (HTTP 404). \
         It may not exist, or your glab login may not have access to it. Check both, then try again\n"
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

/// ROOT-006, AUTH-012
#[test]
fn init_without_a_login_says_to_log_in() {
    // glab would still list the public repos of the group.
    let sandbox = Sandbox::new();
    sandbox.glab("logged-out", "glab: 401 Unauthorized (HTTP 401)");
    let error = sandbox.init_fails(
        &sandbox.work(),
        &["init", "git.acme.dev/acme", "--provider", "gitlab"],
    );
    assert_eq!(
        error,
        "error: cannot access git.acme.dev through glab: 401 Unauthorized (HTTP 401). \
         If you are not logged in, run `gitctl auth login git.acme.dev --provider gitlab`\n"
    );
    assert_eq!(sandbox.glab_calls(), "api user --hostname git.acme.dev\n");
}

/// ROOT-006, AUTH-012
#[test]
fn init_names_its_own_login_even_if_glab_does_too() {
    let sandbox = Sandbox::new();
    sandbox.glab(
        "logged-out",
        "no token; run `glab auth login --hostname gitlab.com`",
    );
    let error = sandbox.init_fails(&sandbox.work(), &["init", "gitlab.com/acme"]);
    assert_eq!(
        error,
        "error: cannot access gitlab.com through glab: no token; run `glab auth login --hostname gitlab.com`. \
         If you are not logged in, run `gitctl auth login gitlab.com`\n"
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
#[test]
fn init_shows_a_listing_line_in_a_terminal() {
    let sandbox = Sandbox::new();
    let gitctl = env!("CARGO_BIN_EXE_gitctl");
    let command = sandbox.command(gitctl, &sandbox.work(), &["init", "gitlab.com/acme"]);
    let mut terminal = Terminal::start(&command);
    terminal.wait_for("listing gitlab.com/acme...");
    let (code, shown) = terminal.finish();
    assert_eq!(code, 0, "{shown}");
    assert!(shown.starts_with("created "), "{shown}");
}

/// GITHUB-001, ROOT-014
#[test]
fn init_counts_every_repo_of_a_github_organization() {
    let sandbox = Sandbox::new();
    let mut private = github_repo("acme/api");
    private["private"] = json!(true);
    let mut fork = github_repo("acme/fork");
    fork["fork"] = json!(true);
    let mut old = github_repo("acme/old");
    old["archived"] = json!(true);
    github_account(&sandbox.path("gh"), "acme", "Organization", &[]);
    // gh prints one array per page.
    let first = json!([github_repo("acme/web"), private]);
    sandbox.gh("orgs-acme-repos", &format!("{first}{}", json!([fork, old])));

    let run = sandbox.gitctl(&["init", "github.com/acme"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!(
            "created {} for github.com/acme: 3 repos (1 archived left out), run `gitctl sync` to clone them\n",
            printed_config("")
        )
    );
    assert_eq!(
        fs::read_to_string(sandbox.path("work/.gitctl/config.toml")).unwrap(),
        "[source]\nprovider = \"github\"\nhost = \"github.com\"\ngroup = \"acme\"\ninclude = [\"**\"]\n"
    );
    let calls = sandbox.gh_calls();
    let list = calls.lines().last().unwrap();
    for part in ["type=all", "--paginate", "--hostname github.com"] {
        assert!(list.contains(part), "{part} is not in {list}");
    }
    assert_eq!(sandbox.glab_calls(), "");
}

/// GITHUB-004
#[test]
fn init_refuses_a_github_group_with_several_parts() {
    let sandbox = Sandbox::new();
    let error = sandbox.init_fails(&sandbox.work(), &["init", "github.com/acme/web", "new"]);
    assert_eq!(
        error,
        "error: github.com/acme/web is not an organization or account on GitHub. \
         Give only its name, such as github.com/acme\n"
    );
    assert!(!sandbox.path("work/new").exists());
    assert_eq!(sandbox.gh_calls(), "");
}

/// GITHUB-005
#[test]
fn init_tells_the_provider_from_the_name_of_the_host() {
    let sandbox = Sandbox::new();
    github_account(&sandbox.path("gh"), "acme", "Organization", &[]);
    for (host, provider) in [
        ("github.com", "github"),
        ("GitHub.acme.dev", "github"),
        ("acme.ghe.com", "github"),
        ("gitlab.acme.dev", "gitlab"),
        ("acme.gitlab-dedicated.com", "gitlab"),
    ] {
        let config = sandbox.init(&[&format!("{host}/acme")]);
        assert!(
            config.contains(&format!("provider = \"{provider}\"")),
            "{host}: {config}"
        );
        let calls = match provider {
            "github" => sandbox.gh_calls(),
            _ => sandbox.glab_calls(),
        };
        let asked = format!("--hostname {}", host.to_lowercase());
        assert!(calls.lines().last().unwrap().ends_with(&asked), "{calls}");
    }
}

/// GITHUB-006
#[test]
fn init_says_what_to_do_when_gh_does_not_work() {
    let sandbox = Sandbox::new();
    let args = ["init", "github.com/acme"];
    let mut command = sandbox.command(env!("CARGO_BIN_EXE_gitctl"), &sandbox.work(), &args);
    command.env("PATH", sandbox.path("gh"));
    let run = run(command);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.starts_with("error: gh is not installed"),
        "{}",
        run.stderr
    );
    assert!(!sandbox.path("work/.gitctl").exists());

    let repos = [github_repo("acme/web")];
    github_account(&sandbox.path("gh"), "acme", "Organization", &repos);
    sandbox.gh("orgs-acme-repos.failure", "gh: Bad Gateway (HTTP 502)");
    let error = sandbox.init_fails(&sandbox.work(), &args);
    assert!(error.contains("Bad Gateway (HTTP 502)"), "{error}");
    assert!(error.contains("try again"), "{error}");

    sandbox.gh("logged-out", "gh: Bad credentials (HTTP 401)");
    let error = sandbox.init_fails(&sandbox.work(), &args);
    assert_eq!(
        error,
        "error: cannot access github.com through gh: Bad credentials (HTTP 401). \
         If you are not logged in, run `gitctl auth login github.com`\n"
    );
}

/// GITHUB-007
#[test]
fn init_names_both_causes_when_a_github_group_cannot_be_listed() {
    let sandbox = Sandbox::new();
    let error = sandbox.init_fails(&sandbox.work(), &["init", "github.com/nope"]);
    assert_eq!(
        error,
        "error: cannot list github.com/nope: Not Found (HTTP 404). \
         It may not exist, or your gh login may not have access to it. Check both, then try again\n"
    );

    // An organization with single sign-on, which the login is not authorized for.
    github_account(&sandbox.path("gh"), "acme", "Organization", &[]);
    sandbox.gh(
        "orgs-acme-repos.failure",
        "gh: Resource protected by organization SAML enforcement. (HTTP 403)\n\
         Authorize in your web browser: https://github.com/orgs/acme/sso?authorization_request=A1",
    );
    let error = sandbox.init_fails(&sandbox.work(), &["init", "github.com/acme"]);
    assert!(
        error.contains("https://github.com/orgs/acme/sso?authorization_request=A1"),
        "{error}"
    );
    assert!(error.contains("may not have access"), "{error}");
}

/// GITHUB-011
#[test]
fn init_asks_for_the_provider_when_the_name_does_not_tell() {
    let sandbox = Sandbox::new();
    for host in ["git.acme.dev", "github-to-gitlab.acme.dev"] {
        let address = format!("{host}/platform");
        let error = sandbox.init_fails(&sandbox.work(), &["init", &address, "new"]);
        assert_eq!(
            error,
            format!(
                "error: cannot tell the provider of {host} from its name. \
                 Set it with --provider, to one of: github, gitlab\n"
            )
        );
    }
    assert!(!sandbox.path("work/new").exists());
    assert_eq!(sandbox.gh_calls() + &sandbox.glab_calls(), "");
}

/// GITHUB-012
#[test]
fn init_uses_the_provider_it_is_given_whatever_the_host() {
    let sandbox = Sandbox::new();
    github_account(&sandbox.path("gh"), "acme", "Organization", &[]);
    for (host, provider) in [
        ("git.acme.dev", "github"),
        ("git.acme.dev", "gitlab"),
        ("gitlab.acme.dev", "github"),
        ("github.acme.dev", "gitlab"),
    ] {
        let config = sandbox.init(&[&format!("{host}/acme"), "--provider", provider]);
        assert!(
            config.contains(&format!("provider = \"{provider}\"\nhost = \"{host}\"")),
            "{config}"
        );
    }
}

/// HOST-001, HOST-003, ROOT-014
#[test]
fn init_without_a_group_counts_the_projects_of_every_group() {
    let sandbox = Sandbox::new();
    // One array per page.
    sandbox.glab(
        "projects.json",
        r#"[
          {"path_with_namespace": "platform/web", "archived": false, "namespace": {"kind": "group"}},
          {"path_with_namespace": "data/etl/jobs", "archived": false, "namespace": {"kind": "group"}},
          {"path_with_namespace": "ana/web", "archived": false, "namespace": {"kind": "user"}}
        ][
          {"path_with_namespace": "data/old", "archived": true, "namespace": {"kind": "group"}},
          {"path_with_namespace": "ana/old", "archived": true, "namespace": {"kind": "user"}},
          {"path_with_namespace": "data/gone", "archived": false, "marked_for_deletion_on": "2026-12-01", "namespace": {"kind": "group"}}
        ]"#,
    );
    let run = sandbox.gitctl(&["init", "gitlab.acme.dev"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!(
            "created {} for gitlab.acme.dev: 2 repos (1 archived left out), run `gitctl sync` to clone them\n",
            printed_config("")
        )
    );
    assert_eq!(
        fs::read_to_string(sandbox.path("work/.gitctl/config.toml")).unwrap(),
        "[source]\nprovider = \"gitlab\"\nhost = \"gitlab.acme.dev\"\ninclude = [\"**\"]\n"
    );
    let calls = sandbox.glab_calls();
    let list = calls.lines().last().unwrap();
    assert!(list.contains("--paginate"), "{list}");
    // That would leave out what everyone in the company can read.
    assert!(!list.contains("membership"), "{list}");
}

/// HOST-002, HOST-003
#[test]
fn init_without_a_group_counts_the_repos_of_every_organization() {
    let sandbox = Sandbox::new();
    let gh = sandbox.path("gh");
    let mut old = github_repo("data/old");
    old["archived"] = json!(true);
    let platform = [github_repo("platform/web"), github_repo("platform/api")];
    github_account(&gh, "platform", "Organization", &platform);
    github_account(&gh, "data", "Organization", &[github_repo("data/web"), old]);
    github_account(&gh, "ana", "User", &[github_repo("ana/web")]);
    sandbox.gh(
        "organizations",
        r#"[{"login": "platform"}][{"login": "data"}]"#,
    );
    let run = sandbox.gitctl(&["init", "github.acme.dev"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("for github.acme.dev: 3 repos (1 archived left out)"),
        "{}",
        run.stdout
    );
}

/// HOST-004
#[test]
fn init_needs_a_group_on_public_hosts() {
    let sandbox = Sandbox::new();
    for host in ["github.com", "gitlab.com"] {
        for args in [
            vec!["init", host],
            vec!["init", host, "new"],
            vec!["init", host, "--provider", "gitlab"],
        ] {
            let error = sandbox.init_fails(&sandbox.work(), &args);
            assert_eq!(
                error,
                format!(
                    "error: {host} needs a group, such as {host}/acme. \
                     Only a company's own host can be used without one\n"
                )
            );
        }
    }
    assert!(!sandbox.path("work/new").exists());
    assert_eq!(sandbox.gh_calls() + &sandbox.glab_calls(), "");
}

/// HOST-010
#[test]
fn init_fails_when_part_of_a_host_cannot_be_listed() {
    let sandbox = Sandbox::new();
    let repos = [github_repo("platform/web")];
    github_account(&sandbox.path("gh"), "platform", "Organization", &repos);
    sandbox.gh(
        "organizations",
        r#"[{"login": "platform"}, {"login": "data"}]"#,
    );
    let error = sandbox.init_fails(&sandbox.work(), &["init", "github.acme.dev"]);
    assert_eq!(
        error,
        "error: cannot list every group of github.acme.dev: the organization data: Not Found (HTTP 404). \
         Try again, and if it still fails, check what your gh login has access to\n"
    );

    sandbox.glab("failure", "glab: 502 Bad Gateway (HTTP 502)");
    let error = sandbox.init_fails(&sandbox.work(), &["init", "gitlab.acme.dev"]);
    assert!(error.contains("502 Bad Gateway"), "{error}");
    assert!(error.contains("Try again"), "{error}");
}

/// HOST-012
#[test]
fn init_without_a_group_has_a_null_group_in_json() {
    let sandbox = Sandbox::new();
    let run = sandbox.gitctl(&["-o", "json", "init", "gitlab.acme.dev"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(
        document["source"],
        json!({ "provider": "gitlab", "host": "gitlab.acme.dev", "group": null })
    );
}
