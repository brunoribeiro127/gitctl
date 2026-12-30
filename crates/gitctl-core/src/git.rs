//! The only module that runs git.
//!
//! Git and SSH cannot prompt (P-2), and the user's configuration of both
//! applies untouched (P-4).

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::process::{self, Output, RunError};

/// Runs git commands. A trait so the sync engine can run against a fake.
pub(crate) trait Git: Sync {
    /// Runs `git <args>` in `dir`.
    fn run(&self, dir: &Path, args: &[&str]) -> Result<Output, RunError>;
}

/// Runs the `git` executable found on `PATH`.
pub(crate) struct SystemGit {
    /// The program to run: `git`, or a missing one in tests.
    program: &'static str,
    timeout: Duration,
}

impl SystemGit {
    pub(crate) fn new(timeout: Duration) -> Self {
        Self {
            program: "git",
            timeout,
        }
    }
}

impl Git for SystemGit {
    fn run(&self, dir: &Path, args: &[&str]) -> Result<Output, RunError> {
        let mut command = Command::new(self.program);
        command
            .args(args)
            .current_dir(dir)
            // HTTPS credential prompts fail instead of asking.
            .env("GIT_TERMINAL_PROMPT", "0")
            // SSH never opens a graphical password prompt.
            .env("SSH_ASKPASS_REQUIRE", "never")
            // Messages gitctl reads are in English whatever the user's locale.
            .env("LC_ALL", "C");
        process::run(command, self.timeout)
    }
}

/// How long one git command may run unless the user says otherwise.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_mins(5);

/// What to say when `git <command>` could not be run to the end.
pub(crate) fn did_not_finish_text(error: &RunError, command: &str, timeout: Duration) -> String {
    match error {
        RunError::Timeout => format!(
            "git {command} did not finish within {}",
            format_duration(timeout)
        ),
        RunError::Spawn(error) => format!("could not run git: {error}"),
    }
}

/// The line of git's stderr that says what went wrong: the first `fatal:` or
/// `error:` line, else the last line that is not a hint.
pub(crate) fn git_error_line(text: &str) -> String {
    let lines = || text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines()
        .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
        .or_else(|| lines().rfind(|line| !line.starts_with("hint:")))
        .unwrap_or("no details from git")
        .to_owned()
}

fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds > 0 && seconds % 60 == 0 {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::time::Instant;

    use super::*;

    fn run(args: &[&str], timeout: Duration) -> Result<Output, RunError> {
        let dir = tempfile::tempdir().unwrap();
        SystemGit::new(timeout).run(dir.path(), args)
    }

    /// Runs a shell command through git, the way git runs `ssh` or a hook.
    fn shell(command: &str, timeout: Duration) -> Result<Output, RunError> {
        run(&["-c", &format!("alias.x=!{command}"), "x"], timeout)
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn captures_output_and_exit_status() {
        let output = run(&["--version"], LONG).unwrap();
        assert!(output.success);
        assert!(
            output.stdout.starts_with("git version"),
            "{}",
            output.stdout
        );

        let output = run(&["rev-parse", "HEAD"], LONG).unwrap();
        assert!(!output.success);
        assert!(output.stderr.starts_with("fatal:"), "{}", output.stderr);
    }

    #[test]
    fn git_cannot_prompt_and_speaks_english() {
        let output = shell("env", LONG).unwrap();
        for variable in [
            "GIT_TERMINAL_PROMPT=0",
            "SSH_ASKPASS_REQUIRE=never",
            "LC_ALL=C",
        ] {
            assert!(
                output.stdout.lines().any(|line| line == variable),
                "{variable} is not set"
            );
        }
    }

    #[test]
    fn input_is_empty() {
        // `cat` would wait forever if git could read the terminal.
        let output = shell("cat", LONG).unwrap();
        assert!(output.success);
        assert_eq!(output.stdout, "");
    }

    #[cfg(unix)]
    #[test]
    fn git_has_no_terminal_to_prompt_on() {
        let output = shell(
            "(: </dev/tty) 2>/dev/null && echo terminal || echo none",
            LONG,
        )
        .unwrap();
        assert_eq!(output.stdout.trim(), "none");
    }

    #[test]
    fn a_missing_git_is_a_spawn_error() {
        let dir = tempfile::tempdir().unwrap();
        let git = SystemGit {
            program: "gitctl-test-no-such-git",
            timeout: LONG,
        };
        let result = git.run(dir.path(), &["--version"]);
        assert!(
            matches!(&result, Err(RunError::Spawn(error)) if error.kind() == io::ErrorKind::NotFound),
            "{result:?}"
        );
    }

    #[test]
    fn a_slow_command_times_out() {
        let started = Instant::now();
        let result = shell("sleep 10", Duration::from_millis(200));
        assert!(matches!(result, Err(RunError::Timeout)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn git_errors_skip_hints() {
        let stderr =
            "fatal: '--x' is not a valid branch name\nhint: See `man git check-ref-format`\n";
        assert_eq!(
            git_error_line(stderr),
            "fatal: '--x' is not a valid branch name"
        );
        assert_eq!(
            git_error_line("hint: a\nsomething broke\nhint: b"),
            "something broke"
        );
        assert_eq!(git_error_line(""), "no details from git");
    }

    #[test]
    fn durations_are_shown_in_minutes_when_whole() {
        assert_eq!(format_duration(Duration::from_secs(300)), "5m");
        assert_eq!(format_duration(Duration::from_secs(90)), "90s");
    }
}
