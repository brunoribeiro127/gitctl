//! Tests for `gitctl doctor`. Each test names the acceptance criterion it checks in its
//! doc comment.

use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::{Path, PathBuf};

use gitctl_core::testing::{Denied, link_to_folder, while_denied};
use serde_json::{Value, json};

use crate::common::path_with_fake_clis;
use crate::sandbox::{Run, Sandbox, archived, company_project, entries, project};

/// Runs `gitctl -o json doctor` with more arguments.
fn doctor(sandbox: &Sandbox, args: &[&str]) -> Run {
    let mut all = vec!["-o", "json", "doctor"];
    all.extend(args);
    sandbox.gitctl(&all)
}

/// Name, result and message of each check, from `-o json` output.
fn checks(run: &Run) -> Vec<(String, String, String)> {
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    document["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| {
            (
                text(&check["check"]),
                text(&check["result"]),
                text(&check["message"]),
            )
        })
        .collect()
}

/// The results of the checks, in order.
fn results(run: &Run) -> Vec<String> {
    checks(run)
        .into_iter()
        .map(|(_, result, _)| result)
        .collect()
}

/// Renames the project `old` to `new` on the host.
fn rename(sandbox: &Sandbox, old: &str, new: &str) {
    let folder = |path: &str| sandbox.path(&format!("remotes/{path}.git"));
    fs::create_dir_all(folder(new).parent().unwrap()).unwrap();
    fs::rename(folder(old), folder(new)).unwrap();
    sandbox.answers(old, &project(new));
}

/// A root with a clone of `acme/platform/gateway` that is now `acme/platform/api`.
fn with_renamed() -> Sandbox {
    let sandbox = Sandbox::with_projects(&[project("acme/platform/api")]);
    sandbox.clone_project("acme/platform/gateway", "platform/gateway");
    rename(&sandbox, "acme/platform/gateway", "acme/platform/api");
    sandbox
}

fn origin(sandbox: &Sandbox, repo: &str) -> String {
    let repo = sandbox.root().join(repo);
    sandbox.git(&repo, &["config", "remote.origin.url"])
}

