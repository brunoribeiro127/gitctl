//! Syncing one repo that is on disk, by the rules of spec 002.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use super::{Options, Outcome, WhenBlocked};
use crate::git::Git;
use crate::process::{Output, RunError};

/// How syncing one repo ended: its outcome and why.
pub(super) struct Conclusion {
    pub(super) outcome: Outcome,
    pub(super) message: String,
}

pub(super) fn conclude(outcome: Outcome, message: impl Into<String>) -> Conclusion {
    Conclusion {
        outcome,
        message: message.into(),
    }
}

/// The result of one step of syncing a repo: `Ok` to go on, `Err` when the
/// step ended the repo, with its outcome.
type Step<T> = Result<T, Conclusion>;

/// The default branch, as names and refs.
struct DefaultBranch {
    name: String,
    local: String,
    remote: String,
}

/// Syncs one repo.
pub(super) struct RepoSync<'a> {
    pub(super) git: &'a dyn Git,
    pub(super) dir: &'a Path,
    pub(super) options: &'a Options,
}

impl RepoSync<'_> {
    /// Syncs the repo. Every way out of [`Self::try_sync`], early or not,
    /// is the repo's conclusion.
    pub(super) fn sync(&self) -> Conclusion {
        match self.try_sync() {
            Ok(conclusion) | Err(conclusion) => conclusion,
        }
    }

    /// Applies the sync rules in order. A rule that decides the outcome
    /// returns it, with `?` for early ends.
    fn try_sync(&self) -> Step<Conclusion> {
        let remotes = self.run_checked(&["remote"])?;
        if !remotes.lines().any(|remote| remote == "origin") {
            return Ok(conclude(Outcome::SkippedNoOrigin, "no remote named origin"));
        }

        let fetch = self.run(&["fetch", "--quiet", "origin"])?;
        if !fetch.success {
            return Ok(conclude(Outcome::ErrorFetch, git_error_line(&fetch.stderr)));
        }
        if self.options.fetch_only {
            return Ok(conclude(Outcome::Fetched, "fetched origin"));
        }

        let remote_head = self.run(&["ls-remote", "--symref", "origin", "HEAD"])?;
        if !remote_head.success {
            return Ok(conclude(
                Outcome::ErrorFetch,
                git_error_line(&remote_head.stderr),
            ));
        }
        let Some(name) = parse_remote_head(&remote_head.stdout) else {
            return Ok(conclude(
                Outcome::SkippedNoDefaultBranch,
                "origin does not name a default branch",
            ));
        };
        let branch = DefaultBranch {
            local: format!("refs/heads/{name}"),
            remote: format!("refs/remotes/origin/{name}"),
            name,
        };

        let git_dir = self.run_checked(&["rev-parse", "--absolute-git-dir"])?;
        if let Some(in_progress) = operation_in_progress(Path::new(git_dir.trim())) {
            return Ok(in_progress);
        }

        let Some(remote_commit) = self.commit_of(&branch.remote)? else {
            return Ok(conclude(
                Outcome::SkippedNoDefaultBranch,
                format!("origin/{} was not fetched", branch.name),
            ));
        };
        let local_commit = self.commit_of(&branch.local)?;
        let (ahead, behind) = match &local_commit {
            Some(_) => (
                self.count_commits(&branch.remote, &branch.local)?,
                self.count_commits(&branch.local, &branch.remote)?,
            ),
            None => (0, 0),
        };

        if ahead > 0 && self.options.when_blocked != WhenBlocked::Reset {
            return Ok(conclude(
                Outcome::SkippedDiverged,
                format!(
                    "{} has {} that origin/{} does not",
                    branch.name,
                    commits_text(ahead),
                    branch.name
                ),
            ));
        }

        if local_commit.is_some()
            && let Some(path) = self.checked_out_elsewhere(&branch.local)?
        {
            return Ok(conclude(
                Outcome::SkippedCheckedOutElsewhere,
                format!("{} is checked out in {path}", branch.name),
            ));
        }
        if ahead > 0 {
            return self.reset_to_remote(&branch, ahead);
        }

        let head = self.run(&["symbolic-ref", "--quiet", "HEAD"])?;
        let current = head.success.then(|| head.stdout.trim().to_owned());

        if current.as_deref() == Some(branch.local.as_str()) {
            return self.fast_forward_in_place(&branch, behind);
        }

        let dirty = !self
            .run_checked(&["status", "--porcelain", "--untracked-files=no"])?
            .trim()
            .is_empty();
        match current {
            Some(current) if !dirty && !self.options.no_switch => {
                self.switch_to_default(&branch, &current, behind)
            }
            current => self.fast_forward_without_checkout(
                &branch,
                current.as_deref(),
                dirty,
                local_commit
                    .filter(|_| behind > 0)
                    .map(|old| (old, remote_commit, behind)),
            ),
        }
    }

    /// Fast-forwards the default branch without checking it out, staying on
    /// `current` (`None` for a detached `HEAD`). `update` is the old commit,
    /// the new one, and how many commits that is, or `None` when current.
    fn fast_forward_without_checkout(
        &self,
        branch: &DefaultBranch,
        current: Option<&str>,
        dirty: bool,
        update: Option<(String, String, u64)>,
    ) -> Step<Conclusion> {
        let Some((old, new, behind)) = update else {
            return Ok(conclude(Outcome::UpToDate, ""));
        };
        self.run_checked(&[
            "update-ref",
            "-m",
            "gitctl sync: fast-forward",
            &branch.local,
            &new,
            &old,
        ])?;
        let staying = match current {
            None => "stayed on a detached HEAD".to_owned(),
            Some(name) => {
                let name = name.strip_prefix("refs/heads/").unwrap_or(name);
                let reason = if dirty { "local edits" } else { "--no-switch" };
                format!("stayed on {name} ({reason})")
            }
        };
        Ok(conclude(
            Outcome::Updated,
            format!(
                "fast-forwarded {} {}, {staying}",
                branch.name,
                commits_text(behind)
            ),
        ))
    }

    /// The default branch is checked out here: fast-forward it in place.
    fn fast_forward_in_place(&self, branch: &DefaultBranch, behind: u64) -> Step<Conclusion> {
        if behind == 0 {
            return Ok(conclude(Outcome::UpToDate, ""));
        }
        let merge = self.run(&["merge", "--ff-only", "--quiet", &branch.remote])?;
        if merge.success {
            return Ok(conclude(
                Outcome::Updated,
                format!("fast-forwarded {} {}", branch.name, commits_text(behind)),
            ));
        }
        if !would_overwrite(&merge.stderr) {
            return Err(git_failed("merge", &merge.stderr));
        }
        match self.options.when_blocked {
            WhenBlocked::Autostash => self.autostash(branch, behind),
            WhenBlocked::Reset => self.reset_to_remote(branch, 0),
            WhenBlocked::Skip => Ok(conclude(
                Outcome::SkippedDirty,
                format!(
                    "local changes are in the way of {} on {}",
                    commits_text(behind),
                    branch.name
                ),
            )),
        }
    }

    /// Stashes the edits, fast-forwards, and brings the edits back.
    fn autostash(&self, branch: &DefaultBranch, behind: u64) -> Step<Conclusion> {
        let untracked_in_the_way = || {
            conclude(
                Outcome::SkippedDirty,
                format!("untracked files are in the way of updating {}", branch.name),
            )
        };
        // With only untracked files in the way there is nothing to stash, and
        // popping afterwards would pop a stash that is not ours.
        if self
            .run_checked(&["status", "--porcelain", "--untracked-files=no"])?
            .trim()
            .is_empty()
        {
            return Ok(untracked_in_the_way());
        }
        self.run_checked(&["stash", "push", "--quiet", "--message", "gitctl autostash"])?;
        mention_stash_on_failure("local edits", || {
            let merge = self.run(&["merge", "--ff-only", "--quiet", &branch.remote])?;
            if !merge.success {
                self.run_checked(&["stash", "pop", "--quiet"])?;
                return Ok(untracked_in_the_way());
            }
            let updated = format!("fast-forwarded {} {}", branch.name, commits_text(behind));
            if self.run(&["stash", "pop", "--quiet"])?.success {
                return Ok(conclude(
                    Outcome::Updated,
                    format!("{updated}, local edits stashed and restored"),
                ));
            }
            // The edits conflict with the new commits. They are still in the
            // stash, so put the working tree back to a clean state.
            self.run_checked(&["reset", "--hard", "--quiet", "HEAD"])?;
            Ok(conclude(
                Outcome::Updated,
                format!(
                    "{updated}, local edits conflict with it and are kept in stash@{{0}}: run `git stash pop` to resolve"
                ),
            ))
        })
    }

    /// Switches a clean repo to the default branch, fast-forwarded to the
    /// remote, in one step: either both happen or neither does.
    fn switch_to_default(
        &self,
        branch: &DefaultBranch,
        current: &str,
        behind: u64,
    ) -> Step<Conclusion> {
        let unpushed =
            self.rev_list_count(&["rev-list", "--count", current, "--not", "--remotes=origin"])?;
        // Moving the default branch to the remote only fast-forwards it: the
        // caller has checked that it has no commits the remote lacks. git
        // still refuses if an untracked file would be overwritten.
        let switched = self.run(&[
            "switch",
            "--quiet",
            &format!("--force-create={}", branch.name),
            &branch.remote,
        ])?;
        if !switched.success {
            if would_overwrite(&switched.stderr) {
                return Ok(conclude(
                    Outcome::SkippedDirty,
                    format!(
                        "untracked files are in the way of switching to {}",
                        branch.name
                    ),
                ));
            }
            return Err(git_failed("switch", &switched.stderr));
        }

        let previous = current.strip_prefix("refs/heads/").unwrap_or(current);
        let mut message = match unpushed {
            0 => format!("switched from {previous} to {}", branch.name),
            n => format!("switched from {previous} ({n} unpushed) to {}", branch.name),
        };
        if behind > 0 {
            let _ = write!(message, ", fast-forwarded {}", commits_text(behind));
        }
        Ok(conclude(Outcome::Switched, message))
    }

    /// Stashes edits and untracked files, then resets the default branch to
    /// the remote and checks it out.
    fn reset_to_remote(&self, branch: &DefaultBranch, ahead: u64) -> Step<Conclusion> {
        let dropped: Vec<String> = if ahead > 0 {
            self.run_checked(&[
                "log",
                "--format=%h",
                &format!("{}..{}", branch.remote, branch.local),
            ])?
            .lines()
            .map(str::to_owned)
            .collect()
        } else {
            Vec::new()
        };
        let stashed = !self
            .run_checked(&["status", "--porcelain"])?
            .trim()
            .is_empty();
        if stashed {
            self.run_checked(&[
                "stash",
                "push",
                "--quiet",
                "--include-untracked",
                "--message",
                "gitctl reset",
            ])?;
        }
        let switch = || {
            self.run_checked(&[
                "switch",
                "--quiet",
                &format!("--force-create={}", branch.name),
                &branch.remote,
            ])
        };
        if stashed {
            mention_stash_on_failure("edits and untracked files", switch)?;
        } else {
            switch()?;
        }

        let mut message = format!("reset {} to origin/{}", branch.name, branch.name);
        if stashed {
            message.push_str(", edits and untracked files are in stash@{0}");
        }
        if !dropped.is_empty() {
            let _ = write!(
                message,
                ", dropped {} ({}): recover one with `git branch <name> <commit>`",
                commits_text(dropped.len() as u64),
                dropped.join(" ")
            );
        }
        Ok(conclude(Outcome::Reset, message))
    }

    /// Where another worktree has `local_ref` checked out, if any.
    fn checked_out_elsewhere(&self, local_ref: &str) -> Step<Option<String>> {
        let list = self.run_checked(&["worktree", "list", "--porcelain"])?;
        // The first entry is this repo's own working tree.
        Ok(list.split("\n\n").skip(1).find_map(|entry| {
            let mut path = None;
            let mut on_branch = false;
            for line in entry.lines() {
                if let Some(value) = line.strip_prefix("worktree ") {
                    path = Some(value.to_owned());
                } else if line.strip_prefix("branch ") == Some(local_ref) {
                    on_branch = true;
                }
            }
            path.filter(|_| on_branch)
        }))
    }

    /// The commit `reference` points at, if it exists.
    fn commit_of(&self, reference: &str) -> Step<Option<String>> {
        let output = self.run(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{reference}^{{commit}}"),
        ])?;
        Ok(output.success.then(|| output.stdout.trim().to_owned()))
    }

    /// How many commits `to` has that `from` does not.
    fn count_commits(&self, from: &str, to: &str) -> Step<u64> {
        self.rev_list_count(&["rev-list", "--count", &format!("{from}..{to}")])
    }

    /// Runs a `git rev-list --count` command and reads the number.
    fn rev_list_count(&self, args: &[&str]) -> Step<u64> {
        let output = self.run_checked(args)?;
        output.trim().parse().map_err(|_| {
            conclude(
                Outcome::ErrorGit,
                format!("unexpected output from git rev-list: {output}"),
            )
        })
    }

    /// Runs git, turning a failure to run into the repo's result.
    fn run(&self, args: &[&str]) -> Step<Output> {
        self.git.run(self.dir, args).map_err(|error| {
            did_not_finish(&error, args.first().unwrap_or(&""), self.options.timeout)
        })
    }

    /// Runs git and returns its stdout. A non-zero exit ends the repo with
    /// `error:git`.
    fn run_checked(&self, args: &[&str]) -> Step<String> {
        let output = self.run(args)?;
        if output.success {
            Ok(output.stdout)
        } else {
            Err(git_failed(args.first().unwrap_or(&""), &output.stderr))
        }
    }
}

