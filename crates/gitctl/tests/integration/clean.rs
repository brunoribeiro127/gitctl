//! Tests for `gitctl clean`. Each test names the acceptance criterion it checks in its
//! doc comment.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

#[cfg(unix)]
use crate::sandbox::unfinished_clones;
use crate::sandbox::{
    Denied, Remote, Run, Sandbox, archived, entries, project, project_at, while_denied,
};

const AGAIN: &str = "he next sync clones it again, add it to exclude to prevent that";

/// Runs `gitctl -o json clean --yes` with more arguments.
fn clean(sandbox: &Sandbox, args: &[&str]) -> Run {
    let mut all = vec!["-o", "json", "clean", "--yes"];
    all.extend(args);
    sandbox.gitctl(&all)
}

/// A root with a clone of each of these projects of the group, which are all listed.
fn with_clones(names: &[&str]) -> (Sandbox, Vec<Remote>) {
    let projects: Vec<_> = names
        .iter()
        .map(|name| project(&format!("acme/{name}")))
        .collect();
    let sandbox = Sandbox::with_projects(&projects);
    let remotes = names
        .iter()
        .map(|name| sandbox.clone_project(&format!("acme/{name}"), name))
        .collect();
    (sandbox, remotes)
}

fn clone_path(sandbox: &Sandbox, repo: &str) -> PathBuf {
    sandbox.root().join(repo)
}

fn stash(sandbox: &Sandbox, repo: &str) {
    let repo = clone_path(sandbox, repo);
    fs::write(repo.join("README"), "stashed\n").unwrap();
    sandbox.git(&repo, &["stash", "--quiet"]);
}

/// Deletes the repo of a project from the host.
fn delete_on_host(sandbox: &Sandbox, path: &str) {
    fs::remove_dir_all(sandbox.path(&format!("remotes/{path}.git"))).unwrap();
}

#[track_caller]
fn assert_result(run: &Run, repo: &str, outcome: &str, message: &str) {
    let found = &run.outcomes()[repo];
    assert_eq!(found.0, outcome, "{repo}: {}", found.1);
    assert!(found.1.contains(message), "{repo}: {}", found.1);
}

/// Checks that clean did not start, for a reason that has `reason`, and removed nothing.
#[track_caller]
fn assert_refused(sandbox: &Sandbox, args: &[&str], reason: &str) {
    let before = entries(&sandbox.root());
    let mut all = vec!["clean"];
    all.extend(args);
    let run = sandbox.gitctl(&all);
    assert_eq!(run.code, 1, "{args:?}: {}", run.stderr);
    assert_eq!(run.stdout, "", "{args:?}");
    assert!(run.stderr.contains(reason), "{args:?}: {}", run.stderr);
    assert_eq!(entries(&sandbox.root()), before, "{args:?}");
}

/// CLEAN-001
#[test]
fn a_clone_with_everything_on_the_host_is_removed() {
    let (sandbox, _) = with_clones(&["api", "web"]);
    let run = clean(&sandbox, &["api"]);
    assert_eq!(run.repos(), ["api"]);
    assert_result(&run, "api", "removed", AGAIN);
    assert_eq!(entries(&sandbox.root()), [".gitctl", "web"]);
    assert_eq!(sandbox.sync(&["--no-clone"]).outcome("web"), "up-to-date");
}

/// CLEAN-001
#[test]
fn commits_that_reached_the_host_in_another_way_are_not_local_work() {
    let (sandbox, remotes) = with_clones(&["api"]);
    let api = clone_path(&sandbox, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "wip"]);
    sandbox.commit(&api, "wip.txt", "wip\n");
    sandbox.git(&api, &["push", "--quiet", "origin", "wip"]);
    // Someone else merges the branch and deletes it. The clone has not fetched that.
    let pusher = &remotes[0].pusher;
    sandbox.git(pusher, &["fetch", "--quiet", "origin"]);
    let merge = ["merge", "--quiet", "--no-ff", "-m", "merge", "origin/wip"];
    sandbox.git(pusher, &merge);
    sandbox.git(pusher, &["push", "--quiet", "origin", "main", ":wip"]);

    let refs = || sandbox.git(&api, &["for-each-ref"]);
    let before = refs();
    let run = clean(&sandbox, &["--dry-run", "api"]);
    assert_eq!(run.outcome("api"), "would-remove", "{}", run.message("api"));
    assert_eq!(refs(), before);
    assert_eq!(clean(&sandbox, &["api"]).outcome("api"), "removed");
}