/// Every file of the root with its content, without the lock and what git keeps for
/// itself.
fn files(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for name in entries(folder) {
        let path = folder.join(&name);
        if path.is_dir() {
            found.extend(files(&path));
        } else if name != "root.lock" {
            found.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    found
}

/// Checks that `doctor --fix` leaves the only clone alone, for a reason that has `reason`.
fn assert_left_alone(sandbox: &Sandbox, reason: &str) {
    let before = files(&sandbox.root());
    for args in [&["--fix"][..], &[]] {
        let run = doctor(sandbox, args);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(run.outcome("platform/gateway"), "needs-attention");
        let message = run.message("platform/gateway");
        assert!(message.contains(reason), "{message}");
        assert_eq!(run.warnings().len(), 1);
    }
    assert!(files(&sandbox.root()) == before, "{reason}: files changed");
}

/// DOCTOR-001
#[test]
fn a_root_where_everything_works_is_ok() {
    let sandbox = Sandbox::with_projects(&[project("acme/api"), project("acme/web")]);
    sandbox.clone_project("acme/api", "api");
    let run = doctor(&sandbox, &[]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let checks = checks(&run);
    let names: Vec<_> = checks.iter().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(names, ["git", "config", "cli", "host-access", "git-access"]);
    assert_eq!(results(&run), ["ok"; 5]);
    let messages: Vec<_> = checks.iter().map(|(.., text)| text.as_str()).collect();
    assert!(messages[0].starts_with(|c: char| c.is_ascii_digit()));
    assert_eq!(
        messages[1..],
        ["gitlab.com/acme", "glab 1.80.0", "2 repos", "over SSH"]
    );
    assert_eq!(run.outcome("api"), "ok");
    assert_eq!(run.message("api"), "");
}

/// DOCTOR-001
#[test]
fn github_is_checked_through_gh() {
    let repo = crate::common::github_repo("acme/web");
    let sandbox = Sandbox::with_github("acme", "Organization", &[repo]);
    sandbox.remote("acme/web", "main");
    let run = doctor(&sandbox, &[]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(checks(&run)[2].2, "gh 2.60.0");
}

/// DOCTOR-002
#[test]
fn a_config_that_is_not_valid_is_an_error() {
    let sandbox = Sandbox::with_config("[source]\nprovider = \"none\"\n");
    sandbox.repo("web");
    let run = doctor(&sandbox, &[]);
    assert_eq!(run.code, 1);
    assert_eq!(
        results(&run),
        ["ok", "error", "skipped", "skipped", "skipped"]
    );
    let checks = checks(&run);
    assert!(checks[1].2.contains("config.toml"), "{}", checks[1].2);
    assert_eq!(checks[2].2, "it needs config");
    assert!(run.outcomes().is_empty());
    assert_eq!(sandbox.glab_calls(), "");
}

/// DOCTOR-002, DOCTOR-016, AUTH-012
#[test]
fn a_login_that_does_not_work_is_an_error() {
    let sandbox = with_renamed();
    sandbox.glab("logged-out", "glab: 401 Unauthorized (HTTP 401)");
    for args in [&[][..], &["--fix"]] {
        let run = doctor(&sandbox, args);
        assert_eq!(run.code, 1);
        assert_eq!(results(&run), ["ok", "ok", "ok", "error", "skipped"]);
        let message = &checks(&run)[3].2;
        assert!(message.contains("run `gitctl auth login`"), "{message}");
        assert!(run.outcomes().is_empty());
    }
    assert!(sandbox.path("root/platform/gateway").exists());

    let run = sandbox.gitctl(&["doctor"]);
    assert!(
        run.stdout
            .contains("\ngit-access    skipped   it needs host-access\n")
    );
    assert!(!run.stdout.contains("repos:"), "{}", run.stdout);
}

/// A folder for `PATH` that has the program `name`, but not `other`.
fn folder_with(sandbox: &Sandbox, name: &str, other: &str) -> PathBuf {
    let file = |name: &str| format!("{name}{EXE_SUFFIX}");
    let path = path_with_fake_clis();
    let program = std::env::split_paths(&path)
        .map(|folder| folder.join(file(name)))
        .find(|program| program.is_file())
        .unwrap();
    let folder = if cfg!(windows) {
        // git only works from the folder it is installed in.
        program.parent().unwrap().to_path_buf()
    } else {
        let folder = sandbox.path(&format!("only-{name}"));
        fs::create_dir(&folder).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&program, folder.join(name)).unwrap();
        folder
    };
    assert!(!folder.join(file(other)).exists(), "{}", folder.display());
    folder
}

/// DOCTOR-002
#[test]
fn missing_programs_are_errors() {
    let sandbox = Sandbox::with_projects(&[project("acme/web")]);
    let doctor_with = |path: PathBuf| {
        let mut command = sandbox.gitctl_command(&sandbox.root(), &["-o", "json", "doctor"]);
        command.env("PATH", path);
        crate::sandbox::run(command)
    };

    let run = doctor_with(folder_with(&sandbox, "git", "glab"));
    assert_eq!(run.code, 1);
    assert_eq!(results(&run), ["ok", "ok", "error", "skipped", "skipped"]);
    let message = &checks(&run)[2].2;
    assert!(message.contains("glab is not installed"), "{message}");

    let run = doctor_with(folder_with(&sandbox, "glab", "git"));
    assert_eq!(run.code, 1);
    assert_eq!(results(&run), ["error", "ok", "ok", "ok", "skipped"]);
    assert_eq!(checks(&run)[4].2, "it needs git");
    assert!(run.outcomes().is_empty());
}

/// DOCTOR-003, DOCTOR-016
#[test]
fn repos_that_git_cannot_read_are_an_error() {
    let sandbox = with_renamed();
    fs::remove_dir_all(sandbox.path("remotes/acme/platform/api.git")).unwrap();
    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.code, 1);
    assert_eq!(results(&run), ["ok", "ok", "ok", "ok", "error"]);
    let message = &checks(&run)[4].2;
    assert!(
        message.starts_with("git cannot read gitlab.com/acme/platform/api over SSH: fatal: "),
        "{message}"
    );
    assert!(message.contains("SSH key"), "{message}");
    assert_eq!(run.outcomes().len(), 1);
    assert!(sandbox.path("root/platform/gateway").exists());

    sandbox.glab("protocol", "https");
    let message = &checks(&doctor(&sandbox, &[]))[4].2;
    assert!(message.contains("over HTTPS: "), "{message}");

    sandbox.lists(&[]);
    let run = doctor(&sandbox, &[]);
    assert_eq!(run.code, 0);
    assert_eq!(results(&run), ["ok", "ok", "ok", "ok", "skipped"]);
}

/// DOCTOR-004
#[test]
fn doctor_only_works_in_a_root() {
    let sandbox = Sandbox::new();
    for args in [&["doctor"][..], &["doctor", "--fix"]] {
        let run = sandbox.gitctl(args);
        assert_eq!(run.code, 1);
        assert_eq!(run.stdout, "");
        assert!(run.stderr.contains("not in a root"), "{}", run.stderr);
    }
    assert_eq!(sandbox.glab_calls(), "");
}

/// DOCTOR-005, DOCTOR-006, DOCTOR-014, CLEAN-030
#[test]
fn every_repo_that_does_not_match_says_what_to_do() {
    let sandbox = Sandbox::with_projects(&[
        archived("acme/old-tool"),
        project("acme/api"),
        project("acme/new"),
        project("acme/ok"),
    ]);
    for (path, folder) in [
        ("acme/old-tool", "old-tool"),
        ("acme/old", "old"),
        ("acme/ok", "ok"),
        ("acme/gone", "gone"),
        ("acme/billing", "billing"),
        ("acme/unknown", "unknown"),
        ("ana/notes", "notes"),
        ("ana/api", "api"),
    ] {
        sandbox.clone_project(path, folder);
    }
    sandbox.repo("no-origin");
    rename(&sandbox, "acme/old", "acme/new");
    rename(&sandbox, "acme/billing", "finance/billing");
    for path in ["ana/notes", "ana/api"] {
        sandbox.answers(path, &project(path));
    }
    sandbox.glab("project-acme-unknown.failure", "glab: Oops (HTTP 502)");
    sandbox.remote("acme/api", "main");

    let before = files(&sandbox.root());
    let run = doctor(&sandbox, &[]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(files(&sandbox.root()), before);
    assert!(!sandbox.path("root/.gitctl/root.lock").exists());

    let move_out = |repo: &str| {
        format!(
            "move it out of the root, add it to exclude, or run `gitctl clean {repo}` if you do not need it"
        )
    };
    for (repo, outcome, message) in [
        ("ok", "ok", String::new()),
        ("old", "fixable", "would move to new and update origin".to_owned()),
        ("billing", "needs-attention", move_out("billing")),
        ("notes", "needs-attention", move_out("notes")),
        (
            "api",
            "needs-attention",
            "move it out of the root or correct its origin".to_owned(),
        ),
        (
            "gone",
            "needs-attention",
            "check your access to it, or run `gitctl clean gone` if you do not need it".to_owned(),
        ),
        (
            "old-tool",
            "needs-attention",
            "add its exact path to include or exclude to keep it, or run `gitctl clean old-tool` if you do not need it".to_owned(),
        ),
        ("unknown", "needs-attention", "run doctor again".to_owned()),
        (
            "no-origin",
            "needs-attention",
            "no remote named origin, add one or add the repo to exclude".to_owned(),
        ),
    ] {
        assert_eq!(run.outcome(repo), outcome, "{repo}");
        assert_eq!(run.message(repo), message, "{repo}");
    }
    let warnings = run.warnings();
    let codes: Vec<_> = warnings.iter().map(|(_, code, _)| code.as_str()).collect();
    assert_eq!(
        codes,
        [
            "remote-mismatch",
            "renamed",
            "gone",
            "not-listed",
            "renamed",
            "archived",
            "not-checked"
        ]
    );
    assert_eq!(warnings[1].2, "renamed to finance/billing on the host");
    assert_eq!(sandbox.sync(&["--no-clone"]).warnings(), warnings);

    let run = doctor(&sandbox, &["--fix", "--include", "billing"]);
    assert_eq!(run.outcome("billing"), "needs-attention");
    assert_eq!(
        origin(&sandbox, "billing"),
        "git@gitlab.com:acme/billing.git"
    );
}

/// DOCTOR-007, DOCTOR-013
#[test]
fn a_renamed_repo_is_moved_with_all_its_work() {
    let sandbox = with_renamed();
    let old = sandbox.path("root/platform/gateway");
    fs::write(old.join("README"), "stashed\n").unwrap();
    sandbox.git(&old, &["stash", "--quiet"]);
    fs::write(old.join("README"), "edited\n").unwrap();
    fs::write(old.join(".git/info/exclude"), "ignored\n").unwrap();
    fs::write(old.join("ignored"), "mine\n").unwrap();
    sandbox.git(&old, &["branch", "wip"]);

    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.outcome("platform/gateway"), "fixed");
    assert_eq!(
        run.message("platform/gateway"),
        "moved to platform/api, updated origin"
    );
    assert_eq!(run.warnings(), []);

    let new = sandbox.path("root/platform/api");
    assert!(!old.exists());
    assert_eq!(fs::read_to_string(new.join("README")).unwrap(), "edited\n");
    assert_eq!(fs::read_to_string(new.join("ignored")).unwrap(), "mine\n");
    assert_eq!(sandbox.git(&new, &["stash", "list"]).lines().count(), 1);
    sandbox.git(&new, &["rev-parse", "wip"]);
    assert_eq!(
        origin(&sandbox, "platform/api"),
        "git@gitlab.com:acme/platform/api.git"
    );

    let before = files(&sandbox.root());
    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.outcome("platform/api"), "ok");
    assert_eq!(files(&sandbox.root()), before);

    let run = sandbox.sync(&[]);
    assert_eq!(run.repos(), ["platform/api"]);
    assert_eq!(run.outcome("platform/api"), "up-to-date");
    assert_eq!(run.warnings(), []);
}

/// DOCTOR-008, DOCTOR-009
#[test]
fn after_a_group_was_renamed_only_the_origins_change() {
    let sandbox = Sandbox::with_projects(
        &["api", "short", "web"].map(|name| project(&format!("acme/{name}"))),
    );
    sandbox.add_git_config("[url \"git@gitlab.com:\"]\ninsteadOf = gl:\n");
    let remotes = sandbox.path("remotes").to_str().unwrap().replace('\\', "/");
    sandbox.add_git_config(&format!(
        "[url \"{remotes}/\"]\ninsteadOf = https://ana@gitlab.com/\n"
    ));
    let urls = [
        ("api", "git@gitlab.com:", ".git"),
        ("short", "gl:", ""),
        ("web", "https://ana@gitlab.com/", ".git"),
    ];
    for (name, start, end) in urls {
        sandbox.clone_project(&format!("old/{name}"), name);
        let url = format!("{start}old/{name}{end}");
        let repo = sandbox.root().join(name);
        sandbox.git(&repo, &["remote", "set-url", "origin", &url]);
        rename(&sandbox, &format!("old/{name}"), &format!("acme/{name}"));
    }
    // git applies one rule only, so the short name leads to an address of its own.
    sandbox.add_git_config(&format!(
        "[url \"{remotes}/acme/\"]\ninsteadOf = gl:acme/\n"
    ));

    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    for (name, start, end) in urls {
        assert_eq!(run.outcome(name), "fixed", "{}", run.message(name));
        assert_eq!(run.message(name), "updated origin");
        assert_eq!(origin(&sandbox, name), format!("{start}acme/{name}{end}"));
    }
    assert_eq!(entries(&sandbox.root()), [".gitctl", "api", "short", "web"]);
}

/// DOCTOR-008
#[test]
fn a_folder_in_another_case_is_not_moved() {
    let sandbox = Sandbox::with_projects(&[project("acme/Web")]);
    sandbox.clone_project("old/web", "web");
    rename(&sandbox, "old/web", "acme/Web");
    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.message("web"), "updated origin");
    assert_eq!(origin(&sandbox, "web"), "git@gitlab.com:acme/Web.git");
    assert_eq!(doctor(&sandbox, &[]).outcome("web"), "ok");
}

