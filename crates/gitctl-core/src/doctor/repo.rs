//! Checking one repo on disk, and repairing it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::{CloneReport, Outcome};
use crate::discover::LocalRepo;
use crate::git::{DEFAULT_TIMEOUT, Git, did_not_finish_text, git_error_line, git_failed_text};
use crate::glob::Selection;
use crate::host_projects::{CloneState, Correction, NewName};
use crate::process::{Output, RunError};
use crate::remote_url::{RemoteId, with_path};
use crate::repo_path::{Availability, RepoPath, move_into_place};
use crate::source::Group;
use crate::warning::WarningCode;

/// Checks and repairs the repos of one root.
pub(super) struct RepoDoctor<'a> {
    pub(super) git: &'a dyn Git,
    pub(super) root: &'a Path,
    pub(super) group: Option<&'a Group>,
    /// What the config selects.
    pub(super) in_root: &'a Selection,
    pub(super) fix: bool,
    /// Held while a folder is moved, so that two repos cannot get the same path.
    pub(super) moving: Mutex<()>,
}

/// How a repo ended, and why.
pub(super) struct Conclusion {
    outcome: Outcome,
    message: String,
}

pub(super) fn conclude(outcome: Outcome, message: impl Into<String>) -> Conclusion {
    Conclusion {
        outcome,
        message: message.into(),
    }
}

/// The result of one step: `Err` when it ended the repo.
pub(super) type Step<T> = Result<T, Conclusion>;

/// What to do to repair a repo. All of it was checked to be safe.
struct Repair {
    /// Where to move it, if it is not there.
    target: Option<RepoPath>,
    /// Its linked worktrees to reconnect, where they are after the move.
    worktrees: Vec<PathBuf>,
    /// The new URL of `origin`, if it has an old name.
    new_url: Option<String>,
}