/// A root with clones that each have local work, and what clean says about each.
fn with_local_work() -> (Sandbox, Vec<(&'static str, &'static str)>) {
    let expected = vec![
        ("detached", "1 commit on no branch that is not on the host"),
        ("edited", "1 edited"),
        ("hidden", "2 edited but hidden from git status"),
        ("merging", "merge in progress, 1 edited"),
        ("nested", "1 untracked, other repos inside: vendor/lib"),
        (
            "no-origin",
            "1 commit on main that is not on the host, no remote named origin",
        ),
        (
            "several",
            "1 edited, 1 untracked, 1 stash, 2 commits on wip that are not on the host",
        ),
        ("stashed", "1 stash"),
        ("submodule", "other repos inside: lib"),
        ("tagged", "1 commit on tag v1 that is not on the host"),
        ("untracked", "1 untracked"),
    ];
    let names: Vec<_> = expected
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| *name != "no-origin")
        .collect();
    let (sandbox, remotes) = with_clones(&names);
    let path = |repo: &str| clone_path(&sandbox, repo);
    let git = |repo: &str, args: &[&str]| sandbox.git(&path(repo), args);

    git("detached", &["checkout", "--quiet", "--detach"]);
    sandbox.commit(&path("detached"), "local.txt", "mine\n");
    fs::write(path("edited").join("README"), "mine\n").unwrap();
    git("hidden", &["update-index", "--skip-worktree", "README"]);
    git("hidden", &["update-index", "--assume-unchanged", "other"]);
    for file in ["README", "other"] {
        fs::write(path("hidden").join(file), "mine\n").unwrap();
    }
    let merging = names.iter().position(|name| *name == "merging").unwrap();
    sandbox.push(&remotes[merging], "README", "second\n");
    git("merging", &["fetch", "--quiet"]);
    let merge = ["merge", "--quiet", "--no-ff", "--no-commit", "origin/main"];
    git("merging", &merge);
    sandbox.repo("nested/vendor/lib");
    let no_origin = sandbox.repo("no-origin");
    sandbox.commit(&no_origin, "local.txt", "mine\n");
    sandbox.git(&no_origin, &["branch", "-M", "main"]);
    stash(&sandbox, "several");
    git("several", &["switch", "--quiet", "-c", "wip"]);
    sandbox.commit(&path("several"), "one.txt", "mine\n");
    sandbox.commit(&path("several"), "two.txt", "mine\n");
    fs::write(path("several").join("README"), "mine\n").unwrap();
    fs::write(path("several").join("new.txt"), "mine\n").unwrap();
    stash(&sandbox, "stashed");
    let lib = sandbox.remote("lib", "main").path;
    let allow = "protocol.file.allow=always";
    let lib = lib.to_str().unwrap();
    let add = ["-c", allow, "submodule", "--quiet", "add", lib, "lib"];
    git("submodule", &add);
    git("submodule", &["commit", "--quiet", "-m", "add lib"]);
    git("submodule", &["push", "--quiet", "origin", "main"]);
    sandbox.commit(&path("tagged"), "local.txt", "mine\n");
    git("tagged", &["tag", "-a", "v1", "-m", "v1"]);
    git("tagged", &["reset", "--quiet", "--hard", "origin/main"]);
    fs::write(path("untracked").join("new.txt"), "mine\n").unwrap();
    (sandbox, expected)
}

/// CLEAN-002, CLEAN-014
#[test]
fn local_work_keeps_the_clone() {
    let (sandbox, expected) = with_local_work();
    let names: Vec<_> = expected.iter().map(|(name, _)| *name).collect();
    // Without --yes, as there is nothing to ask.
    let mut args = vec!["-o", "json", "clean"];
    args.extend(&names);
    let run = sandbox.gitctl(&args);
    assert_eq!(run.repos(), names);
    assert!(!run.stderr.contains("--yes"), "{}", run.stderr);
    for (repo, message) in expected {
        assert_result(&run, repo, "skipped:local-work", "");
        let found = run.message(repo);
        assert!(found.starts_with(message), "{repo}: {found}");
        // Only the host knows of squashed branches.
        assert_eq!(found.contains("gitctl prune"), repo == "several", "{found}");
        assert!(clone_path(&sandbox, repo).join(".git").is_dir());
    }
}

/// CLEAN-002
#[test]
fn a_submodule_whose_folder_is_gone_still_keeps_the_clone() {
    let (sandbox, _) = with_clones(&["api"]);
    // git keeps its commits here.
    let modules = clone_path(&sandbox, "api").join(".git/modules/lib");
    fs::create_dir_all(modules).unwrap();
    let run = clean(&sandbox, &["api"]);
    let message = "other repos inside: .git/modules";
    assert_result(&run, "api", "skipped:local-work", message);
}