/// DOCTOR-010
#[test]
fn a_repo_is_not_moved_where_it_cannot_go() {
    let sandbox = with_renamed();
    sandbox.configure("exclude = [\"platform/api\"]");
    assert_left_alone(&sandbox, "the config leaves out platform/api");

    let sandbox = with_renamed();
    let taken = sandbox.path("root/platform/api");
    fs::create_dir(&taken).unwrap();
    fs::write(taken.join("notes"), "").unwrap();
    assert_left_alone(&sandbox, "platform/api exists and is not a repo");

    let sandbox = with_renamed();
    let remote = sandbox.path("remotes/acme/platform/api.git");
    let repo = sandbox.path("root/platform/api");
    let (from, to) = (remote.to_str().unwrap(), repo.to_str().unwrap());
    sandbox.git(&sandbox.root(), &["clone", "--quiet", from, to]);
    let url = "git@gitlab.com:acme/platform/api.git";
    sandbox.git(&repo, &["remote", "set-url", "origin", url]);
    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.outcome("platform/api"), "ok");
    assert_eq!(run.outcome("platform/gateway"), "needs-attention");
    let message = run.message("platform/gateway");
    assert!(
        message.contains("platform/api is already a repo"),
        "{message}"
    );

    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/platform/gateway/deep")]);
    sandbox.remote("acme/platform/gateway/deep", "main");
    sandbox.answers(
        "acme/platform/gateway",
        &project("acme/platform/gateway/deep"),
    );
    assert_left_alone(&sandbox, "platform/gateway is a repo and would hold it");

    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/a"), project("acme/../out")]);
    sandbox.remote("acme/a", "main");
    sandbox.answers("acme/platform/gateway", &project("acme/../out"));
    assert_left_alone(&sandbox, "the host gave no valid path");
}

