//! Tests for `gitctl exec`. Each test names the acceptance criterion it checks
//! in its doc comment.

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions also fail the test on a broken setup"
)]

#[expect(dead_code, reason = "the tests of init and sync need the rest")]
mod common;
#[expect(dead_code, reason = "only the tests of sync need all of it")]
mod sandbox;

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use common::CONFIG;
use sandbox::{Run, Sandbox};
use serde_json::{Value, json};

/// Runs `gitctl <options> -- <command>`. The options have `exec` in them.
fn exec(sandbox: &Sandbox, options: &[&str], command: &[&str]) -> Run {
    let mut all = options.to_vec();
    all.push("--");
    all.extend(command);
    sandbox.gitctl(&all)
}

/// Runs a shell script in every repo and prints JSON. The shell is the one of git,
/// which Windows has too.
fn script(sandbox: &Sandbox, options: &[&str], script: &str) -> Run {
    let mut all = vec!["-o", "json", "exec"];
    all.extend(options);
    let alias = format!("alias.x=!{script}");
    exec(sandbox, &all, &["git", "-c", &alias, "x"])
}

/// The JSON of `repo`.
fn entry(run: &Run, repo: &str) -> Value {
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    document["repos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["repo"] == repo)
        .unwrap()
        .clone()
}

/// EXEC-001
#[test]
fn the_command_runs_once_in_each_repo() {
    let sandbox = Sandbox::new();
    let repos = ["api", "platform/web", "tools"].map(|path| sandbox.repo(path));
    let run = script(&sandbox, &[], "echo ran >> marker");
    assert_eq!(run.repos(), ["api", "platform/web", "tools"]);
    for repo in repos {
        let marker = fs::read_to_string(repo.join("marker")).unwrap();
        assert_eq!(marker, "ran\n", "{}", repo.display());
    }
    assert!(!sandbox.path("root/marker").exists());
}

/// EXEC-002
#[test]
fn it_covers_the_root_or_the_folder_and_can_be_narrowed() {
    let sandbox = Sandbox::with_config(&format!("{CONFIG}exclude = [\"old\"]\n"));
    for path in ["old", "platform/api", "platform/web", "tools"] {
        sandbox.repo(path);
    }
    let args = ["-o", "json", "exec", "--", "git", "--version"];
    let inside = sandbox.gitctl_in(&sandbox.path("root/platform/api"), &args);
    assert_eq!(inside.repos(), ["platform/api", "platform/web", "tools"]);
    let selected = script(
        &sandbox,
        &["--include", "platform/*", "--exclude", "*/web"],
        "true",
    );
    assert_eq!(selected.repos(), ["platform/api"]);
    assert_eq!(sandbox.glab_calls(), "");

    let outside = Sandbox::new();
    outside.repo("platform/api");
    outside.repo("tools");
    let below = outside.gitctl_in(&outside.path("root/platform"), &args);
    assert_eq!(below.repos(), ["api"]);
}

/// EXEC-003, EXEC-004
#[test]
fn arguments_reach_the_command_unchanged() {
    let sandbox = Sandbox::new();
    sandbox.repo("api");
    let args = [
        "a  b",
        "\"q\"",
        "'s'",
        "*",
        "$HOME",
        "",
        "-q",
        "--include",
        "x",
        "-o",
        "text",
        "--",
    ];
    // Without a command to run, git rev-parse prints its arguments.
    let mut command = vec!["git", "rev-parse", "--sq-quote"];
    command.extend(args);
    let run = exec(&sandbox, &["-o", "json", "exec"], &command);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let expected = sandbox.git(&sandbox.path("root/api"), &command[1..]);
    assert_eq!(
        entry(&run, "api")["stdout"].as_str().unwrap().trim(),
        expected
    );
    assert!(expected.contains("'$HOME'"), "{expected}");
}

/// EXEC-005
#[test]
fn a_command_that_fails_in_one_repo_fails_the_run() {
    let sandbox = Sandbox::new();
    sandbox.repo("api");
    fs::write(sandbox.repo("web").join("bad"), "").unwrap();
    let run = script(&sandbox, &[], "test ! -e bad || exit 3");
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("api"), "ok");
    assert_eq!(entry(&run, "api")["exit_code"], 0);
    assert_eq!(run.outcome("web"), "failed");
    assert_eq!(run.message("web"), "exit code 3");
    assert_eq!(entry(&run, "web")["exit_code"], 3);

    assert_eq!(script(&sandbox, &["--exclude", "web"], "true").code, 0);
}