impl RepoDoctor<'_> {
    pub(super) fn check(&self, repo: &LocalRepo, state: Option<&CloneState>) -> CloneReport {
        let Conclusion { outcome, message } = match state {
            Some(CloneState {
                correction: Some(correction),
                ..
            }) => self
                .repair(repo, correction)
                .unwrap_or_else(|conclusion| conclusion),
            Some(CloneState {
                warning: Some(warning),
                ..
            }) => conclude(Outcome::NeedsAttention, advice(warning.code)),
            Some(CloneState {
                has_origin: false, ..
            }) => conclude(
                Outcome::NeedsAttention,
                "no remote named origin, add one or add the repo to exclude",
            ),
            _ => conclude(Outcome::Ok, ""),
        };
        let warning = state
            .and_then(|state| state.warning.clone())
            .filter(|_| outcome != Outcome::Fixed);
        CloneReport {
            repo: repo.relative_path.clone(),
            outcome,
            message,
            warnings: warning.into_iter().collect(),
        }
    }

    /// Repairs `repo`, or says how without [`Self::fix`].
    fn repair(&self, repo: &LocalRepo, correction: &Correction) -> Step<Conclusion> {
        let repair = self.plan(repo, correction)?;
        if self.fix {
            self.apply(repo, &repair)
        } else {
            Ok(conclude(Outcome::Fixable, repair.describe()))
        }
    }

    /// Finds out what to do, and whether all of it is safe. Changes nothing.
    fn plan(&self, repo: &LocalRepo, correction: &Correction) -> Step<Repair> {
        let renamed = correction.renamed.as_ref();
        // A folder in another case is the same one for the host, and for some disks.
        let is_in_place = correction.path.eq_ignore_ascii_case(&repo.relative_path);
        let (target, worktrees) = if is_in_place {
            (None, self.broken_worktrees(repo, renamed)?)
        } else {
            let target = self.free_path(&correction.path)?;
            let folder = self.root.join(target.as_str());
            (Some(target), self.worktrees_after_move(repo, &folder)?)
        };
        let new_url = renamed.map(|name| self.new_url(repo, name)).transpose()?;
        Ok(Repair {
            target,
            worktrees,
            new_url,
        })
    }

    /// Checks that a repo can be moved to `path`, which comes from the host.
    fn free_path(&self, path: &str) -> Step<RepoPath> {
        let target = RepoPath::new(path).map_err(|reason| {
            not_moved(&format!("the host gave no valid path for it, {reason}"))
        })?;
        if !self.in_root.selects(path) {
            return Err(not_moved(&format!(
                "the config leaves out {path}, change include or exclude first"
            )));
        }
        match target.availability(self.root) {
            Ok(Availability::Free) => Ok(target),
            Ok(Availability::Taken(reason)) => Err(not_moved(&format!(
                "{reason}, make place for it at {path} first"
            ))),
            Ok(Availability::Outside) => Err(not_moved(&format!(
                "{path} leads outside the root through a symbolic link"
            ))),
            Err(error) => Err(not_moved(&format!("cannot read {path}: {error}"))),
        }
    }

    /// The URL of `origin` with the new name, once git could read it.
    fn new_url(&self, repo: &LocalRepo, name: &NewName) -> Step<String> {
        let keys = r"^remote\.origin\.(url|pushurl)$";
        let config = self.run_checked(&repo.path, &["config", "--null", "--get-regexp", keys])?;
        let urls: Vec<_> = config
            .split('\0')
            .filter_map(|entry| entry.split_once('\n'))
            .collect();
        let [("remote.origin.url", url)] = urls[..] else {
            return Err(origin_not_updated("it has more than one URL"));
        };
        let url = with_path(url, &name.old, &name.new)
            .ok_or_else(|| origin_not_updated(&format!("it does not end in {}", name.old)))?;
        let args = ["ls-remote", "--quiet", "--", &url, "HEAD"];
        let output = self.run(&repo.path, &args)?;
        if !output.success {
            return Err(conclude(
                Outcome::NeedsAttention,
                format!(
                    "not repaired: git cannot read {}: {}",
                    RemoteId::of(&url),
                    git_error_line(&output.stderr)
                ),
            ));
        }
        Ok(url)
    }

    /// Does what `repair` says. If a step fails, the message has what was done before.
    fn apply(&self, repo: &LocalRepo, repair: &Repair) -> Step<Conclusion> {
        let mut done = Vec::new();
        let mut folder = repo.path.clone();
        if let Some(target) = &repair.target {
            folder = self.move_to(repo, target)?;
            done.push(format!("moved to {target}"));
        }
        if !repair.worktrees.is_empty() {
            self.reconnect(&folder, &repair.worktrees)
                .map_err(|failed| {
                    let next = if repair.new_url.is_some() {
                        "run doctor --fix again"
                    } else {
                        "run `git worktree repair <path>` in the repo for each worktree"
                    };
                    with_done(
                        &done,
                        conclude(failed.outcome, format!("{}, {next}", failed.message)),
                    )
                })?;
            done.push(format!("reconnected {}", worktrees_text(&repair.worktrees)));
        }
        if let Some(url) = &repair.new_url {
            self.run_checked(&folder, &["remote", "set-url", "origin", url])
                .map_err(|failed| with_done(&done, failed))?;
            done.push("updated origin".to_owned());
        }
        Ok(conclude(Outcome::Fixed, done.join(", ")))
    }

    /// Moves `repo` to `target`, and returns its new folder.
    fn move_to(&self, repo: &LocalRepo, target: &RepoPath) -> Step<PathBuf> {
        let _moving = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        // Another repo may have been moved there since the first look.
        self.free_path(target.as_str())?;
        let folder = self.root.join(target.as_str());
        let parent = folder.parent().unwrap_or(self.root);
        let moved = fs::create_dir_all(parent).and_then(|()| move_into_place(&repo.path, &folder));
        if let Err(error) = moved {
            self.remove_empty(parent);
            return Err(conclude(
                Outcome::ErrorMove,
                format!("cannot move it to {target}: {error}"),
            ));
        }
        if let Some(old_parent) = repo.path.parent() {
            self.remove_empty(old_parent);
        }
        Ok(folder)
    }

    /// Removes `folder` and those above it in the root, as long as they are empty.
    fn remove_empty(&self, folder: &Path) {
        for folder in folder.ancestors().take_while(|folder| *folder != self.root) {
            // Fails if there is something in it.
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
    }

    pub(super) fn run(&self, folder: &Path, args: &[&str]) -> Step<Output> {
        self.git.run(folder, args).map_err(|error| {
            let outcome = match error {
                RunError::Timeout => Outcome::ErrorTimeout,
                RunError::Spawn(_) => Outcome::ErrorGit,
            };
            conclude(
                outcome,
                did_not_finish_text(&error, args[0], DEFAULT_TIMEOUT),
            )
        })
    }

    /// Runs git and returns its stdout. A non-zero exit ends the repo.
    pub(super) fn run_checked(&self, folder: &Path, args: &[&str]) -> Step<String> {
        let output = self.run(folder, args)?;
        if output.success {
            Ok(output.stdout)
        } else {
            Err(conclude(
                Outcome::ErrorGit,
                git_failed_text(args[0], &output.stderr),
            ))
        }
    }
}