/// DOCTOR-010
#[test]
fn a_repo_is_not_moved_out_of_the_root() {
    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/link/api")]);
    sandbox.answers("acme/platform/gateway", &project("acme/link/api"));
    if !link_to_folder(&sandbox.path("glab"), &sandbox.path("root/link")) {
        return;
    }
    let run = doctor(&sandbox, &["--fix"]);
    let message = run.message("platform/gateway");
    assert!(message.contains("leads outside the root"), "{message}");
    assert!(sandbox.path("root/platform/gateway").exists());
}

/// DOCTOR-010
#[test]
fn a_repo_with_a_missing_worktree_is_not_moved_and_the_others_are() {
    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/platform/api"), project("acme/new")]);
    sandbox.clone_project("acme/old", "old");
    rename(&sandbox, "acme/old", "acme/new");
    let repo = sandbox.path("root/platform/gateway");
    let worktree = sandbox.path("feature");
    let path = worktree.to_str().unwrap();
    sandbox.git(
        &repo,
        &["worktree", "add", "--quiet", path, "-b", "feature"],
    );
    fs::rename(&worktree, sandbox.path("moved")).unwrap();

    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.code, 0);
    assert_eq!(run.outcome("old"), "fixed");
    assert_eq!(run.outcome("platform/gateway"), "needs-attention");
    let message = run.message("platform/gateway");
    for part in [
        "feature is missing",
        "git worktree prune",
        "git worktree repair",
    ] {
        assert!(message.contains(part), "{message}");
    }

    // What the message says to do works.
    let moved = sandbox.path("moved");
    let moved = moved.to_str().unwrap();
    sandbox.git(&repo, &["worktree", "repair", moved]);
    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.outcome("platform/gateway"), "fixed");
}