/// CLEAN-002
#[test]
fn files_hidden_from_git_status_without_edits_do_not_keep_the_clone() {
    let (sandbox, _) = with_clones(&["api"]);
    let api = clone_path(&sandbox, "api");
    // The line endings differ on disk, but not for git.
    sandbox.git(&api, &["config", "core.autocrlf", "true"]);
    fs::write(api.join("README"), "first\r\n").unwrap();
    // As in a sparse checkout.
    fs::remove_file(api.join("other")).unwrap();
    let hide = ["update-index", "--skip-worktree", "README", "other"];
    sandbox.git(&api, &hide);
    let run = clean(&sandbox, &["api"]);
    assert_eq!(run.outcome("api"), "removed", "{}", run.message("api"));
}

/// CLEAN-002
#[test]
fn a_folder_in_place_of_a_file_hidden_from_git_status_keeps_the_clone() {
    let (sandbox, _) = with_clones(&["api"]);
    let api = clone_path(&sandbox, "api");
    sandbox.git(&api, &["update-index", "--skip-worktree", "README"]);
    fs::remove_file(api.join("README")).unwrap();
    fs::create_dir(api.join("README")).unwrap();
    let run = clean(&sandbox, &["api"]);
    let message = "1 edited but hidden from git status";
    assert_result(&run, "api", "skipped:local-work", message);
}

/// CLEAN-003
#[test]
fn a_branch_that_was_deleted_on_the_host_without_a_merge_is_local_work() {
    let (sandbox, remotes) = with_clones(&["api"]);
    let api = clone_path(&sandbox, "api");
    sandbox.git(&api, &["switch", "--quiet", "-c", "wip"]);
    sandbox.commit(&api, "wip.txt", "wip\n");
    sandbox.git(&api, &["push", "--quiet", "origin", "wip"]);
    sandbox.git(&remotes[0].path, &["branch", "-D", "wip"]);
    let run = clean(&sandbox, &["api"]);
    let message = "1 commit on wip that is not on the host";
    assert_result(&run, "api", "skipped:local-work", message);
}

/// CLEAN-004
#[test]
fn a_clone_whose_repo_is_gone_is_removed_unless_it_has_local_work() {
    let sandbox = Sandbox::with_projects(&[]);
    for name in ["clean", "stashed"] {
        sandbox.clone_project(&format!("acme/{name}"), name);
        delete_on_host(&sandbox, &format!("acme/{name}"));
    }
    stash(&sandbox, "stashed");
    let run = clean(&sandbox, &["clean", "stashed"]);
    let gone = "gone from the host, this may be the last copy";
    assert_result(&run, "clean", "removed", gone);
    assert_eq!(run.message("clean"), gone);
    assert_result(&run, "stashed", "skipped:local-work", gone);
    assert_result(&run, "stashed", "skipped:local-work", "1 stash");
}

/// A root with clones of repos that git cannot read: one that the group still lists, and
/// one from another host.
fn without_answer() -> Sandbox {
    let sandbox = Sandbox::with_projects(&[project("acme/api")]);
    sandbox.serve("git.example.com");
    sandbox.clone_project("acme/api", "api");
    sandbox.remote("x/tool", "main");
    let url = "https://git.example.com/x/tool";
    sandbox.git(&sandbox.root(), &["clone", "--quiet", url, "tool"]);
    delete_on_host(&sandbox, "acme/api");
    delete_on_host(&sandbox, "x/tool");
    sandbox
}

/// CLEAN-005
#[test]
fn a_clone_is_kept_if_the_host_gives_no_answer() {
    let sandbox = without_answer();
    let run = clean(&sandbox, &["api", "tool"]);
    assert_eq!(run.repos(), ["api", "tool"]);
    for repo in ["api", "tool"] {
        assert_result(&run, repo, "skipped:not-checked", "origin gave no answer: ");
        let advice = "Check your access, or name it with --force if it was deleted";
        assert_result(&run, repo, "skipped:not-checked", advice);
    }
}

/// CLEAN-005
#[test]
fn a_group_that_cannot_be_listed_does_not_stop_named_clones() {
    let (sandbox, _) = with_clones(&["api"]);
    sandbox.glab("failure", "glab: Bad Gateway (HTTP 502)");
    let run = clean(&sandbox, &["api"]);
    assert_eq!(run.outcome("api"), "removed", "{}", run.message("api"));
}

