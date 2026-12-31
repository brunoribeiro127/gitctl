//! Finding the work in a clone that is nowhere else.

use std::fs;
use std::path::{Path, PathBuf};

use super::Outcome;
use super::unpushed::{HostCheck, Place, Unpushed, describe_commits};
use crate::git::{DEFAULT_TIMEOUT, Git, did_not_finish_text, git_failed_text};
use crate::operation::Operation;
use crate::process::RunError;

/// How many files or folders a message names.
const SHOWN: usize = 10;

/// What a clone has that would be lost with it.
#[derive(Debug)]
pub(super) struct LocalWork {
    operation: Option<Operation>,
    edited: usize,
    /// Edits that `git status` does not show.
    unseen_edits: usize,
    untracked: usize,
    stashes: usize,
    /// Other repos inside its folder, by path.
    repos_inside: Vec<String>,
    commits: Vec<Unpushed>,
    /// Files and folders that git ignores. They do not count as work.
    ignored: Vec<String>,
    pub(super) host_check: HostCheck,
}

/// Why a clone could not be read.
#[derive(Debug)]
pub(super) struct Failure {
    pub(super) outcome: Outcome,
    pub(super) message: String,
}

pub(super) type Step<T> = Result<T, Failure>;

pub(super) fn git_failure(message: impl Into<String>) -> Failure {
    Failure {
        outcome: Outcome::ErrorGit,
        message: message.into(),
    }
}

impl LocalWork {
    pub(super) fn is_any(&self) -> bool {
        self.operation.is_some()
            || self.edited + self.unseen_edits + self.untracked + self.stashes > 0
            || !self.repos_inside.is_empty()
            || !self.commits.is_empty()
    }

    pub(super) fn has_branch_commits(&self) -> bool {
        self.commits
            .iter()
            .any(|unpushed| matches!(unpushed.place, Place::Branch(_)))
    }

    /// All that was found, one text for each kind.
    pub(super) fn describe(&self) -> Vec<String> {
        let count = |count: usize, what: &str| (count > 0).then(|| format!("{count} {what}"));
        let stashes = if self.stashes == 1 {
            "stash"
        } else {
            "stashes"
        };
        [
            self.operation
                .map(|operation| format!("{} in progress", operation.name())),
            count(self.edited, "edited"),
            count(self.unseen_edits, "edited but hidden from git status"),
            count(self.untracked, "untracked"),
            count(self.stashes, stashes),
            list("other repos inside: ", &self.repos_inside),
            describe_commits(&self.commits),
            match &self.host_check {
                HostCheck::Done => None,
                HostCheck::NoOrigin => Some("no remote named origin".to_owned()),
                HostCheck::NoAnswer(why) => Some(why.clone()),
            },
            list("ignored files: ", &self.ignored),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// `ignored files: .env, target/ and 3 more`.
fn list(start: &str, names: &[String]) -> Option<String> {
    let shown = names.get(..SHOWN).unwrap_or(names).join(", ");
    let more = match names.len().saturating_sub(SHOWN) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    (!names.is_empty()).then(|| format!("{start}{shown}{more}"))
}

/// Reads one clone.
pub(super) struct Reader<'a> {
    pub(super) git: &'a dyn Git,
    pub(super) folder: &'a Path,
}

/// What `git status` says.
#[derive(Debug, Default, PartialEq, Eq)]
struct WorkingTree {
    /// The current commit, if no branch is checked out.
    detached_at: Option<String>,
    edited: usize,
    untracked: usize,
    /// Files before folders, as those are more often made by hand.
    ignored: Vec<String>,
}

impl Reader<'_> {
    /// Finds the work in the clone. If its repo `is_gone` from the host, what was last
    /// fetched tells what the host had. `worktrees` are the
    /// canonical paths of its linked worktrees.
    pub(super) fn read(&self, is_gone: bool, worktrees: &[PathBuf]) -> Step<LocalWork> {
        self.check_git_folder()?;
        let tree = parse_status(&self.run(&[
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=normal",
            "--ignored=traditional",
            "--ignore-submodules=none",
        ])?);
        let stashes = self.run(&["stash", "list"])?.lines().count();
        let places = self.places(tree.detached_at)?;
        let (commits, host_check) = self.unpushed(&places, is_gone)?;
        Ok(LocalWork {
            operation: Operation::in_progress(&self.folder.join(".git")),
            edited: tree.edited,
            unseen_edits: self.count_unseen_edits()?,
            untracked: tree.untracked,
            stashes,
            repos_inside: self.repos_inside(worktrees),
            commits,
            ignored: tree.ignored,
            host_check,
        })
    }

    /// Checks that git reads this clone. If its `.git` folder is damaged, git goes on to
    /// the folders above it, and can find another repo there.
    fn check_git_folder(&self) -> Step<()> {
        let folder = self.run(&["rev-parse", "--git-dir"])?;
        if folder.trim_end() == ".git" {
            Ok(())
        } else {
            Err(git_failure("its .git folder is damaged"))
        }
    }

    /// The repos inside the folder, such as submodules, without the linked worktrees.
    fn repos_inside(&self, worktrees: &[PathBuf]) -> Vec<String> {
        let mut found = Vec::new();
        let mut pending = vec![self.folder.to_path_buf()];
        while let Some(folder) = pending.pop() {
            // A folder that cannot be read cannot be deleted either, which is an error then.
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
                if !is_folder || entry.file_name() == ".git" {
                    continue;
                }
                let path = entry.path();
                if fs::symlink_metadata(path.join(".git")).is_err() {
                    pending.push(path);
                } else if path
                    .canonicalize()
                    .map_or(true, |real| !worktrees.contains(&real))
                {
                    found.push(self.shown(&path));
                }
            }
        }
        // git keeps the commits of a submodule here after its folder is gone.
        let modules = fs::read_dir(self.folder.join(".git/modules"));
        if found.is_empty() && modules.is_ok_and(|mut entries| entries.next().is_some()) {
            found.push(".git/modules".to_owned());
        }
        found.sort();
        found
    }