/// DOCTOR-011
#[test]
fn an_origin_that_cannot_be_updated_for_sure_is_left_alone() {
    let set_up = |args: &[&str]| {
        let sandbox = with_renamed();
        sandbox.git(&sandbox.path("root/platform/gateway"), args);
        sandbox
    };
    let more = "git@gitlab.com:acme/more.git";
    let sandbox = set_up(&["remote", "set-url", "--add", "origin", more]);
    assert_left_alone(&sandbox, "it has more than one URL");
    let sandbox = set_up(&["remote", "set-url", "--push", "origin", more]);
    assert_left_alone(&sandbox, "it has more than one URL");

    let sandbox = set_up(&["remote", "set-url", "origin", "short:gateway"]);
    sandbox.add_git_config("[url \"git@gitlab.com:acme/platform/\"]\ninsteadOf = short:\n");
    assert_left_alone(&sandbox, "it does not end in acme/platform/gateway");

    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/web"), project("acme/platform/api")]);
    sandbox.remote("acme/web", "main");
    fs::remove_dir_all(sandbox.path("remotes/acme/platform/api.git")).unwrap();
    assert_left_alone(&sandbox, "git cannot read gitlab.com/acme/platform/api");
}

/// Adds a linked worktree with a local edit in `folder`.
fn add_worktree(sandbox: &Sandbox, repo: &Path, folder: &Path, branch: &str) {
    let path = folder.to_str().unwrap();
    sandbox.git(repo, &["worktree", "add", "--quiet", path, "-b", branch]);
    fs::write(folder.join("README"), "edited\n").unwrap();
}

/// Checks that git works in a worktree, and that its edit is there.
fn assert_works(sandbox: &Sandbox, worktree: &Path, branch: &str) {
    assert_eq!(sandbox.current_branch(worktree), branch);
    let status = sandbox.git(worktree, &["status", "--porcelain"]);
    assert_eq!(status, "M README");
}

