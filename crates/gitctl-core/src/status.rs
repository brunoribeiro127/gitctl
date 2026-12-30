//! The state of the repos on disk, read without the network (spec 007).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::discover::{LocalRepo, find_repos};
use crate::git::{DEFAULT_TIMEOUT, Git, SystemGit, did_not_finish_text, git_error_line};
use crate::glob::RepoFilter;
use crate::operation::Operation;
use crate::parallel::{DEFAULT_JOBS, in_parallel};

/// The state of a repo: the first that applies, in this order. Codes are part
/// of the output contract (P-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum State {
    /// A rebase is in progress.
    Rebasing,
    /// A merge is in progress.
    Merging,
    /// A cherry-pick is in progress.
    CherryPicking,
    /// A revert is in progress.
    Reverting,
    /// A bisect is in progress.
    Bisecting,
    /// Tracked files have local edits.
    Dirty,
    /// No branch is checked out.
    Detached,
    /// A branch other than the default one is checked out.
    OffDefault,
    /// The current branch has commits that `origin` does not.
    Unpushed,
    /// The default branch is behind `origin`.
    Behind,
    /// None of the others.
    Clean,
    /// The repo cannot be read.
    ErrorGit,
}

impl State {
    /// The stable code shown to users and scripts, e.g. `off-default`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Rebasing => "rebasing",
            Self::Merging => "merging",
            Self::CherryPicking => "cherry-picking",
            Self::Reverting => "reverting",
            Self::Bisecting => "bisecting",
            Self::Dirty => "dirty",
            Self::Detached => "detached",
            Self::OffDefault => "off-default",
            Self::Unpushed => "unpushed",
            Self::Behind => "behind",
            Self::Clean => "clean",
            Self::ErrorGit => "error:git",
        }
    }

    /// Whether the repo could not be read, which makes the run fail.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(self, Self::ErrorGit)
    }
}

/// The state of one repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoStatus {
    /// Path of the repo relative to the starting folder, `.` for the folder
    /// itself.
    pub repo: String,
    /// Its state.
    pub state: State,
    /// The branch and what else there is to know, or why it cannot be read.
    pub message: String,
    /// What the state and message are based on.
    pub facts: Facts,
}

/// What is known about a repo. `None` means not known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The current branch. `None` also when no branch is checked out.
    pub branch: Option<String>,
    /// The default branch, as the host said at the last sync or clone.
    pub default_branch: Option<String>,
    /// How many tracked files have local edits.
    pub edited: Option<u64>,
    /// How many files, or folders of them, git does not track.
    pub untracked: Option<u64>,
    /// How many commits of the current branch are on no branch of `origin`.
    pub unpushed: Option<u64>,
    /// How many commits of `origin` the default branch lacks.
    pub behind: Option<u64>,
}

/// Reads the state of every repo at or below `start` that `filter` selects,
/// sorted by path.
///
/// # Errors
///
/// Returns an error if `start` cannot be read.
pub fn status(start: &Path, filter: &RepoFilter) -> io::Result<Vec<RepoStatus>> {
    let repos: Vec<LocalRepo> = find_repos(start)?
        .repos
        .into_iter()
        .filter(|repo| filter.selects(&repo.relative_path))
        .collect();
    let git = SystemGit::new(DEFAULT_TIMEOUT);
    Ok(in_parallel(&repos, DEFAULT_JOBS, |repo| {
        status_of(&git, repo)
    }))
}

fn status_of(git: &dyn Git, repo: &LocalRepo) -> RepoStatus {
    let reader = Reader {
        git,
        dir: &repo.path,
    };
    let (state, message, facts) = reader
        .read()
        .unwrap_or_else(|error| (State::ErrorGit, error, Facts::default()));
    RepoStatus {
        repo: repo.relative_path.clone(),
        state,
        message,
        facts,
    }
}

/// Reads one repo. The error of each step is the message for the user.
struct Reader<'a> {
    git: &'a dyn Git,
    dir: &'a Path,
}

