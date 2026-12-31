//! Tests for `gitctl auth`. Each test names the acceptance criterion it checks in its
//! doc comment.

use std::fs;

use serde_json::{Value, json};

use crate::common::CONFIG;
use crate::sandbox::{Run, Sandbox, run};
use crate::terminal::Terminal;

const NOT_LOGGED_IN: &str = "glab: 401 Unauthorized (HTTP 401)";

/// The config of a root for GitHub.
const GITHUB: &str = "[source]\nprovider = \"github\"\nhost = \"github.com\"\ngroup = \"acme\"\n";

/// The config of a root for a host whose name does not tell its kind.
const OTHER_NAME: &str =
    "[source]\nprovider = \"gitlab\"\nhost = \"git.acme.dev\"\ngroup = \"acme\"\n";

fn status(sandbox: &Sandbox, args: &[&str]) -> Run {
    let mut all = vec!["auth", "status"];
    all.extend(args);
    sandbox.gitctl(&all)
}

/// Checks that `run` failed with `message` and that no CLI was started.
fn fails_early(sandbox: &Sandbox, run: &Run, message: &str) {
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    assert!(run.stderr.contains(message), "{}", run.stderr);
    assert_eq!(sandbox.glab_calls() + &sandbox.gh_calls(), "");
}

/// AUTH-001
#[test]
fn in_a_root_its_host_and_cli_are_used() {
    let sandbox = Sandbox::with_config(CONFIG);
    fs::create_dir(sandbox.path("root/below")).unwrap();
    for folder in ["root", "root/below"] {
        let run = sandbox.gitctl_in(&sandbox.path(folder), &["auth", "status"]);
        assert!(run.stdout.starts_with("gitlab.com "), "{}", run.stdout);
    }
    assert_eq!(sandbox.gh_calls(), "");

    let sandbox = Sandbox::with_config(GITHUB);
    let run = status(&sandbox, &[]);
    assert!(run.stdout.starts_with("github.com "), "{}", run.stdout);
    sandbox.gh("logged-out", "gh: Bad credentials (HTTP 401)");
    let (code, screen) = sandbox.answer(&["auth", "login"], "y", || {});
    assert_eq!(code, 0, "{screen}");
    let calls = sandbox.gh_calls();
    assert!(
        calls.contains("auth login --hostname github.com\n"),
        "{calls}"
    );
    assert_eq!(sandbox.glab_calls(), "");
}

/// AUTH-002
#[test]
fn a_named_host_is_used_with_the_cli_for_it() {
    for (config, args, is_gitlab) in [
        // The name tells, in and outside a root.
        (None, &["gitlab.acme.dev"][..], true),
        (Some(CONFIG), &["github.com"], false),
        // The root knows its own host.
        (Some(OTHER_NAME), &["git.acme.dev"], true),
        // The flag wins over both.
        (None, &["gitlab.acme.dev", "--provider", "github"], false),
        (
            Some(OTHER_NAME),
            &["git.acme.dev", "--provider", "github"],
            false,
        ),
    ] {
        let sandbox = config.map_or_else(Sandbox::new, Sandbox::with_config);
        let run = status(&sandbox, args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stderr);
        let (used, unused) = if is_gitlab {
            (sandbox.glab_calls(), sandbox.gh_calls())
        } else {
            (sandbox.gh_calls(), sandbox.glab_calls())
        };
        let host = format!("--hostname {}\n", args[0]);
        assert!(used.contains(&host), "{args:?}: {used}");
        assert_eq!(unused, "", "{args:?}");
    }
}

/// AUTH-003
#[test]
fn without_a_host_or_its_provider_no_cli_is_started() {
    let sandbox = Sandbox::new();
    let in_other_root = Sandbox::with_config(CONFIG);
    for command in ["login", "status"] {
        let run = sandbox.gitctl(&["auth", command]);
        fails_early(&sandbox, &run, "name the host");
        for sandbox in [&sandbox, &in_other_root] {
            let run = sandbox.gitctl(&["auth", command, "git.acme.dev"]);
            fails_early(sandbox, &run, "Set it with --provider");
            let run = sandbox.gitctl(&["auth", command, "--provider", "gitlab"]);
            fails_early(sandbox, &run, "<HOST>");
        }
    }
}

/// AUTH-003
#[test]
fn a_root_with_a_broken_config_or_a_missing_folder_fails() {
    let sandbox = Sandbox::with_config("[source]\nprovider = \"none\"\n");
    fails_early(&sandbox, &status(&sandbox, &[]), "config.toml");
    let run = sandbox.gitctl(&["-C", "nope", "auth", "status"]);
    fails_early(&sandbox, &run, "is not a folder");
}

/// AUTH-004
#[test]
fn login_asks_in_the_terminal_and_then_shows_who_you_are() {
    let sandbox = Sandbox::with_config(CONFIG);
    sandbox.glab("logged-out", NOT_LOGGED_IN);
    let (code, screen) = sandbox.answer(&["auth", "login"], "y", || {});
    assert_eq!(code, 0, "{screen}");
    assert!(
        screen.ends_with("\ngitlab.com   logged-in   as ana, through glab 1.80.0"),
        "{screen}"
    );
    assert_eq!(
        sandbox.glab_calls(),
        "auth login --hostname gitlab.com\n--version\napi user --hostname gitlab.com\n"
    );
}