/// DOCTOR-012
#[test]
fn a_repair_that_stopped_after_the_move_is_completed() {
    let sandbox = with_renamed();
    let repo = sandbox.path("root/platform/gateway");
    let one = sandbox.path("one");
    add_worktree(&sandbox, &repo, &one, "one");
    add_worktree(&sandbox, &repo, &repo.join("inner"), "inner");
    let new = sandbox.path("root/platform/api");
    fs::rename(&repo, &new).unwrap();

    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.outcome("platform/api"), "fixed");
    let message = run.message("platform/api");
    assert_eq!(message, "reconnected 2 worktrees, updated origin");
    assert_works(&sandbox, &new.join("inner"), "inner");
    assert_works(&sandbox, &one, "one");
    assert_eq!(
        origin(&sandbox, "platform/api"),
        "git@gitlab.com:acme/platform/api.git"
    );
}

/// DOCTOR-006, DOCTOR-015
#[test]
fn only_fixing_waits_for_other_commands() {
    let slow = json!({
        "path_with_namespace": "acme/slow",
        "archived": false,
        "ssh_url_to_repo": "ssh://git@example.invalid/acme/slow.git",
        "http_url_to_repo": "https://example.invalid/acme/slow.git",
    });
    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/platform/api"), slow]);
    sandbox.slow_ssh();
    let mut sync = sandbox.start_cloning();

    let run = sandbox.gitctl(&["doctor", "--fix"]);
    assert_eq!(run.code, 1);
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("another gitctl command is changing"),
        "{}",
        run.stderr
    );
    let run = doctor(&sandbox, &[]);
    assert_eq!(run.outcome("platform/gateway"), "fixable");
    assert!(sandbox.path("root/platform/gateway").exists());
    sync.wait().unwrap();
}

/// DOCTOR-017
#[test]
fn a_folder_that_cannot_be_moved_is_an_error() {
    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/platform/api"), project("acme/new")]);
    sandbox.clone_project("acme/old", "old");
    rename(&sandbox, "acme/old", "acme/new");
    let fix = || doctor(&sandbox, &["--fix"]);
    let Some(run) = while_denied(Denied::Write, &sandbox.path("root/platform"), fix) else {
        return;
    };
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("old"), "fixed");
    assert_eq!(run.outcome("platform/gateway"), "error:move");
    let message = run.message("platform/gateway");
    assert!(
        message.starts_with("cannot move it to platform/api: "),
        "{message}"
    );
    assert_eq!(
        origin(&sandbox, "platform/gateway"),
        "git@gitlab.com:acme/platform/gateway.git"
    );
}

/// DOCTOR-018
#[test]
fn repos_that_are_left_out_are_not_shown_or_changed() {
    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/platform/api"), project("acme/web")]);
    sandbox.clone_project("acme/web", "web");
    for args in [["--exclude", "platform/gateway"], ["--include", "web"]] {
        let run = doctor(&sandbox, &["--fix", args[0], args[1]]);
        assert_eq!(run.repos(), ["web"]);
    }
    sandbox.configure("exclude = [\"platform/gateway\"]");
    assert_eq!(doctor(&sandbox, &["--fix"]).repos(), ["web"]);
    assert!(sandbox.path("root/platform/gateway").exists());
}

/// DOCTOR-019
#[test]
fn linked_worktrees_work_after_the_move() {
    let sandbox = with_renamed();
    let repo = sandbox.path("root/platform/gateway");
    let (one, two) = (sandbox.path("features/one"), sandbox.path("features/two"));
    add_worktree(&sandbox, &repo, &one, "one");
    add_worktree(&sandbox, &repo, &two, "two");
    add_worktree(&sandbox, &repo, &repo.join("inner"), "inner");
    sandbox.git(&repo, &["worktree", "lock", two.to_str().unwrap()]);

    let message = doctor(&sandbox, &[]).message("platform/gateway");
    assert_eq!(
        message,
        "would move to platform/api, reconnect 3 worktrees and update origin"
    );
    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(
        run.message("platform/gateway"),
        "moved to platform/api, reconnected 3 worktrees, updated origin"
    );
    let new = sandbox.path("root/platform/api");
    assert_works(&sandbox, &one, "one");
    assert_works(&sandbox, &two, "two");
    assert_works(&sandbox, &new.join("inner"), "inner");
    let list = sandbox.git(&new, &["worktree", "list", "--porcelain"]);
    assert!(!list.contains("prunable"), "{list}");
}