/// CLEAN-006
#[test]
fn force_removes_local_work_and_says_what_it_was() {
    let (sandbox, expected) = with_local_work();
    let mut args = vec!["--force"];
    args.extend(expected.iter().map(|(name, _)| *name));
    let run = clean(&sandbox, &args);
    assert_eq!(run.code, 0, "{}", run.stdout);
    for (repo, message) in expected {
        assert_result(&run, repo, "removed", message);
    }
    assert_eq!(entries(&sandbox.root()), [".gitctl"]);

    let sandbox = without_answer();
    let run = clean(&sandbox, &["-f", "api", "tool"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    for repo in ["api", "tool"] {
        assert_result(&run, repo, "removed", "origin gave no answer: ");
    }
}

/// CLEAN-006, CLEAN-013
#[cfg(unix)]
#[test]
fn force_lists_the_local_work_before_it_asks() {
    let (sandbox, _) = with_clones(&["api"]);
    stash(&sandbox, "api");
    let (code, shown) = sandbox.answer(&["clean", "--force", "api"], "n\n", || ());
    assert_eq!(code, 1);
    let (listed, _) = shown.split_once("Remove 1 repo from disk?").unwrap();
    assert!(listed.contains("1 stash"), "{shown}");
    assert!(clone_path(&sandbox, "api").exists());
}

/// CLEAN-007
#[test]
fn linked_worktrees_keep_the_clone_even_with_force() {
    let (sandbox, _) = with_clones(&["here", "missing"]);
    let worktree = |repo: &str| {
        let folder = sandbox.path(&format!("worktree-of-{repo}"));
        let path = folder.to_str().unwrap();
        let add = ["worktree", "add", "--quiet", "--detach", path];
        sandbox.git(&clone_path(&sandbox, repo), &add);
        folder
    };
    let here = worktree("here");
    fs::remove_dir_all(worktree("missing")).unwrap();
    for args in [&["here", "missing"][..], &["--force", "here", "missing"]] {
        let run = clean(&sandbox, args);
        assert_eq!(run.repos(), ["here", "missing"]);
        assert_result(&run, "here", "skipped:worktrees", "worktree-of-here");
        // A path as people write it, without the prefix of canonical ones on Windows.
        let message = run.message("here");
        let path = message.strip_prefix("linked worktrees: ").unwrap();
        let (path, _) = path.split_once(". ").unwrap();
        assert!(!path.starts_with(r"\\?\"), "{path}");
        assert_eq!(
            Path::new(path).canonicalize().unwrap(),
            here.canonicalize().unwrap()
        );
        let missing = "worktree-of-missing (missing)";
        assert_result(&run, "missing", "skipped:worktrees", missing);
        assert_result(&run, "missing", "skipped:worktrees", "git worktree prune");
    }
}

/// CLEAN-007
#[test]
fn a_clone_is_kept_if_its_worktrees_cannot_be_read() {
    let (sandbox, _) = with_clones(&["api"]);
    let list = clone_path(&sandbox, "api").join(".git/worktrees");
    fs::write(list, "").unwrap();
    let run = clean(&sandbox, &["--force", "api"]);
    assert_eq!(run.code, 1);
    let message = "cannot read its linked worktrees: ";
    assert_result(&run, "api", "error:git", message);
    assert!(clone_path(&sandbox, "api").exists());
}

/// Damages the clone at `repo` so that git does not see it as one.
fn damage(sandbox: &Sandbox, repo: &str) {
    fs::remove_file(clone_path(sandbox, repo).join(".git/HEAD")).unwrap();
}

/// CLEAN-008
#[test]
fn a_damaged_clone_is_only_removed_with_force() {
    let (sandbox, _) = with_clones(&["damaged", "linked", "web"]);
    let worktree = sandbox.path("worktree");
    let path = worktree.to_str().unwrap();
    let add = ["worktree", "add", "--quiet", "--detach", path];
    sandbox.git(&clone_path(&sandbox, "linked"), &add);
    damage(&sandbox, "damaged");
    damage(&sandbox, "linked");

    let run = clean(&sandbox, &["damaged", "web"]);
    assert_eq!(run.code, 1);
    let failed = "could not be checked for local work: ";
    assert_result(&run, "damaged", "error:git", failed);
    assert_result(&run, "damaged", "error:git", "Name it with --force");
    assert_eq!(run.outcome("web"), "removed");
    assert!(clone_path(&sandbox, "damaged").exists());

    let run = clean(&sandbox, &["--force", "damaged", "linked"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_result(&run, "damaged", "removed", failed);
    assert_result(&run, "linked", "skipped:worktrees", "worktree");
}

/// CLEAN-008
#[test]
fn a_damaged_clone_is_not_mistaken_for_the_repo_around_it() {
    let (sandbox, _) = with_clones(&["api"]);
    damage(&sandbox, "api");
    sandbox.git(sandbox.dir.path(), &["init", "--quiet"]);
    let run = clean(&sandbox, &["api"]);
    assert_result(&run, "api", "error:git", "its .git folder is damaged");
}

/// CLEAN-009
#[test]
fn ignored_files_are_listed_and_do_not_keep_the_clone() {
    let (sandbox, _) = with_clones(&["api"]);
    let api = clone_path(&sandbox, "api");
    fs::write(api.join(".git/info/exclude"), ".env\ntarget/\n").unwrap();
    fs::write(api.join(".env"), "KEY=1\n").unwrap();
    fs::create_dir(api.join("target")).unwrap();
    fs::write(api.join("target/out"), "").unwrap();
    let run = clean(&sandbox, &["api"]);
    assert_eq!(run.outcome("api"), "removed");
    let message = format!("ignored files: .env, target/. T{AGAIN}");
    assert_eq!(run.message("api"), message);
}

/// CLEAN-010
#[test]
fn names_have_to_be_clones_of_the_root() {
    let (sandbox, _) = with_clones(&["api"]);
    let api = clone_path(&sandbox, "api");
    let add = ["worktree", "add", "--quiet", "--detach", "../feature"];
    sandbox.git(&api, &add);
    sandbox.git(
        sandbox.dir.path(),
        &["clone", "--quiet", "root/api", "outside"],
    );

    assert_refused(&sandbox, &["--yes"], "<REPO|--unused>");
    for name in ["typo", "../outside", ".", ""] {
        let reason = format!("`{name}` is not a clone in ");
        assert_refused(&sandbox, &["--yes", "--force", "api", name], &reason);
    }
    let reason = "`feature` is a linked worktree, which `git worktree remove` removes";
    assert_refused(&sandbox, &["--yes", "--force", "feature"], reason);
    assert!(sandbox.path("outside/.git").exists());
}

/// CLEAN-011
#[test]
fn each_named_clone_is_removed_once_wherever_clean_runs() {
    let (sandbox, _) = with_clones(&["api", "platform/web", "platform/app"]);
    sandbox.configure("exclude = [\"platform/web\"]");
    let args = [
        "-o",
        "json",
        "clean",
        "--yes",
        "platform/web",
        "api",
        "api/",
    ];
    let run = sandbox.gitctl_in(&sandbox.path("root/platform"), &args);
    assert_eq!(run.repos(), ["api", "platform/web"]);
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(document["repos"].as_array().unwrap().len(), 2);
    assert_eq!(document["summary"]["outcomes"]["removed"], 2);
    assert_eq!(entries(&sandbox.path("root/platform")), ["app"]);
}

/// CLEAN-011
#[cfg(windows)]
#[test]
fn names_can_have_the_separators_of_windows() {
    let (sandbox, _) = with_clones(&["platform/web"]);
    let run = clean(&sandbox, &[r"platform\web\"]);
    assert_eq!(run.repos(), ["platform/web"]);
    assert_eq!(run.outcome("platform/web"), "removed");
}

/// CLEAN-012
#[test]
fn clean_only_works_in_a_root() {
    let sandbox = Sandbox::new();
    let remote = sandbox.remote("api", "main");
    sandbox.clone(&remote, "api");
    assert_refused(&sandbox, &["--yes", "api"], "not in a root");
    assert_refused(&sandbox, &["--yes", "--unused"], "not in a root");
    let run = sandbox.gitctl(&["-C", "missing", "clean", "--unused"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("is not a folder"), "{}", run.stderr);
}

/// CLEAN-010
#[test]
fn a_root_that_cannot_be_read_is_an_error() {
    let (sandbox, _) = with_clones(&["api"]);
    let refused = || assert_refused(&sandbox, &["--yes", "api"], "error: cannot read ");
    while_denied(Denied::Read, &sandbox.root(), refused);
    assert!(clone_path(&sandbox, "api").exists());
}

/// CLEAN-013
#[cfg(unix)]
#[test]
fn clean_asks_once_for_all() {
    let (sandbox, _) = with_clones(&["api", "web"]);
    for answer in ["n\n", "\n", "what\n"] {
        let (code, _) = sandbox.answer(&["clean", "api", "web"], answer, || ());
        assert_eq!(code, 1, "{answer:?}");
        assert_eq!(entries(&sandbox.root()), [".gitctl", "api", "web"]);
    }
    let (code, shown) = sandbox.answer(&["clean", "api", "web"], "y\n", || ());
    assert_eq!(code, 0, "{shown}");
    assert_eq!(shown.matches("[y/N]").count(), 1, "{shown}");
    assert!(shown.contains("Remove 2 repos from disk?"), "{shown}");
    assert_eq!(entries(&sandbox.root()), [".gitctl"]);
}

/// CLEAN-015
#[test]
fn without_a_terminal_clean_needs_yes() {
    let (sandbox, _) = with_clones(&["api"]);
    let reason = "removing repos needs --yes when not run in a terminal";
    assert_refused(&sandbox, &["api"], reason);
}

/// Every file below `folder` with its content.
fn files(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for name in entries(folder) {
        let path = folder.join(name);
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    found
}

/// CLEAN-016
#[test]
fn a_dry_run_changes_nothing() {
    let (sandbox, _) = with_clones(&["api"]);
    let before = files(&sandbox.root());
    let run = sandbox.gitctl(&["-q", "clean", "--dry-run", "api"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "api   would-remove\n1 repo: 1 would-remove\n");
    assert_eq!(files(&sandbox.root()), before);
}

/// A root with a clone of `acme/api`, where another repo takes long to clone.
fn with_slow_sync() -> Sandbox {
    let (sandbox, _) = with_clones(&["api"]);
    let slow = "ssh://git@example.invalid/acme/slow.git";
    sandbox.lists(&[project("acme/api"), project_at("acme/slow", slow)]);
    sandbox.slow_ssh();
    sandbox
}

/// CLEAN-016, CLEAN-017
#[test]
fn only_removing_needs_the_lock() {
    let sandbox = with_slow_sync();
    let mut sync = sandbox.start_cloning();
    let run = sandbox.gitctl(&["-o", "json", "clean", "--dry-run", "api"]);
    assert_eq!(run.repos(), ["api"]);
    assert_result(&run, "api", "would-remove", "");

    let reason = "another gitctl command is changing";
    assert_refused(&sandbox, &["--yes", "api"], reason);
    sync.wait().unwrap();
}

/// CLEAN-018, CLEAN-019
#[cfg(unix)]
#[test]
fn an_open_question_blocks_nothing_and_clones_are_checked_again() {
    let (sandbox, _) = with_clones(&["api", "web"]);
    let (code, shown) = sandbox.answer(&["clean", "api", "web"], "y\n", || {
        assert_eq!(sandbox.sync(&[]).repos(), ["api", "web"]);
        fs::write(clone_path(&sandbox, "api").join("new.txt"), "mine\n").unwrap();
    });
    assert_eq!(code, 0, "{shown}");
    let (_, result) = shown.split_once("[y/N]").unwrap();
    assert!(result.contains("skipped:local-work"), "{shown}");
    assert_eq!(entries(&sandbox.root()), [".gitctl", "api"]);
}

/// CLEAN-020
#[test]
fn a_clone_that_cannot_be_moved_aside_stays_whole() {
    let (sandbox, _) = with_clones(&["closed/api", "web"]);
    let before = files(&sandbox.path("root/closed/api/.git/refs"));
    let action = || clean(&sandbox, &["closed/api", "web"]);
    let Some(run) = while_denied(Denied::Write, &sandbox.path("root/closed"), action) else {
        return;
    };
    assert_eq!(run.code, 1);
    let message = "cannot remove it, so all of it is still there: ";
    assert_result(&run, "closed/api", "error:remove", message);
    assert_eq!(run.outcome("web"), "removed");
    assert_eq!(files(&sandbox.path("root/closed/api/.git/refs")), before);
}

/// CLEAN-020
// Only on Windows does an open file keep a folder from being moved.
#[cfg(windows)]
#[test]
fn a_clone_with_a_file_in_use_stays_whole() {
    use std::os::windows::fs::OpenOptionsExt;

    let (sandbox, _) = with_clones(&["api", "web"]);
    let git_folder = clone_path(&sandbox, "api").join(".git");
    let before = files(&git_folder.join("objects"));
    // As most programs open files: others can read and write it, but not delete it.
    let in_use = fs::OpenOptions::new()
        .read(true)
        .share_mode(1 | 2)
        .open(git_folder.join("description"))
        .unwrap();
    let run = clean(&sandbox, &["api", "web"]);
    assert_eq!(run.code, 1);
    let message = "cannot remove it, so all of it is still there: ";
    assert_result(&run, "api", "error:remove", message);
    assert_eq!(run.outcome("web"), "removed");
    assert_eq!(files(&git_folder.join("objects")), before);

    drop(in_use);
    assert_eq!(clean(&sandbox, &["api"]).outcome("api"), "removed");
}

/// CLEAN-020, CLEAN-021
// On Windows such a clone cannot be moved aside either, as the test before this one shows.
#[cfg(unix)]
#[test]
fn files_that_cannot_be_deleted_are_reported_until_they_can() {
    use std::os::unix::fs::PermissionsExt;

    let (sandbox, remotes) = with_clones(&["api", "app", "web"]);
    let set_mode = |folder: &Path, mode| {
        fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    };
    let closed = clone_path(&sandbox, "api").join("closed");
    fs::create_dir(&closed).unwrap();
    fs::write(closed.join("file"), "").unwrap();
    set_mode(&closed, 0o555);
    if fs::write(closed.join("probe"), "").is_ok() {
        return; // Nothing stops this user, who is probably root.
    }

    let run = clean(&sandbox, &["--force", "api", "app"]);
    let left = unfinished_clones(&sandbox.root());
    let [left] = &left[..] else {
        panic!("{left:?}");
    };
    assert_eq!(run.code, 1);
    assert_result(&run, "api", "error:remove", "cannot delete all its files: ");
    assert_result(&run, "api", "error:remove", left);
    assert_eq!(run.outcome("app"), "removed");
    assert!(!clone_path(&sandbox, "api").exists());

    sandbox.push(&remotes[2], "README", "second\n");
    let sync = sandbox.sync(&["--exclude", "ap*"]);
    assert_eq!(sync.code, 0, "{}", sync.stderr);
    assert_eq!(sync.outcome("web"), "updated");
    let clean = clean(&sandbox, &["web"]);
    assert_eq!(clean.outcome("web"), "removed");
    for run in [sync, clean] {
        assert!(
            run.stderr.contains("warning: cannot delete "),
            "{}",
            run.stderr
        );
        assert!(run.stderr.contains(left), "{}", run.stderr);
    }

    set_mode(&sandbox.root().join(left).join("closed"), 0o755);
    let run = sandbox.sync(&[]);
    assert!(!run.stderr.contains("warning"), "{}", run.stderr);
    assert_eq!(unfinished_clones(&sandbox.root()), Vec::<String>::new());
}

/// CLEAN-021
#[test]
fn what_a_stopped_clean_left_is_deleted_by_the_next_one() {
    let (sandbox, _) = with_clones(&["api", "platform/web"]);
    // As it is when clean stops right after it moved the clone aside.
    let left = sandbox.path("root/platform/.gitctl-clone-1-0");
    fs::rename(sandbox.path("root/platform/web"), &left).unwrap();
    let run = clean(&sandbox, &["api"]);
    assert_eq!(run.repos(), ["api"]);
    assert!(!left.exists());
}

/// CLEAN-022
#[test]
fn folders_left_empty_are_removed() {
    let (sandbox, _) = with_clones(&["a/b/api", "a/b/app", "c/web"]);
    fs::write(sandbox.path("root/c/notes.txt"), "mine\n").unwrap();
    assert_eq!(clean(&sandbox, &["a/b/api"]).code, 0);
    assert_eq!(entries(&sandbox.path("root/a/b")), ["app"]);
    assert_eq!(clean(&sandbox, &["a/b/app", "c/web"]).code, 0);
    assert_eq!(entries(&sandbox.root()), [".gitctl", "c"]);
    assert_eq!(entries(&sandbox.path("root/c")), ["notes.txt"]);
}

/// CLEAN-023
#[test]
fn the_message_says_which_repos_the_next_sync_clones_again() {
    let sandbox = Sandbox::with_projects(&[
        project("acme/api"),
        project("acme/excluded"),
        archived("acme/kept"),
        archived("acme/old"),
        project("acme/web"),
    ]);
    for name in ["api", "excluded", "kept", "old"] {
        sandbox.clone_project(&format!("acme/{name}"), name);
    }
    sandbox.clone_project("acme/web", "elsewhere");
    sandbox.configure("include = [\"*\", \"kept\"]\nexclude = [\"excluded\"]");
    let config = || fs::read(sandbox.path("root/.gitctl/config.toml")).unwrap();
    let before = config();

    let names = ["api", "elsewhere", "excluded", "kept", "old"];
    let run = clean(&sandbox, &names);
    assert_eq!(run.repos(), names);
    let again = |what: &str| {
        format!("the next sync clones it again, add {what} to exclude to prevent that")
    };
    assert_eq!(run.message("api"), again("it"));
    assert_eq!(run.message("kept"), again("it"));
    assert_eq!(run.message("elsewhere"), again("web"));
    assert_eq!(run.message("excluded"), "");
    assert_eq!(run.message("old"), "");
    assert_eq!(config(), before);

    let sync = sandbox.sync(&[]);
    assert_eq!(sync.repos(), ["api", "kept", "web"]);
}

/// CLEAN-024
#[test]
fn json_has_the_result_of_each_clone() {
    let (sandbox, _) = with_clones(&["api", "web"]);
    stash(&sandbox, "web");
    let run = clean(&sandbox, &["api", "web"]);
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    let expected = serde_json::json!({
        "version": 1,
        "repos": [
            { "repo": "api", "outcome": "removed", "message": format!("t{AGAIN}"), "warnings": [] },
            { "repo": "web", "outcome": "skipped:local-work", "message": "1 stash", "warnings": [] },
        ],
        "summary": { "repos": 2, "outcomes": { "removed": 1, "skipped:local-work": 1 } },
    });
    assert_eq!(document, expected);
}

/// CLEAN-024
#[cfg(unix)]
#[test]
fn json_is_one_document_after_a_question_too() {
    let (sandbox, _) = with_clones(&["api"]);
    // Only the question and what comes before it are in the terminal.
    let gitctl = env!("CARGO_BIN_EXE_gitctl");
    let script = format!("'{gitctl}' -o json clean api > ../result.json");
    let (code, shown) = sandbox.answer_to(&["sh", "-c", &script], "y\n", || ());
    assert_eq!(code, 0, "{shown}");
    let result = fs::read_to_string(sandbox.path("result.json")).unwrap();
    let document: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(document["repos"][0]["outcome"], "removed");
}

/// CLEAN-025
#[test]
fn unused_takes_only_archived_and_gone_clones() {
    let sandbox = Sandbox::with_projects(&[
        project("acme/api"),
        archived("acme/old-api"),
        project("acme/new"),
        project("acme/web"),
    ]);
    for (path, folder) in [
        ("acme/api", "api"),
        ("acme/billing", "billing"),
        ("acme/gone", "gone"),
        ("ana/notes", "notes"),
        ("acme/old", "old"),
        ("acme/old-api", "old-api"),
        ("acme/unknown", "unknown"),
        ("ana/web", "web"),
    ] {
        sandbox.clone_project(path, folder);
    }
    sandbox.repo("no-origin");
    delete_on_host(&sandbox, "acme/gone");
    sandbox.answers("acme/billing", &project("finance/billing"));
    sandbox.answers("acme/old", &project("acme/new"));
    for path in ["ana/notes", "ana/web"] {
        sandbox.answers(path, &project(path));
    }
    sandbox.glab("project-acme-unknown.failure", "glab: Oops (HTTP 502)");

    let run = clean(&sandbox, &["--unused"]);
    assert_eq!(run.repos(), ["gone", "old-api", "unknown"]);
    let gone = "gone from the host, this may be the last copy";
    assert_result(&run, "gone", "removed", gone);
    assert_eq!(run.message("old-api"), "archived");
    assert_eq!(run.outcome("old-api"), "removed");
    assert_result(&run, "unknown", "skipped:not-checked", "Oops (HTTP 502)");
    assert_eq!(
        entries(&sandbox.root()),
        [
            ".gitctl",
            "api",
            "billing",
            "no-origin",
            "notes",
            "old",
            "unknown",
            "web"
        ]
    );
}

/// CLEAN-026, CLEAN-029
#[test]
fn unused_leaves_out_what_the_config_keeps() {
    let sandbox = Sandbox::with_projects(&[archived("acme/kept"), archived("acme/old")]);
    for name in ["gone", "kept", "old"] {
        sandbox.clone_project(&format!("acme/{name}"), name);
    }
    delete_on_host(&sandbox, "acme/gone");
    sandbox.configure("include = [\"*\", \"kept\"]\nexclude = [\"gone\", \"old\"]");
    // Without --yes, as there is nothing to ask.
    let run = sandbox.gitctl(&["-o", "json", "clean", "--unused"]);
    assert_eq!(run.repos(), Vec::<String>::new());
    let message = "no repo is archived or gone from the host";
    assert!(run.stderr.contains(message), "{}", run.stderr);
    assert_eq!(entries(&sandbox.root()), [".gitctl", "gone", "kept", "old"]);
}

/// CLEAN-027
#[test]
fn unused_keeps_local_work_and_linked_worktrees() {
    let sandbox = Sandbox::with_projects(&[archived("acme/linked"), archived("acme/stashed")]);
    for name in ["linked", "stashed"] {
        sandbox.clone_project(&format!("acme/{name}"), name);
    }
    stash(&sandbox, "stashed");
    let add = ["worktree", "add", "--quiet", "--detach", "../../feature"];
    sandbox.git(&clone_path(&sandbox, "linked"), &add);
    let run = clean(&sandbox, &["--unused"]);
    assert_eq!(run.repos(), ["linked", "stashed"]);
    let linked = "archived, linked worktrees: ";
    assert_result(&run, "linked", "skipped:worktrees", linked);
    let stashed = "archived, 1 stash";
    assert_result(&run, "stashed", "skipped:local-work", stashed);
}

/// CLEAN-028
#[test]
fn unused_needs_the_host_and_goes_without_names_or_force() {
    let sandbox = Sandbox::with_projects(&[archived("acme/old")]);
    sandbox.clone_project("acme/old", "old");
    for other in ["--force", "old"] {
        let args = ["--yes", "--unused", other];
        assert_refused(&sandbox, &args, "cannot be used with");
    }
    sandbox.glab("failure", "glab: Bad Gateway (HTTP 502)");
    assert_refused(&sandbox, &["--yes", "--unused"], "Bad Gateway (HTTP 502)");
}