/// Runs the steps that follow stashing `what`. If one fails, the message says
/// the edits were stashed, so they are not lost from view.
fn mention_stash_on_failure<T>(what: &str, work: impl FnOnce() -> Step<T>) -> Step<T> {
    work().map_err(|mut failed| {
        let _ = write!(
            failed.message,
            "; {what} were stashed: see `git stash list`"
        );
        failed
    })
}

/// The branch `origin` points `HEAD` at, from `git ls-remote --symref`.
fn parse_remote_head(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let (target, name) = line.split_once('\t')?;
        if name != "HEAD" {
            return None;
        }
        let branch = target.strip_prefix("ref: ")?.strip_prefix("refs/heads/")?;
        (!branch.is_empty()).then(|| branch.to_owned())
    })
}

/// The operation in progress in the repo, if any, as its result.
fn operation_in_progress(git_dir: &Path) -> Option<Conclusion> {
    let markers = [
        (
            "rebase-merge",
            Outcome::SkippedRebasing,
            "a rebase is in progress",
        ),
        (
            "rebase-apply",
            Outcome::SkippedRebasing,
            "a rebase is in progress",
        ),
        (
            "MERGE_HEAD",
            Outcome::SkippedMerging,
            "a merge is in progress",
        ),
        (
            "CHERRY_PICK_HEAD",
            Outcome::SkippedCherryPicking,
            "a cherry-pick is in progress",
        ),
        (
            "REVERT_HEAD",
            Outcome::SkippedReverting,
            "a revert is in progress",
        ),
        (
            "BISECT_LOG",
            Outcome::SkippedBisecting,
            "a bisect is in progress",
        ),
    ];
    markers
        .into_iter()
        .find(|(marker, _, _)| git_dir.join(marker).exists())
        .map(|(_, outcome, message)| conclude(outcome, message))
}