impl Repair {
    /// `would move to platform/api, reconnect 2 worktrees and update origin`.
    fn describe(&self) -> String {
        let steps: Vec<_> = [
            self.target
                .as_ref()
                .map(|target| format!("move to {target}")),
            (!self.worktrees.is_empty())
                .then(|| format!("reconnect {}", worktrees_text(&self.worktrees))),
            self.new_url.as_ref().map(|_| "update origin".to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect();
        match steps.split_last() {
            Some((last, [])) => format!("would {last}"),
            Some((last, others)) => format!("would {} and {last}", others.join(", ")),
            None => String::new(),
        }
    }
}

fn worktrees_text(worktrees: &[PathBuf]) -> String {
    match worktrees.len() {
        1 => "1 worktree".to_owned(),
        count => format!("{count} worktrees"),
    }
}

pub(super) fn not_moved(reason: &str) -> Conclusion {
    conclude(Outcome::NeedsAttention, format!("not moved: {reason}"))
}

fn origin_not_updated(reason: &str) -> Conclusion {
    conclude(
        Outcome::NeedsAttention,
        format!(
            "not repaired: origin cannot be updated, as {reason}. Do it with `git remote set-url`"
        ),
    )
}

/// `failed` with what was `done` before in its message.
fn with_done(done: &[String], failed: Conclusion) -> Conclusion {
    let mut parts = done.to_vec();
    parts.push(failed.message);
    conclude(failed.outcome, parts.join(", "))
}

/// What to do about a repo that cannot be repaired.
fn advice(warning: WarningCode) -> &'static str {
    match warning {
        WarningCode::Gone => "delete it if you do not need it, or check your access to it",
        WarningCode::Renamed | WarningCode::NotListed => {
            "move it out of the root or add it to exclude"
        }
        WarningCode::RemoteMismatch => "move it out of the root or correct its origin",
        WarningCode::Archived => "add its exact path to include to keep it, or to exclude",
        WarningCode::NotChecked => "run doctor again",
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    type Response = Result<Output, RunError>;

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

    /// A git that answers from a script and records every command it gets.
    struct FakeGit<F> {
        respond: F,
        log: Mutex<Vec<String>>,
        worktree: PathBuf,
    }

    impl<F: Fn(&str) -> Option<Response> + Sync> Git for FakeGit<F> {
        fn run(&self, _dir: &Path, args: &[&str]) -> Response {
            let command = args.join(" ");
            self.log.lock().unwrap().push(command.clone());
            (self.respond)(&command).unwrap_or_else(|| {
                Ok(match args[0] {
                    "config" => success("remote.origin.url\ngit@host:old.git\0"),
                    "worktree" if args[1] == "list" => success(&format!(
                        "worktree /repo\n\nworktree {}\n",
                        self.worktree.display()
                    )),
                    _ => success(""),
                })
            })
        }
    }

    /// The end of a repair, and what is left on disk.
    struct Repaired {
        code: &'static str,
        message: String,
        is_moved: bool,
        log: Vec<String>,
    }

    /// Repairs the clone `old`, which has a linked worktree beside it and belongs at
    /// `path`. `respond` answers the git commands a test cares about. The others work.
    fn repair(
        path: &str,
        is_renamed: bool,
        fix: bool,
        respond: impl Fn(&str) -> Option<Response> + Sync,
    ) -> Repaired {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let worktree = root.path().join("feature");
        for folder in [&old, &worktree] {
            fs::create_dir(folder).unwrap();
        }
        fs::write(worktree.join(".git"), "gitdir: /x\n").unwrap();
        let git = FakeGit {
            respond,
            log: Mutex::default(),
            worktree,
        };
        let doctor = RepoDoctor {
            git: &git,
            root: root.path(),
            group: None,
            in_root: &Selection::default(),
            fix,
            moving: Mutex::new(()),
        };
        let repo = LocalRepo {
            path: old.clone(),
            relative_path: "old".to_owned(),
        };
        let state = CloneState {
            correction: Some(Correction {
                path: path.to_owned(),
                renamed: is_renamed.then(|| NewName {
                    old: "old".to_owned(),
                    new: "new".to_owned(),
                }),
            }),
            ..CloneState::default()
        };
        let report = doctor.check(&repo, Some(&state));
        Repaired {
            code: report.outcome.code(),
            message: report
                .message
                .replace(&git.worktree.display().to_string(), "<worktree>"),
            is_moved: root.path().join("new").exists() && !old.exists(),
            log: git.log.into_inner().unwrap(),
        }
    }

    fn updates_origin(log: &[String]) -> bool {
        log.iter()
            .any(|command| command.starts_with("remote set-url"))
    }

    #[test]
    fn a_worktree_that_cannot_be_reconnected_is_an_error_that_says_what_was_done() {
        let git_fails = |command: &str| {
            command
                .starts_with("worktree repair")
                .then(|| Ok(failure("fatal: broken\n")))
        };
        let repaired = repair("new", true, true, git_fails);
        assert_eq!(repaired.code, "error:git");
        assert_eq!(
            repaired.message,
            "moved to new, git worktree failed: fatal: broken, run doctor --fix again"
        );
        assert!(repaired.is_moved);
        // Its old name is what the next run finds it by.
        assert!(!updates_origin(&repaired.log));

        let repaired = repair("new", false, true, git_fails);
        assert_eq!(
            repaired.message,
            "moved to new, git worktree failed: fatal: broken, run `git worktree repair <path>` in the repo for each worktree"
        );
    }

    #[test]
    fn git_is_not_trusted_to_have_reconnected_a_worktree() {
        let repaired = repair("new", true, true, |command| {
            command.starts_with("rev-parse").then(|| Ok(failure("")))
        });
        assert_eq!(repaired.code, "error:git");
        assert_eq!(
            repaired.message,
            "moved to new, git could not reconnect <worktree>, run doctor --fix again"
        );
        assert!(!updates_origin(&repaired.log));
    }

    #[test]
    fn an_origin_that_was_not_updated_is_an_error_that_says_what_was_done() {
        let repaired = repair("new", true, true, |command| {
            command
                .starts_with("remote set-url")
                .then_some(Err(RunError::Timeout))
        });
        assert_eq!(repaired.code, "error:timeout");
        assert_eq!(
            repaired.message,
            "moved to new, reconnected 1 worktree, git remote did not finish within 5m"
        );
        assert!(repaired.is_moved);
    }

    #[test]
    fn nothing_is_moved_if_git_fails_before() {
        let repaired = repair("new", true, true, |command| {
            command
                .starts_with("worktree list")
                .then(|| Err(RunError::Spawn(io::Error::other("no git"))))
        });
        assert_eq!(repaired.code, "error:git");
        assert_eq!(repaired.message, "could not run git: no git");
        assert!(!repaired.is_moved);
        assert_eq!(repaired.log.len(), 1);
    }

    #[test]
    fn only_what_is_needed_would_be_done() {
        let repaired = repair("old", true, false, |_| None);
        assert_eq!(repaired.code, "fixable");
        assert_eq!(repaired.message, "would update origin");

        // Deleted by the user, so it is not for doctor to reconnect.
        let repaired = repair("old", true, false, |command| {
            command
                .starts_with("worktree list")
                .then(|| Ok(success("worktree /repo\n\nworktree /nonexistent/gone\n")))
        });
        assert_eq!(repaired.message, "would update origin");
    }
}