/// DOCTOR-020
#[test]
fn a_folder_left_empty_by_the_move_is_removed() {
    for (file, left) in [
        (None, &[".gitctl", "infra"][..]),
        (Some("notes"), &[".gitctl", "a", "infra"]),
    ] {
        let sandbox = Sandbox::with_projects(&[project("acme/infra/api")]);
        sandbox.clone_project("acme/a/b/api", "a/b/api");
        rename(&sandbox, "acme/a/b/api", "acme/infra/api");
        if let Some(file) = file {
            fs::write(sandbox.path("root/a").join(file), "").unwrap();
        }
        let run = doctor(&sandbox, &["--fix"]);
        assert_eq!(run.outcome("a/b/api"), "fixed");
        assert_eq!(entries(&sandbox.root()), left);
        assert!(!sandbox.path("root/a/b").exists());
    }
}

/// DOCTOR-021
#[test]
fn a_whole_host_is_checked_and_repaired_too() {
    let sandbox = Sandbox::with_whole_host(&[company_project("infra/api", "group")]);
    let remote = sandbox.remote("infra/api", "main");
    let repo = sandbox.clone(&remote, "platform/api");
    let url = "git@gitlab.acme.dev:platform/api.git";
    sandbox.git(&repo, &["remote", "set-url", "origin", url]);
    sandbox.answers("platform/api", &company_project("infra/api", "group"));
    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.code, 0);
    let checks = checks(&run);
    assert_eq!(checks[1].2, "gitlab.acme.dev");
    assert_eq!(checks[3].2, "1 repo");
    assert_eq!(run.outcome("platform/api"), "fixed");
    assert_eq!(
        origin(&sandbox, "infra/api"),
        "git@gitlab.acme.dev:infra/api.git"
    );
}

/// DOCTOR-022
#[test]
fn a_repo_at_the_path_of_another_one_is_moved_to_its_own() {
    let sandbox = Sandbox::with_projects(&[project("acme/api"), project("acme/web")]);
    sandbox.clone_project("acme/web", "api");
    sandbox.remote("acme/api", "main");
    let run = doctor(&sandbox, &["--fix"]);
    assert_eq!(run.outcome("api"), "fixed");
    assert_eq!(run.message("api"), "moved to web");
    assert_eq!(origin(&sandbox, "web"), "git@gitlab.com:acme/web.git");
    let run = sandbox.sync(&[]);
    assert_eq!(run.outcome("api"), "cloned");
    assert_eq!(run.outcome("web"), "up-to-date");
    assert_eq!(run.warnings(), []);
}

/// DOCTOR-023
#[test]
fn an_archived_repo_is_ok_once_it_is_named() {
    let sandbox = Sandbox::with_projects(&[archived("acme/tool")]);
    sandbox.clone_project("acme/tool", "tool");
    sandbox.configure("include = [\"**\"]");
    assert_eq!(doctor(&sandbox, &[]).outcome("tool"), "needs-attention");
    sandbox.configure("include = [\"**\", \"tool\"]");
    assert_eq!(doctor(&sandbox, &[]).outcome("tool"), "ok");
}

/// DOCTOR-024
#[test]
fn text_has_the_checks_then_the_repos() {
    let sandbox = with_renamed();
    sandbox.lists(&[project("acme/platform/api"), project("acme/web")]);
    sandbox.clone_project("acme/web", "web");
    let run = sandbox.gitctl(&["doctor"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let (git, rest) = run.stdout.split_once('\n').unwrap();
    assert!(git.starts_with("git           ok   "), "{git}");
    let repos = "platform/gateway   fixable   would move to platform/api and update origin, warning: renamed to platform/api on the host\n";
    let summary = "2 repos: 1 ok, 1 fixable (1 with warnings)\n";
    assert_eq!(
        rest,
        format!(
            "config        ok   gitlab.com/acme\n\
             cli           ok   glab 1.80.0\n\
             host-access   ok   2 repos\n\
             git-access    ok   over SSH\n\
             \n\
             {repos}web                ok\n{summary}"
        )
    );
    let run = sandbox.gitctl(&["-q", "doctor"]);
    assert_eq!(run.stdout, format!("{repos}{summary}"));
}