/// EXEC-005
#[cfg(unix)]
#[test]
fn a_command_ended_by_a_signal_has_failed() {
    let sandbox = Sandbox::new();
    sandbox.repo("api");
    let run = exec(
        &sandbox,
        &["-o", "json", "exec"],
        &["sh", "-c", "kill -KILL $$"],
    );
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("api"), "failed");
    assert_eq!(run.message("api"), "signal 9");
    assert_eq!(entry(&run, "api")["exit_code"], Value::Null);
}

/// EXEC-006
#[test]
fn a_program_that_does_not_exist_cannot_be_started() {
    let sandbox = Sandbox::new();
    sandbox.repo("api");
    let run = exec(&sandbox, &["-o", "json", "exec"], &["no-such-program"]);
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("api"), "error:start");
    assert!(
        run.message("api")
            .starts_with("cannot start no-such-program: "),
        "{}",
        run.message("api")
    );
}

/// EXEC-007
#[test]
fn a_command_that_takes_too_long_is_stopped_with_all_it_started() {
    let sandbox = Sandbox::new();
    let slow = sandbox.repo("slow");
    fs::write(slow.join("slow"), "").unwrap();
    sandbox.repo("fast");
    let start = Instant::now();
    let run = script(
        &sandbox,
        &["--timeout", "4s"],
        "echo begun; test ! -e slow || (sleep 10; echo > still-ran)",
    );
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(run.code, 1);
    assert_eq!(run.outcome("fast"), "ok");
    assert_eq!(run.outcome("slow"), "error:timeout");
    assert!(
        run.message("slow")
            .starts_with("stopped after 4s: allow more with --timeout"),
        "{}",
        run.message("slow")
    );
    assert_eq!(entry(&run, "slow")["exit_code"], Value::Null);
    assert_eq!(entry(&run, "slow")["stdout"], "begun\n");
    thread::sleep(Duration::from_secs(12).saturating_sub(start.elapsed()));
    assert!(!slow.join("still-ran").exists());
}

/// EXEC-008
#[test]
fn the_command_gets_no_input_and_cannot_prompt() {
    let sandbox = Sandbox::new();
    sandbox.repo("api");
    let run = script(
        &sandbox,
        &["--timeout", "20s"],
        "cat; echo $GIT_TERMINAL_PROMPT $SSH_ASKPASS_REQUIRE",
    );
    assert_eq!(run.outcome("api"), "ok");
    assert_eq!(entry(&run, "api")["stdout"], "0 never\n");
}