impl Reader<'_> {
    fn read(&self) -> Result<(State, String, Facts), String> {
        let git_dir = self.dir.join(".git");
        let operation = Operation::in_progress(&git_dir);
        let tree = parse_working_tree(&self.run(&[
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=normal",
        ])?);
        // A rebase and a bisect work without a branch, and return to it.
        let branch = tree.branch.clone().or_else(|| match operation {
            Some(Operation::Rebase | Operation::Bisect) => branch_to_return_to(&git_dir),
            _ => None,
        });
        let refs = parse_refs(&self.run(&[
            "for-each-ref",
            "--format=%(refname) %(objectname) %(symref)",
            "refs/heads",
            "refs/remotes/origin",
        ])?);
        let unpushed = match &tree.commit {
            // Counting takes another git, so it is left for when there may be some.
            Some(commit) if !refs.is_on_origin(commit) => {
                self.count(&["HEAD", "--not", "--remotes=origin"])?
            }
            _ => 0,
        };
        let default_branch = refs.default_branch;
        let behind = match &default_branch {
            Some(name) => {
                let local = format!("refs/heads/{name}");
                let remote = format!("refs/remotes/origin/{name}");
                match refs.commits.get(&local) {
                    None => None,
                    Some(commit) if refs.commits.get(&remote) == Some(commit) => Some(0),
                    Some(_) => Some(self.count(&[&format!("{local}..{remote}")])?),
                }
            }
            None => None,
        };
        let facts = Facts {
            branch,
            default_branch,
            edited: Some(tree.edited),
            untracked: Some(tree.untracked),
            unpushed: Some(unpushed),
            behind,
        };

        let mut message = describe(&facts, tree.commit.as_deref());
        if facts.default_branch.is_none() {
            let has_origin = self.run(&["remote"])?.lines().any(|name| name == "origin");
            message.push_str(if has_origin {
                ", default branch not known"
            } else {
                ", no remote named origin"
            });
        }
        Ok((state_of(operation, &facts), message, facts))
    }

    fn count(&self, commits: &[&str]) -> Result<u64, String> {
        let mut args = vec!["rev-list", "--count"];
        args.extend(commits);
        let output = self.run(&args)?;
        output
            .trim()
            .parse()
            .map_err(|_| format!("unexpected output from git rev-list: {output}"))
    }

    /// Runs git and returns its stdout, without the locks git takes to save what
    /// it learned, so that a sync or a commit at the same time is not disturbed.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let command = args[0];
        let mut all = vec!["--no-optional-locks"];
        all.extend(args);
        let output = self
            .git
            .run(self.dir, &all)
            .map_err(|error| did_not_finish_text(&error, command, DEFAULT_TIMEOUT))?;
        if output.success {
            Ok(output.stdout)
        } else {
            let reason = git_error_line(&output.stderr);
            Err(format!("git {command} failed: {reason}"))
        }
    }
}

/// The branches of a repo and of its `origin`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Refs {
    /// The branch that `origin/HEAD` points at. git leaves it out when that
    /// branch is gone.
    default_branch: Option<String>,
    /// The commit of each, by full name.
    commits: HashMap<String, String>,
}

impl Refs {
    /// Whether a branch of `origin` is at `commit`.
    fn is_on_origin(&self, commit: &str) -> bool {
        self.commits
            .iter()
            .any(|(name, at)| name.starts_with("refs/remotes/") && at == commit)
    }
}

