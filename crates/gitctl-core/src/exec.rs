//! Running a command of the user in many repos (spec 008).

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{self, Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::Duration;

use crate::discover::{LocalRepo, find_selected};
use crate::duration::format_duration;
use crate::git::DEFAULT_TIMEOUT;
use crate::glob::RepoFilter;
use crate::parallel::{DEFAULT_JOBS, in_parallel};
use crate::process;
use crate::progress::Progress;

/// Where and how a command runs.
#[derive(Clone, Debug)]
pub struct Options {
    /// The repos to run it in.
    pub filter: RepoFilter,
    /// In how many repos it runs at the same time.
    pub jobs: usize,
    /// How long it may run in one repo.
    pub timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            filter: RepoFilter::default(),
            jobs: DEFAULT_JOBS,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// How the command ended in one repo. Codes are part of the output contract
/// (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// It exited with 0.
    Ok,
    /// It exited with anything else, or a signal ended it.
    Failed,
    /// It ran longer than the timeout and was stopped.
    ErrorTimeout,
    /// It could not be started.
    ErrorStart,
}

impl Outcome {
    /// The stable code shown to users and scripts, e.g. `error:start`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::ErrorTimeout => "error:timeout",
            Self::ErrorStart => "error:start",
        }
    }

    /// Whether gitctl could not run the command to its end. A command that
    /// itself fails is not such an error.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(self, Self::ErrorTimeout | Self::ErrorStart)
    }
}

/// What the command did in one repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoRun {
    /// Path of the repo relative to the starting folder, `.` for the folder
    /// itself.
    pub repo: String,
    /// How it ended.
    pub outcome: Outcome,
    /// Why it is not `ok`. Empty if it is.
    pub message: String,
    /// `None` if it did not exit by itself.
    pub exit_code: Option<i32>,
    /// What it wrote to standard output, also when it was stopped.
    pub stdout: Vec<u8>,
    /// What it wrote to standard error, also when it was stopped.
    pub stderr: Vec<u8>,
}

/// Runs `program` with `args` in every repo at or below `start` that the options
/// select, and returns what it did in each, sorted by path. `on_progress` is
/// called from several threads.
///
/// # Errors
///
/// Returns an error if `start` cannot be read. Nothing is run then.
pub fn exec(
    start: &Path,
    program: &OsStr,
    args: &[OsString],
    options: &Options,
    on_progress: &(dyn Fn(Progress<'_>) + Sync),
) -> io::Result<Vec<RepoRun>> {
    let repos = find_selected(start, &options.filter)?;
    on_progress(Progress::Found(repos.len()));
    Ok(in_parallel(&repos, options.jobs, |repo| {
        on_progress(Progress::Started(&repo.relative_path));
        let run = run_in(repo, program, args, options.timeout);
        on_progress(Progress::Finished(&repo.relative_path));
        run
    }))
}

fn run_in(repo: &LocalRepo, program: &OsStr, args: &[OsString], timeout: Duration) -> RepoRun {
    let ended = program_for(repo, program).and_then(|program| {
        let mut command = Command::new(program);
        command.args(args).current_dir(&repo.path);
        process::never_prompt(&mut command);
        process::run_to_end(command, timeout)
    });
    let repo = repo.relative_path.clone();
    match ended {
        Ok(ended) => {
            let (outcome, message) = conclude(ended.status, timeout);
            RepoRun {
                repo,
                outcome,
                message,
                exit_code: ended.status.and_then(|status| status.code()),
                stdout: ended.stdout,
                stderr: ended.stderr,
            }
        }
        Err(error) => RepoRun {
            repo,
            outcome: Outcome::ErrorStart,
            message: format!("cannot start {}: {error}", program.display()),
            exit_code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
        },
    }
}

/// The outcome and message for a command that ended with `status`, or that was
/// stopped after `timeout` without one.
fn conclude(status: Option<ExitStatus>, timeout: Duration) -> (Outcome, String) {
    match status {
        Some(status) if status.success() => (Outcome::Ok, String::new()),
        Some(status) => (Outcome::Failed, describe(status)),
        None => (
            Outcome::ErrorTimeout,
            format!(
                "stopped after {}: allow more with --timeout, or `timeout` in [exec] of the config",
                format_duration(timeout)
            ),
        ),
    }
}

/// The program to start in `repo`. A path, such as `./gradlew`, is one in the
/// repo. It is made absolute, since systems differ in which folder a relative one
/// starts from. A name is left for the system to find.
fn program_for(repo: &LocalRepo, program: &OsStr) -> io::Result<PathBuf> {
    if Path::new(program).components().count() > 1 {
        Ok(path::absolute(&repo.path)?.join(program))
    } else {
        Ok(PathBuf::from(program))
    }
}

/// `exit code 1`, or `signal 9`.
fn describe(status: ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return format!("signal {signal}");
    }
    status
        .code()
        .map_or_else(|| status.to_string(), |code| format!("exit code {code}"))
}