/// EXEC-009
#[test]
fn the_output_of_each_repo_is_whole_and_below_its_line() {
    let sandbox = Sandbox::new();
    for path in ["c", "a", "b"] {
        fs::write(sandbox.repo(path).join("name"), path).unwrap();
    }
    let alias = "alias.x=!cat name; echo 1; echo 2 >&2; sleep 1; echo 3";
    let run = exec(&sandbox, &["exec"], &["git", "-c", alias, "x"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "a   ok\na1\n3\n2\n\nb   ok\nb1\n3\n2\n\nc   ok\nc1\n3\n2\n\n3 repos: 3 ok\n"
    );
}

/// EXEC-010
#[test]
fn quiet_leaves_out_the_repos_where_nothing_was_printed() {
    let sandbox = Sandbox::new();
    let api = sandbox.repo("api");
    sandbox.commit(&api, "code", "old_name\n");
    sandbox.commit(&sandbox.repo("web"), "code", "new_name\n");
    let run = exec(&sandbox, &["exec", "-q"], &["git", "grep", "old_name"]);
    assert_eq!(run.code, 1);
    assert_eq!(
        run.stdout,
        "api   ok\ncode:old_name\n\n2 repos: 1 ok, 1 failed\n"
    );
    let run = exec(&sandbox, &["exec", "-q"], &["no-such-program"]);
    assert!(run.stdout.contains("web   error:start"), "{}", run.stdout);
}

/// EXEC-011
#[test]
fn json_has_the_output_even_if_it_is_not_text() {
    let sandbox = Sandbox::new();
    sandbox.repo("api");
    let run = script(&sandbox, &[], r"printf '\377out'; printf err >&2; exit 2");
    assert_eq!(
        entry(&run, "api"),
        json!({
            "repo": "api",
            "outcome": "failed",
            "message": "exit code 2",
            "warnings": [],
            "exit_code": 2,
            "stdout": "\u{fffd}out",
            "stderr": "err",
        })
    );
}

/// EXEC-012
#[cfg(unix)]
#[test]
fn a_relative_program_is_the_one_of_each_repo() {
    use std::os::unix::fs::PermissionsExt;

    let sandbox = Sandbox::new();
    for path in ["api", "web"] {
        let tool = sandbox.repo(path).join("tool");
        fs::write(&tool, format!("#!/bin/sh\necho {path}\n")).unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    }
    sandbox.repo("none");
    let run = exec(&sandbox, &["-o", "json", "exec"], &["./tool"]);
    assert_eq!(entry(&run, "api")["stdout"], "api\n");
    assert_eq!(entry(&run, "web")["stdout"], "web\n");
    assert_eq!(run.outcome("none"), "error:start");
}

/// EXEC-013
#[test]
fn without_a_command_after_two_dashes_nothing_runs() {
    let sandbox = Sandbox::new();
    let api = sandbox.repo("api");
    for args in [
        &["exec"][..],
        &["exec", "--"],
        &["exec", "git", "init", "made"],
        &["exec", "git", "init", "made", "--include", "x"],
        &["exec", "git", "--", "init", "made"],
    ] {
        let run = sandbox.gitctl(args);
        assert_eq!(run.code, 1, "{args:?}");
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(run.stderr.contains("-- <COMMAND>"), "{}", run.stderr);
        assert!(!api.join("made").exists(), "{args:?}");
        let has_tip = run.stderr.contains("put `--` before the command");
        assert_eq!(has_tip, !args.contains(&"--"), "{}", run.stderr);
    }
}

/// EXEC-014
#[test]
fn the_config_has_defaults_of_its_own_for_exec() {
    let config =
        format!("{CONFIG}[sync]\njobs = 1\ntimeout = \"1s\"\n[exec]\njobs = 1\ntimeout = \"6s\"\n");
    let sandbox = Sandbox::with_config(&config);
    sandbox.repo("a");
    sandbox.repo("b");
    // Fails if it runs in both repos at the same time.
    let alone = "mkdir ../busy && sleep 2 && rmdir ../busy";
    let run = script(&sandbox, &[], alone);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let run = script(&sandbox, &["-j", "2"], alone);
    assert_eq!(run.code, 1, "{}", run.stdout);

    assert_eq!(
        script(&sandbox, &["--include", "a"], "sleep 9").outcome("a"),
        "error:timeout"
    );
    let run = script(&sandbox, &["--include", "a", "--timeout", "30s"], "sleep 7");
    assert_eq!(run.outcome("a"), "ok");
    let path = sandbox.path("root/.gitctl/config.toml");
    assert_eq!(fs::read_to_string(path).unwrap(), config);
}

/// EXEC-007
#[cfg(unix)]
#[test]
fn an_interrupted_exec_stops_the_command_too() {
    let sandbox = Sandbox::new();
    let api = sandbox.repo("api");
    let command = [
        "exec",
        "--",
        "sh",
        "-c",
        "echo > begun; sleep 3; echo > ran",
    ];
    let mut child = sandbox
        .gitctl_command(&sandbox.root(), &command)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !api.join("begun").exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "did not start");
        thread::sleep(Duration::from_millis(10));
    }
    let status = std::process::Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(child.wait().unwrap().code(), Some(1));
    thread::sleep(Duration::from_secs(4));
    assert!(!api.join("ran").exists());
}