/// Reads lines of a name, a commit and, for `origin/HEAD`, what it points at.
fn parse_refs(output: &str) -> Refs {
    let mut refs = Refs::default();
    for line in output.lines() {
        let mut parts = line.split(' ');
        let (Some(name), Some(commit)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name == "refs/remotes/origin/HEAD" {
            refs.default_branch = parts
                .next()
                .and_then(|target| target.strip_prefix("refs/remotes/origin/"))
                .map(str::to_owned);
        }
        refs.commits.insert(name.to_owned(), commit.to_owned());
    }
    refs
}

/// What `git status --porcelain=v2 --branch` says.
#[derive(Debug, Default, PartialEq, Eq)]
struct WorkingTree {
    /// `None` without a branch.
    branch: Option<String>,
    /// `None` before the first commit.
    commit: Option<String>,
    edited: u64,
    untracked: u64,
}

fn parse_working_tree(output: &str) -> WorkingTree {
    let mut tree = WorkingTree::default();
    for line in output.lines() {
        if let Some(name) = line.strip_prefix("# branch.head ") {
            tree.branch = (name != "(detached)").then(|| name.to_owned());
        } else if let Some(commit) = line.strip_prefix("# branch.oid ") {
            tree.commit = (commit != "(initial)").then(|| commit.to_owned());
        } else if line.starts_with("? ") {
            tree.untracked += 1;
        } else if !line.starts_with('#') {
            tree.edited += 1;
        }
    }
    tree
}

/// The branch that a rebase or bisect started from.
fn branch_to_return_to(git_dir: &Path) -> Option<String> {
    [
        "rebase-merge/head-name",
        "rebase-apply/head-name",
        "BISECT_START",
    ]
    .iter()
    .find_map(|file| fs::read_to_string(git_dir.join(file)).ok())
    .map(|name| {
        let name = name.trim();
        name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
    })
}

fn state_of(operation: Option<Operation>, facts: &Facts) -> State {
    let some = |count: Option<u64>| count.is_some_and(|count| count > 0);
    match operation {
        Some(Operation::Rebase) => State::Rebasing,
        Some(Operation::Merge) => State::Merging,
        Some(Operation::CherryPick) => State::CherryPicking,
        Some(Operation::Revert) => State::Reverting,
        Some(Operation::Bisect) => State::Bisecting,
        None if some(facts.edited) => State::Dirty,
        None if facts.branch.is_none() => State::Detached,
        None if facts.default_branch.is_some() && facts.branch != facts.default_branch => {
            State::OffDefault
        }
        None if some(facts.unpushed) => State::Unpushed,
        None if some(facts.behind) => State::Behind,
        None => State::Clean,
    }
}

/// `feature-y, 2 edited, 1 untracked, main 4 behind`.
fn describe(facts: &Facts, commit: Option<&str>) -> String {
    let mut parts = vec![match (&facts.branch, commit) {
        (Some(branch), _) => branch.clone(),
        (None, Some(commit)) => format!("at {}", commit.get(..7).unwrap_or(commit)),
        (None, None) => "no branch".to_owned(),
    }];
    let behind = match &facts.default_branch {
        Some(name) if facts.default_branch != facts.branch => format!("{name} "),
        _ => String::new(),
    };
    for (count, before, what) in [
        (facts.edited, "", "edited"),
        (facts.untracked, "", "untracked"),
        (facts.unpushed, "", "unpushed"),
        (facts.behind, behind.as_str(), "behind"),
    ] {
        if let Some(count) = count.filter(|count| *count > 0) {
            parts.push(format!("{before}{count} {what}"));
        }
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{Output, RunError};

    #[test]
    fn the_working_tree_is_read_from_porcelain_output() {
        let output = "# branch.oid 1234567890\n# branch.head main\n# branch.ab +1 -2\n\
             1 .M N... 100644 100644 100644 a a README\n\
             2 R. N... 100644 100644 100644 a a R100 new\told\n\
             u UU N... 100644 100644 100644 100644 a a a both\n\
             ? notes.txt\n";
        assert_eq!(
            parse_working_tree(output),
            WorkingTree {
                branch: Some("main".to_owned()),
                commit: Some("1234567890".to_owned()),
                edited: 3,
                untracked: 1,
            }
        );
        assert_eq!(
            parse_working_tree("# branch.oid (initial)\n# branch.head (detached)\n"),
            WorkingTree::default()
        );
    }

    #[test]
    fn a_git_that_does_not_run_or_answers_oddly_is_an_error() {
        struct Fake(fn(&str) -> Result<Output, RunError>);
        impl Git for Fake {
            fn run(&self, _dir: &Path, args: &[&str]) -> Result<Output, RunError> {
                (self.0)(args[1])
            }
        }
        let repo = LocalRepo {
            relative_path: "web".to_owned(),
            path: "/nonexistent/web".into(),
        };
        let status = status_of(&Fake(|_| Err(RunError::Timeout)), &repo);
        assert_eq!(status.state, State::ErrorGit);
        assert_eq!(status.message, "git status did not finish within 5m");
        assert_eq!(status.facts, Facts::default());

        let status = status_of(
            &Fake(|command| {
                Ok(Output {
                    success: true,
                    stdout: match command {
                        "status" => "# branch.oid 1234\n# branch.head main\n",
                        _ => "odd",
                    }
                    .to_owned(),
                    stderr: String::new(),
                })
            }),
            &repo,
        );
        assert_eq!(status.state, State::ErrorGit);
        assert_eq!(status.message, "unexpected output from git rev-list: odd");
    }
}