    /// The path in the clone, as a message has it.
    fn shown(&self, path: &Path) -> String {
        let path = path.strip_prefix(self.folder).unwrap_or(path);
        let path = path.to_string_lossy().replace(char::is_control, "?");
        if cfg!(windows) {
            path.replace('\\', "/")
        } else {
            path
        }
    }

    /// Runs git and returns its stdout. A non-zero exit is a failure.
    pub(super) fn run(&self, args: &[&str]) -> Step<String> {
        // Names as they are, and no locks to save what git learned, which disturb others.
        let mut all = vec!["--no-optional-locks", "-c", "core.quotePath=false"];
        all.extend(args);
        let output = self.git.run(self.folder, &all).map_err(|error| Failure {
            outcome: match error {
                RunError::Timeout => Outcome::ErrorTimeout,
                RunError::Spawn(_) => Outcome::ErrorGit,
            },
            message: did_not_finish_text(&error, args[0], DEFAULT_TIMEOUT),
        })?;
        if output.success {
            Ok(output.stdout)
        } else {
            Err(git_failure(git_failed_text(args[0], &output.stderr)))
        }
    }
}

/// Reads `git status --porcelain=v2 --branch --ignored`.
fn parse_status(output: &str) -> WorkingTree {
    let mut tree = WorkingTree::default();
    let mut commit = None;
    for line in output.lines() {
        if let Some(object) = line.strip_prefix("# branch.oid ") {
            commit = (object != "(initial)").then(|| object.to_owned());
        } else if line == "# branch.head (detached)" {
            tree.detached_at = commit.take();
        } else if line.starts_with("? ") {
            tree.untracked += 1;
        } else if let Some(path) = line.strip_prefix("! ") {
            tree.ignored.push(path.to_owned());
        } else if !line.starts_with('#') {
            tree.edited += 1;
        }
    }
    tree.ignored.sort_by_key(|path| path.ends_with('/'));
    tree
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;
    use crate::process::Output;

    pub(in crate::clean) type Ran = Result<Output, RunError>;

    /// Answers with the function, which gets the arguments that matter.
    pub(in crate::clean) struct FakeGit<F>(pub(in crate::clean) F);

    impl<F: Fn(&[&str]) -> Ran + Sync> Git for FakeGit<F> {
        fn run(&self, _dir: &Path, args: &[&str]) -> Ran {
            (self.0)(match args {
                ["--no-optional-locks", "-c", _, args @ ..] | args => args,
            })
        }
    }

    pub(in crate::clean) fn exited(success: bool, stdout: &str, stderr: &str) -> Output {
        Output {
            success,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::testing::{FakeGit, Ran, exited};
    use super::*;
    use crate::process::Output;

    /// A clone where `wip` has one commit that the host has on no branch the clone knows.
    fn usual(args: &[&str]) -> Output {
        let stdout = match args {
            ["rev-parse", ..] => ".git\n",
            ["for-each-ref", .., "refs/tags"] => "refs/heads/wip\0\0commit\0ab\0\n",
            ["for-each-ref", ..] => "12\n",
            ["ls-remote", ..] => "34\trefs/heads/main\n",
            ["rev-list", ..] => "1\n",
            ["config", ..] => "remote.origin.url\ngit@gitlab.com:acme/api.git\0",
            _ => "",
        };
        exited(true, stdout, "")
    }

    /// Reads that clone, where `command` ends with `result`.
    fn read_with(
        command: &'static str,
        is_gone: bool,
        result: impl Fn() -> Ran + Sync,
    ) -> Step<LocalWork> {
        let folder = tempfile::tempdir().unwrap();
        let git = FakeGit(|args: &[&str]| {
            if args[0] == command {
                result()
            } else {
                Ok(usual(args))
            }
        });
        let reader = Reader {
            git: &git,
            folder: folder.path(),
        };
        reader.read(is_gone, &[])
    }

    #[test]
    fn a_clone_that_git_cannot_read_is_a_failure() {
        for command in [
            "rev-parse",
            "status",
            "ls-files",
            "stash",
            "for-each-ref",
            "rev-list",
        ] {
            let failure = read_with(command, false, || Err(RunError::Timeout)).unwrap_err();
            assert_eq!(failure.outcome, Outcome::ErrorTimeout, "{command}");
            assert!(failure.message.contains(command), "{}", failure.message);

            let failed = || Ok(exited(false, "", "fatal: bad object\n"));
            let failure = read_with(command, false, failed).unwrap_err();
            assert_eq!(failure.outcome, Outcome::ErrorGit, "{command}");
            assert!(failure.message.contains("bad object"), "{command}");
        }
        let failure = read_with("rev-list", false, || Ok(exited(true, "many\n", ""))).unwrap_err();
        assert_eq!(
            failure.message,
            "unexpected output from git rev-list: many\n"
        );
        for command in ["status", "ls-remote"] {
            let not_run = || Err(RunError::Spawn(io::ErrorKind::NotFound.into()));
            let failure = read_with(command, false, not_run).unwrap_err();
            assert_eq!(failure.outcome, Outcome::ErrorGit, "{command}");
        }
    }

    #[test]
    fn a_host_that_does_not_answer_is_not_a_failure() {
        for command in ["ls-remote", "fetch"] {
            let work = read_with(command, false, || Err(RunError::Timeout)).unwrap();
            let why = format!("git {command} did not finish within 5m");
            assert_eq!(work.host_check, HostCheck::NoAnswer(why));

            let failed = || Ok(exited(false, "", "fatal: no access\n"));
            let work = read_with(command, false, failed).unwrap();
            let HostCheck::NoAnswer(why) = &work.host_check else {
                panic!("{:?}", work.host_check);
            };
            assert!(why.starts_with("origin gave no answer: "), "{why}");
            assert!(why.contains("no access"), "{why}");
            assert!(work.has_branch_commits());
        }
        // For a repo that is gone, no answer is what to expect.
        let failed = || Ok(exited(false, "", "fatal: not found\n"));
        let work = read_with("ls-remote", true, failed).unwrap();
        assert_eq!(work.host_check, HostCheck::Done);
        assert!(work.has_branch_commits());
    }

    #[test]
    fn status_is_read() {
        let output = "# branch.oid 12ab\n\
                      # branch.head (detached)\n\
                      1 .M N... 100644 100644 100644 12 12 a file\n\
                      2 R. N... 100644 100644 100644 12 12 R100 new\told\n\
                      u UU N... 100644 100644 100644 100644 12 12 12 both\n\
                      ? new.txt\n\
                      ! target/\n\
                      ! .env\n";
        let expected = WorkingTree {
            detached_at: Some("12ab".to_owned()),
            edited: 3,
            untracked: 1,
            ignored: vec![".env".to_owned(), "target/".to_owned()],
        };
        assert_eq!(parse_status(output), expected);
        let empty = "# branch.oid (initial)\n# branch.head main\n";
        assert_eq!(parse_status(empty), WorkingTree::default());
    }

    #[test]
    fn only_some_files_are_named() {
        let names: Vec<_> = (0..12).map(|n| n.to_string()).collect();
        let shown = "files: 0, 1, 2, 3, 4, 5, 6, 7, 8, 9";
        assert_eq!(list("files: ", &names[..10]).unwrap(), shown);
        assert_eq!(
            list("files: ", &names).unwrap(),
            format!("{shown} and 2 more")
        );
        assert_eq!(list("files: ", &[]), None);
    }
}