/// AUTH-005
#[test]
fn login_without_a_terminal_or_as_json_fails() {
    let sandbox = Sandbox::with_config(CONFIG);
    let run = sandbox.gitctl(&["auth", "login"]);
    fails_early(&sandbox, &run, "needs a terminal");

    let args = ["-o", "json", "auth", "login"];
    let (code, screen) = Terminal::start(&sandbox.gitctl_command(&sandbox.root(), &args)).finish();
    assert_eq!(code, 1);
    assert!(screen.contains("no JSON output"), "{screen}");
    assert_eq!(sandbox.glab_calls(), "");
}

/// AUTH-006
#[test]
fn a_login_that_fails_or_does_not_work_fails() {
    let sandbox = Sandbox::with_config(CONFIG);
    sandbox.glab("logged-out", NOT_LOGGED_IN);
    let (code, screen) = sandbox.answer(&["auth", "login"], "n", || {});
    assert_eq!(code, 1);
    assert!(screen.contains("the login was cancelled"), "{screen}");
    assert!(
        screen.ends_with("error: glab did not log in to gitlab.com"),
        "{screen}"
    );

    sandbox.glab("login-is-refused", "");
    let (code, screen) = sandbox.answer(&["auth", "login"], "y", || {});
    assert_eq!(code, 1);
    assert!(
        screen.ends_with("\ngitlab.com   not-logged-in   run `gitctl auth login`"),
        "{screen}"
    );

    let mut without_glab = sandbox.gitctl_command(&sandbox.root(), &["auth", "login"]);
    without_glab.env("PATH", sandbox.path("glab"));
    let (code, screen) = Terminal::start(&without_glab).finish();
    assert_eq!(code, 1);
    assert!(
        screen.starts_with("error: glab is not installed. Install it from https://"),
        "{screen}"
    );
}

/// AUTH-007
#[test]
fn ctrl_c_stops_the_login() {
    let sandbox = Sandbox::with_config(CONFIG);
    sandbox.glab("logged-out", NOT_LOGGED_IN);
    let command = sandbox.gitctl_command(&sandbox.root(), &["auth", "login"]);
    // The terminal only ends once no program uses it any more.
    let (code, screen) = Terminal::start(&command).interrupt();
    assert_eq!(code, 1, "{screen}");
    assert_eq!(sandbox.glab_calls(), "auth login --hostname gitlab.com\n");
}

/// AUTH-008
#[test]
fn a_login_that_works_says_who_you_are() {
    let sandbox = Sandbox::with_config(CONFIG);
    // There is nothing to leave out with -q.
    for args in [&[][..], &["-q"]] {
        let run = status(&sandbox, args);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert_eq!(
            run.stdout,
            "gitlab.com   logged-in   as ana, through glab 1.80.0\n"
        );
    }
    let run = status(&sandbox, &["github.com"]);
    assert_eq!(
        run.stdout,
        "github.com   logged-in   as ana, through gh 2.60.0\n"
    );
}

/// AUTH-009
#[test]
fn a_missing_login_says_how_to_log_in() {
    let sandbox = Sandbox::with_config(CONFIG);
    sandbox.glab("logged-out", NOT_LOGGED_IN);
    // What gh says when it has no login for the host.
    let no_login = "To get started with GitHub CLI, please run:  gh auth login";
    sandbox.gh("logged-out", no_login);
    for (args, expected) in [
        (
            &[][..],
            "gitlab.com   not-logged-in   run `gitctl auth login`\n",
        ),
        (
            &["github.com"],
            "github.com   not-logged-in   run `gitctl auth login github.com`\n",
        ),
        (
            &["git.acme.dev", "--provider", "github"],
            "git.acme.dev   not-logged-in   run `gitctl auth login git.acme.dev --provider github`\n",
        ),
    ] {
        let run = status(&sandbox, args);
        assert_eq!((run.code, run.stdout.as_str()), (1, expected));
    }
}

/// AUTH-010
#[test]
fn a_login_that_cannot_be_checked_is_an_error() {
    let sandbox = Sandbox::with_config(CONFIG);
    sandbox.glab("logged-out", "dial tcp: lookup gitlab.com: no such host");
    let offline = status(&sandbox, &[]);
    assert_eq!(
        (offline.code, offline.stdout.as_str()),
        (
            1,
            "gitlab.com   error   cannot access gitlab.com through glab: dial tcp: lookup gitlab.com: no such host\n"
        )
    );

    let mut without_glab = sandbox.gitctl_command(&sandbox.root(), &["auth", "status"]);
    without_glab.env("PATH", sandbox.path("glab"));
    let run = run(without_glab);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout
            .starts_with("gitlab.com   error   glab is not installed. Install it from https://"),
        "{}",
        run.stdout
    );
}

/// AUTH-011
#[test]
fn status_as_json_has_every_field() {
    let sandbox = Sandbox::with_config(CONFIG);
    let document = || {
        let run = sandbox.gitctl(&["-o", "json", "auth", "status"]);
        (
            run.code,
            serde_json::from_str::<Value>(&run.stdout).unwrap(),
        )
    };
    let expected = |result: &str, user: Option<&str>, message: &str| {
        json!({
            "version": 1,
            "host": "gitlab.com",
            "provider": "gitlab",
            "result": result,
            "user": user,
            "message": message,
        })
    };
    let logged_in = expected("logged-in", Some("ana"), "as ana, through glab 1.80.0");
    assert_eq!(document(), (0, logged_in));
    sandbox.glab("logged-out", NOT_LOGGED_IN);
    let not_logged_in = expected("not-logged-in", None, "run `gitctl auth login`");
    assert_eq!(document(), (1, not_logged_in));
}