fn would_overwrite(stderr: &str) -> bool {
    stderr.contains("would be overwritten")
}

/// The conclusion when `git <command>` could not be run to the end.
pub(super) fn did_not_finish(error: &RunError, command: &str, timeout: Duration) -> Conclusion {
    match error {
        RunError::Timeout => conclude(
            Outcome::ErrorTimeout,
            format!(
                "git {command} did not finish within {}",
                format_duration(timeout)
            ),
        ),
        RunError::Spawn(error) => {
            conclude(Outcome::ErrorGit, format!("could not run git: {error}"))
        }
    }
}

fn git_failed(command: &str, stderr: &str) -> Conclusion {
    conclude(
        Outcome::ErrorGit,
        format!("git {command} failed: {}", git_error_line(stderr)),
    )
}

/// The line of git's stderr that says what went wrong: the first `fatal:` or
/// `error:` line, else the last line that is not a hint.
pub(super) fn git_error_line(text: &str) -> String {
    let lines = || text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines()
        .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
        .or_else(|| lines().rfind(|line| !line.starts_with("hint:")))
        .unwrap_or("no details from git")
        .to_owned()
}

fn commits_text(count: u64) -> String {
    if count == 1 {
        "1 commit".to_owned()
    } else {
        format!("{count} commits")
    }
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
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn remote_head_is_read_from_the_symref_line() {
        let output = "ref: refs/heads/trunk\tHEAD\n1234abcd\tHEAD\n";
        assert_eq!(parse_remote_head(output).as_deref(), Some("trunk"));
        // A remote that is itself a clone also lists its remotes' HEADs.
        let output =
            "ref: refs/heads/old\trefs/remotes/upstream/HEAD\nref: refs/heads/main\tHEAD\n";
        assert_eq!(parse_remote_head(output).as_deref(), Some("main"));
    }

    #[test]
    fn remote_head_is_none_without_a_symref() {
        assert_eq!(parse_remote_head("1234abcd\tHEAD\n"), None);
        assert_eq!(parse_remote_head(""), None);
    }

    type Response = Result<Output, RunError>;

    /// A git that answers from a script and records every command it gets.
    struct FakeGit<F> {
        respond: F,
        log: Mutex<Vec<String>>,
    }

    impl<F: Fn(&str) -> Option<Response> + Sync> FakeGit<F> {
        /// `respond` answers the commands a test cares about. Every other
        /// command gets the answer of a repo on `main` that is 2 commits
        /// behind, with a local edit the incoming commits touch.
        fn new(respond: F) -> Self {
            Self {
                respond,
                log: Mutex::new(Vec::new()),
            }
        }

        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    impl<F: Fn(&str) -> Option<Response> + Sync> Git for FakeGit<F> {
        fn run(&self, _dir: &Path, args: &[&str]) -> Response {
            let command = args.join(" ");
            self.log.lock().unwrap().push(command.clone());
            (self.respond)(&command).unwrap_or_else(|| Ok(dirty_on_main(&command)))
        }
    }

    fn success(stdout: &str) -> Output {
        Output {
            success: true,
            stdout: stdout.to_owned(),
            stderr: String::new(),
        }
    }

    fn failure(stderr: &str) -> Output {
        Output {
            success: false,
            stdout: String::new(),
            stderr: stderr.to_owned(),
        }
    }

    fn dirty_on_main(command: &str) -> Output {
        match command {
            "remote" => success("origin\n"),
            "ls-remote --symref origin HEAD" => success("ref: refs/heads/main\tHEAD\n"),
            "rev-parse --absolute-git-dir" => success("/nonexistent/.git\n"),
            "rev-list --count refs/heads/main..refs/remotes/origin/main" => success("2\n"),
            "rev-list --count refs/remotes/origin/main..refs/heads/main" => success("0\n"),
            "worktree list --porcelain" => {
                success("worktree /repo\nHEAD 1234\nbranch refs/heads/main\n")
            }
            "symbolic-ref --quiet HEAD" => success("refs/heads/main\n"),
            "status --porcelain --untracked-files=no" | "status --porcelain" => {
                success(" M README\n")
            }
            "merge --ff-only --quiet refs/remotes/origin/main" => failure(
                "error: Your local changes to the following files would be overwritten by merge:\n",
            ),
            command if command.starts_with("rev-parse --verify") => success("1234\n"),
            _ => success(""),
        }
    }

    fn sync_one(git: &dyn Git, options: &Options) -> Conclusion {
        RepoSync {
            git,
            dir: Path::new("."),
            options,
        }
        .sync()
    }

    #[test]
    fn autostash_stops_when_stashing_fails() {
        let git = FakeGit::new(|command| {
            command
                .starts_with("stash push")
                .then(|| Ok(failure("fatal: cannot stash")))
        });
        let options = Options {
            when_blocked: WhenBlocked::Autostash,
            ..Options::default()
        };
        let conclusion = sync_one(&git, &options);
        assert_eq!(conclusion.outcome, Outcome::ErrorGit);
        assert!(git.log().last().unwrap().starts_with("stash push"));
    }

    #[test]
    fn autostash_failure_after_stashing_points_to_the_stash() {
        let merges = AtomicUsize::new(0);
        let git = FakeGit::new(|command| {
            (command.starts_with("merge") && merges.fetch_add(1, Ordering::Relaxed) == 1)
                .then_some(Err(RunError::Timeout))
        });
        let options = Options {
            when_blocked: WhenBlocked::Autostash,
            ..Options::default()
        };
        let conclusion = sync_one(&git, &options);
        assert_eq!(conclusion.outcome, Outcome::ErrorTimeout);
        assert!(
            conclusion
                .message
                .ends_with("; local edits were stashed: see `git stash list`"),
            "{}",
            conclusion.message
        );
        assert!(
            !git.log()
                .iter()
                .any(|command| command.starts_with("stash pop"))
        );
    }

    #[test]
    fn reset_failure_after_stashing_points_to_the_stash() {
        let git = FakeGit::new(|command| {
            command
                .starts_with("switch")
                .then(|| Ok(failure("fatal: cannot switch")))
        });
        let options = Options {
            when_blocked: WhenBlocked::Reset,
            ..Options::default()
        };
        let conclusion = sync_one(&git, &options);
        assert_eq!(conclusion.outcome, Outcome::ErrorGit);
        assert_eq!(
            conclusion.message,
            "git switch failed: fatal: cannot switch; edits and untracked files were stashed: see `git stash list`"
        );
    }

    #[test]
    fn spawn_failure_is_an_error_outcome() {
        struct Broken;
        impl Git for Broken {
            fn run(&self, _dir: &Path, _args: &[&str]) -> Result<Output, RunError> {
                Err(RunError::Spawn(io::Error::from(io::ErrorKind::NotFound)))
            }
        }
        let options = Options::default();
        let conclusion = RepoSync {
            git: &Broken,
            dir: Path::new("."),
            options: &options,
        }
        .sync();
        assert_eq!(conclusion.outcome, Outcome::ErrorGit);
        assert!(conclusion.message.starts_with("could not run git"));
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
