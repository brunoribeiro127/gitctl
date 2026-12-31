//! Tests for `gitctl config`. Each test names the acceptance criterion it checks in its
//! doc comment.

use std::fs;

use gitctl_core::testing::{Denied, while_denied};
use serde_json::{Value, json};

use crate::common::CONFIG;
use crate::sandbox::{Run, Sandbox, WHOLE_HOST, entries, run};
use crate::terminal::Terminal;

const FILE: &str = "root/.gitctl/config.toml";

/// A config that is not valid, since `job` is not a key.
const NOT_VALID: &str =
    "[source]\nprovider = \"gitlab\"\nhost = \"gitlab.com\"\ngroup = \"acme\"\n[sync]\njob = 4\n";

fn show(sandbox: &Sandbox) -> String {
    let run = sandbox.gitctl(&["config", "show"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    run.stdout
}

fn show_json(sandbox: &Sandbox) -> Value {
    let run = sandbox.gitctl(&["-o", "json", "config", "show"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    serde_json::from_str(&run.stdout).unwrap()
}

/// Starts `gitctl config edit` in a terminal. The shell of git runs `editor`, followed by
/// the path of the file to edit.
fn edit(sandbox: &Sandbox, editor: &str) -> Terminal {
    let mut command = sandbox.gitctl_command(&sandbox.root(), &["config", "edit"]);
    command.env("GIT_EDITOR", editor);
    Terminal::start(&command)
}

/// An editor that runs `script`, in which `$1` is the file to edit.
fn editor(script: &str) -> String {
    format!("f() {{ {script}; }}; f")
}

/// An editor that replaces the config with `config`.
fn editor_that_writes(sandbox: &Sandbox, config: &str) -> String {
    let file = sandbox.path("new.toml");
    fs::write(&file, config).unwrap();
    let file = file.to_str().unwrap().replace('\\', "/");
    editor(&format!("cat '{file}' > \"$1\""))
}

fn config(sandbox: &Sandbox) -> String {
    fs::read_to_string(sandbox.path(FILE)).unwrap()
}

/// Checks that the config is `expected`, and the only file next to it.
fn is_left_with(sandbox: &Sandbox, expected: &str) {
    assert_eq!(config(sandbox), expected);
    assert_eq!(entries(&sandbox.path("root/.gitctl")), ["config.toml"]);
}

/// CONFIG-001
#[test]
fn the_config_of_the_root_is_used_from_below_it_too() {
    let sandbox = Sandbox::with_config(CONFIG);
    let below = sandbox.path("root/below");
    fs::create_dir(&below).unwrap();
    let run = sandbox.gitctl_in(&below, &["config", "show"]);
    assert_eq!(run.stdout, show(&sandbox));

    let mut command = sandbox.gitctl_command(&below, &["config", "edit"]);
    command.env("GIT_EDITOR", editor("echo '# edited' >> \"$1\""));
    let (code, screen) = Terminal::start(&command).finish();
    assert_eq!(code, 0, "{screen}");
    is_left_with(&sandbox, &format!("{CONFIG}# edited\n"));
}

/// CONFIG-001
#[test]
fn outside_a_root_there_is_no_config() {
    let sandbox = Sandbox::new();
    for command in ["show", "edit"] {
        let run = sandbox.gitctl(&["config", command]);
        assert_eq!((run.code, run.stdout.as_str()), (1, ""));
        let expected = format!(
            "error: not in a root, so there is nothing to {command}. Run `gitctl init` to make one\n"
        );
        assert_eq!(run.stderr, expected);
    }
}

/// CONFIG-002
#[test]
fn show_prints_every_setting_and_marks_the_defaults() {
    let sandbox = Sandbox::with_config(CONFIG);
    assert_eq!(
        show(&sandbox),
        r#"[source]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
include = ["**"] # default
exclude = [] # default

[sync]
jobs = 8 # default
timeout = "5m" # default

[exec]
jobs = 8 # default
timeout = "5m" # default
"#
    );

    // Also when it sets the same as the default.
    let sandbox = Sandbox::with_config(
        r#"# My root
[source]
provider = "github"
host = "github.com"
group = "acme"
include = ["**"]
exclude = ["old-*", 'a\b"c']
[exec]
jobs = 2
[sync]
timeout = "10m"
"#,
    );
    assert_eq!(
        show(&sandbox),
        r#"[source]
provider = "github"
host = "github.com"
group = "acme"
include = ["**"]
exclude = ["old-*", 'a\b"c']

[sync]
jobs = 8 # default
timeout = "10m"

[exec]
jobs = 2
timeout = "5m" # default
"#
    );
}

/// CONFIG-003
#[test]
fn what_show_prints_is_a_config_with_the_same_settings() {
    let sandbox = Sandbox::with_config(
        "[source]\nprovider = \"gitlab\"\nhost = \"gitlab.com\"\ngroup = \"acme\"\nexclude = ['a\\b\"c', \"x\\ny\"]\n[sync]\njobs = 3\n",
    );
    let mut before = show_json(&sandbox);
    fs::write(sandbox.path(FILE), show(&sandbox)).unwrap();
    let mut after = show_json(&sandbox);
    // The defaults are now in the file.
    assert_eq!(after["defaults"].take(), json!([]));
    before["defaults"].take();
    assert_eq!(after, before);
}

/// CONFIG-004
#[test]
fn show_prints_times_in_the_largest_whole_unit() {
    let sandbox = Sandbox::with_config(&format!(
        "{CONFIG}[sync]\ntimeout = \"3600s\"\n[exec]\ntimeout = \"90s\"\n"
    ));
    let shown = show(&sandbox);
    assert!(shown.contains("\n[sync]\njobs = 8 # default\ntimeout = \"1h\"\n"));
    assert!(shown.ends_with("\ntimeout = \"90s\"\n"), "{shown}");
}

/// CONFIG-005
#[test]
fn a_whole_host_is_shown_without_a_group() {
    let sandbox = Sandbox::with_config(WHOLE_HOST);
    let shown = show(&sandbox);
    assert!(
        shown.contains("host = \"gitlab.acme.dev\"\ninclude = "),
        "{shown}"
    );
    assert_eq!(show_json(&sandbox)["source"]["group"], Value::Null);
}

/// CONFIG-006
#[test]
fn show_as_json_has_every_field() {
    let sandbox = Sandbox::with_config(&format!("{CONFIG}include = [\"**\"]\n[sync]\njobs = 4\n"));
    assert_eq!(
        show_json(&sandbox),
        json!({
            "version": 1,
            "source": {
                "provider": "gitlab",
                "host": "gitlab.com",
                "group": "acme",
                "include": ["**"],
                "exclude": [],
            },
            "sync": { "jobs": 4, "timeout": "5m" },
            "exec": { "jobs": 8, "timeout": "5m" },
            "defaults": ["source.exclude", "sync.timeout", "exec.jobs", "exec.timeout"],
        })
    );
}

/// CONFIG-007
#[test]
fn show_says_what_is_wrong_with_the_config() {
    let sandbox = Sandbox::with_config(NOT_VALID);
    let run = sandbox.gitctl(&["config", "show"]);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    assert!(run.stderr.contains("config.toml is not valid: "));
    assert!(run.stderr.contains("unknown field `job`"), "{}", run.stderr);
}

/// CONFIG-008, CONFIG-015
#[test]
fn edit_saves_a_valid_config() {
    let sandbox = Sandbox::with_config(CONFIG);
    let new = format!("{CONFIG}[sync]\njobs = 4\n");
    let (code, screen) = edit(&sandbox, &editor_that_writes(&sandbox, &new)).finish();
    let file = ".gitctl/config.toml".replace('/', std::path::MAIN_SEPARATOR_STR);
    assert_eq!((code, screen), (0, format!("updated {file}")));
    is_left_with(&sandbox, &new);

    let (code, screen) = edit(&sandbox, "true").finish();
    assert_eq!((code, screen), (0, format!("no changes to {file}")));
    is_left_with(&sandbox, &new);
}

/// CONFIG-008
#[test]
fn edit_opens_the_editor_of_git_in_the_terminal() {
    let sandbox = Sandbox::with_config(CONFIG);
    let script = editor("printf 'Add a line? [y/N] '; read line; echo \"# $line\" >> \"$1\"");
    sandbox.git(
        &sandbox.root(),
        &["config", "--global", "core.editor", &script],
    );
    let mut command = sandbox.gitctl_command(&sandbox.root(), &["config", "edit"]);
    command
        .env_remove("GIT_EDITOR")
        .env("VISUAL", "false")
        .env("EDITOR", "false");
    let (code, screen) = Terminal::start(&command).answer("typed", || {
        // The config itself is not touched while the editor is open.
        assert_eq!(config(&sandbox), CONFIG);
    });
    assert_eq!(code, 0, "{screen}");
    is_left_with(&sandbox, &format!("{CONFIG}# typed\n"));
}

/// CONFIG-008
#[cfg(unix)]
#[test]
fn a_config_that_is_a_link_stays_one_and_keeps_its_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let sandbox = Sandbox::with_config(CONFIG);
    let target = sandbox.path("dotfiles/gitctl.toml");
    fs::create_dir(sandbox.path("dotfiles")).unwrap();
    fs::rename(sandbox.path(FILE), &target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, sandbox.path(FILE)).unwrap();

    let new = format!("{CONFIG}[sync]\njobs = 4\n");
    let (code, screen) = edit(&sandbox, &editor_that_writes(&sandbox, &new)).finish();
    assert_eq!(code, 0, "{screen}");
    is_left_with(&sandbox, &new);
    assert!(sandbox.path(FILE).is_symlink());
    assert_eq!(entries(&sandbox.path("dotfiles")), ["gitctl.toml"]);
    let mode = fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // The copy can be written, but the config cannot be replaced.
    let editor = editor_that_writes(&sandbox, CONFIG);
    let result = while_denied(Denied::Write, &sandbox.path("dotfiles"), || {
        edit(&sandbox, &editor).finish()
    });
    if let Some((code, screen)) = result {
        assert_eq!(code, 1);
        assert!(screen.starts_with("error: cannot write "), "{screen}");
        is_left_with(&sandbox, &new);
    }
}

/// CONFIG-009, CONFIG-015
#[test]
fn edit_asks_whether_to_edit_again_after_a_mistake() {
    let sandbox = Sandbox::with_config(CONFIG);
    let end_of_input = if cfg!(windows) { "\x1a\r" } else { "\x04" };
    for answer in ["n\r", "\x03", end_of_input] {
        let mut terminal = edit(&sandbox, &editor_that_writes(&sandbox, NOT_VALID));
        terminal.wait_for("[Y/n]");
        terminal.press(answer);
        let (code, screen) = terminal.finish();
        assert_eq!(code, 1, "{screen}");
        assert!(
            screen.starts_with("error: the config is not valid: TOML parse error at line 6"),
            "{screen}"
        );
        assert!(screen.contains("unknown field `job`"), "{screen}");
        is_left_with(&sandbox, CONFIG);
    }

    // The first time it makes a mistake, and the second time it corrects that.
    let script = editor(
        "if grep -q 'job = 4' \"$1\"; then sed 's/job =/jobs =/' \"$1\" > new && cat new > \"$1\"; else printf '[sync]\\njob = 4\\n' >> \"$1\"; fi",
    );
    for answer in ["\r", "y\r"] {
        fs::write(sandbox.path(FILE), CONFIG).unwrap();
        let mut terminal = edit(&sandbox, &script);
        terminal.wait_for("[Y/n]");
        terminal.press(answer);
        let (code, screen) = terminal.finish();
        assert_eq!(code, 0, "{screen}");
        is_left_with(&sandbox, &format!("{CONFIG}[sync]\njobs = 4\n"));
    }
}

/// CONFIG-010
#[test]
fn edit_can_fix_a_config_that_is_not_valid() {
    let sandbox = Sandbox::with_config(NOT_VALID);
    let (code, screen) = edit(&sandbox, &editor_that_writes(&sandbox, CONFIG)).finish();
    assert_eq!(code, 0, "{screen}");
    is_left_with(&sandbox, CONFIG);

    // Not even text.
    fs::write(sandbox.path(FILE), b"\xff").unwrap();
    let mut terminal = edit(&sandbox, "true");
    terminal.wait_for("[Y/n]");
    terminal.press("n\r");
    let (code, screen) = terminal.finish();
    assert_eq!(code, 1);
    assert!(screen.contains("not valid: invalid utf-8"), "{screen}");
}

/// CONFIG-011, CONFIG-015
#[test]
fn an_editor_that_fails_changes_nothing() {
    let sandbox = Sandbox::with_config(CONFIG);
    for editor in [
        "gitctl-test-no-such-editor".to_owned(),
        editor("echo '# edited' >> \"$1\"; return 1"),
    ] {
        let (code, screen) = edit(&sandbox, &editor).finish();
        assert_eq!(code, 1, "{screen}");
        let expected = format!("error: the editor `{editor}` failed or was not found");
        assert!(screen.contains(&expected), "{screen}");
        is_left_with(&sandbox, CONFIG);
    }
}

/// CONFIG-011
#[test]
fn a_copy_that_cannot_be_written_changes_nothing() {
    let sandbox = Sandbox::with_config(CONFIG);
    let result = while_denied(Denied::Write, &sandbox.path("root/.gitctl"), || {
        edit(&sandbox, "true").finish()
    });
    if let Some((code, screen)) = result {
        assert_eq!(code, 1);
        assert!(screen.starts_with("error: cannot write "), "{screen}");
        is_left_with(&sandbox, CONFIG);
    }
}

/// CONFIG-012
#[test]
fn edit_without_a_terminal_or_a_config_does_not_start_the_editor() {
    let sandbox = Sandbox::with_config(CONFIG);
    let command = |args: &[&str]| {
        let mut command = sandbox.gitctl_command(&sandbox.root(), args);
        command.env("GIT_EDITOR", editor("echo started > started"));
        command
    };
    let Run { code, stderr, .. } = run(command(&["config", "edit"]));
    assert_eq!(code, 1);
    assert_eq!(stderr, "error: editing the config needs a terminal\n");

    let as_json = command(&["-o", "json", "config", "edit"]);
    let (code, screen) = Terminal::start(&as_json).finish();
    assert_eq!(code, 1);
    assert!(screen.contains("no JSON output"), "{screen}");

    fs::remove_file(sandbox.path(FILE)).unwrap();
    let (code, screen) = Terminal::start(&command(&["config", "edit"])).finish();
    assert_eq!(code, 1);
    assert!(screen.starts_with("error: cannot read "), "{screen}");
    assert!(!sandbox.path("root/started").exists());
}

/// CONFIG-013
#[test]
fn ctrl_c_in_the_editor_does_not_stop_it() {
    let sandbox = Sandbox::with_config(CONFIG);
    // Longer than what gitctl stops gets to clean up.
    let script = editor(
        "trap 'echo pressed' INT; printf 'Ready '; until read line; do :; done; sleep 3; echo \"# $line\" >> \"$1\"",
    );
    let mut terminal = edit(&sandbox, &script);
    terminal.wait_for("Ready");
    terminal.press("\x03");
    terminal.wait_for("pressed");
    terminal.press("typed\r");
    let (code, screen) = terminal.finish();
    assert_eq!(code, 0, "{screen}");
    is_left_with(&sandbox, &format!("{CONFIG}# typed\n"));
}

/// CONFIG-014, CONFIG-015
#[test]
fn edit_does_not_overwrite_what_something_else_changed() {
    let sandbox = Sandbox::with_config(CONFIG);
    let changed = format!("{CONFIG}[exec]\njobs = 2\n");
    let script = editor("printf 'Edit? [y/N] '; read line; echo \"# $line\" >> \"$1\"");
    let (code, screen) = edit(&sandbox, &script).answer("typed", || {
        fs::write(sandbox.path(FILE), &changed).unwrap();
    });
    assert_eq!(code, 1);
    assert!(
        screen.contains("was changed while you edited it"),
        "{screen}"
    );
    is_left_with(&sandbox, &changed);
}
