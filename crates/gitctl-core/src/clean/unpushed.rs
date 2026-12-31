//! Finding the commits in a clone that its host does not have.

use std::collections::HashSet;

use super::PER_COMMAND;
use super::local_work::{Reader, Step, git_failure};
use crate::git::{DEFAULT_TIMEOUT, did_not_finish_text, git_error_line};
use crate::process::RunError;
use crate::remote_url::Origin;

/// Whether the commits were compared with what `origin` has.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum HostCheck {
    /// With what it has now or, if its repo is gone, what it had at the last fetch.
    Done,
    NoOrigin,
    /// It gave no answer. Holds why.
    NoAnswer(String),
}

/// Commits that `origin` does not have.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unpushed {
    pub(super) place: Place,
    count: usize,
}

/// Where a commit is in the clone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Branch(String),
    Tag(String),
    /// Checked out without a branch.
    Detached,
}

/// A branch or tag of `origin`.
#[derive(Debug, PartialEq, Eq)]
struct RemoteRef {
    commit: String,
    name: String,
}

impl RemoteRef {
    fn is_branch(&self) -> bool {
        self.name.starts_with("refs/heads/")
    }
}

/// What the host answered, or why it did not.
type Answer<T> = Result<T, String>;

impl Reader<'_> {
    /// Where commits are in the clone: its branches, its tags, and the current commit
    /// if it is `detached_at` one.
    pub(super) fn places(&self, detached_at: Option<String>) -> Step<Vec<(Place, String)>> {
        let mut places = parse_local_refs(&self.run(&[
            "for-each-ref",
            "--format=%(refname)%00%(symref)%00%(objecttype)%00%(objectname)%00%(*objectname)",
            "refs/heads",
            "refs/tags",
        ])?);
        places.extend(detached_at.map(|commit| (Place::Detached, commit)));
        Ok(places)
    }

    /// Which of `places` have commits that `origin` does not have.
    pub(super) fn unpushed(
        &self,
        places: &[(Place, String)],
        is_gone: bool,
    ) -> Step<(Vec<Unpushed>, HostCheck)> {
        if Origin::read(self.git, self.folder).is_none() {
            return Ok((self.places_not_in(&[], places)?, HostCheck::NoOrigin));
        }
        let fetched = self.last_fetched()?;
        let on_host = match self.ask_origin()? {
            Ok(on_host) => on_host,
            Err(_) if is_gone => {
                return Ok((self.places_not_in(&fetched, places)?, HostCheck::Done));
            }
            Err(why) => {
                return Ok((
                    self.places_not_in(&fetched, places)?,
                    HostCheck::NoAnswer(why),
                ));
            }
        };
        let tips: Vec<_> = on_host.iter().map(|tip| tip.commit.clone()).collect();
        let unpushed = self.places_not_in(&tips, places)?;
        if unpushed.is_empty() {
            return Ok((unpushed, HostCheck::Done));
        }
        // They can be part of what others pushed since the last fetch.
        let new: Vec<_> = on_host
            .iter()
            .filter(|tip| tip.is_branch() && !fetched.contains(&tip.commit))
            .map(|tip| tip.name.as_str())
            .collect();
        Ok(match self.fetch_commits(&new)? {
            Ok(()) => (self.places_not_in(&tips, places)?, HostCheck::Done),
            Err(why) => (unpushed, HostCheck::NoAnswer(why)),
        })
    }

    /// Asks `origin` for its branches and tags.
    fn ask_origin(&self) -> Step<Answer<Vec<RemoteRef>>> {
        let args = ["ls-remote", "--quiet", "--heads", "--tags", "origin"];
        Ok(self.ask(&args)?.map(|output| parse_remote_refs(&output)))
    }

    /// Gets the commits of these branches of `origin`. It changes no branch, not even
    /// those that say what was last fetched.
    fn fetch_commits(&self, branches: &[&str]) -> Step<Answer<()>> {
        for branches in branches.chunks(PER_COMMAND) {
            let mut args = vec![
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-prune",
                "--no-write-fetch-head",
                "--no-auto-gc",
                "--no-recurse-submodules",
                "--refmap=",
                "origin",
            ];
            args.extend(branches);
            if let Err(why) = self.ask(&args)? {
                return Ok(Err(why));
            }
        }
        Ok(Ok(()))
    }

    /// Runs a git command that needs the host.
    fn ask(&self, args: &[&str]) -> Step<Answer<String>> {
        match self.git.run(self.folder, args) {
            Ok(output) if output.success => Ok(Ok(output.stdout)),
            Ok(output) => {
                let why = git_error_line(&output.stderr);
                Ok(Err(format!("origin gave no answer: {why}")))
            }
            Err(error) => {
                let message = did_not_finish_text(&error, args[0], DEFAULT_TIMEOUT);
                match error {
                    RunError::Timeout => Ok(Err(message)),
                    RunError::Spawn(_) => Err(git_failure(message)),
                }
            }
        }
    }

    /// The commits that the branches of `origin` had at the last fetch.
    fn last_fetched(&self) -> Step<Vec<String>> {
        let format = "--format=%(objectname)";
        let commits = self.run(&["for-each-ref", format, "refs/remotes/origin"])?;
        Ok(commits.lines().map(str::to_owned).collect())
    }

    /// Those of `places` with commits that none of `tips` has.
    fn places_not_in(&self, tips: &[String], places: &[(Place, String)]) -> Step<Vec<Unpushed>> {
        let known: HashSet<_> = tips.iter().collect();
        let mut unpushed = Vec::new();
        for (place, commit) in places {
            if known.contains(commit) {
                continue;
            }
            let count = self.count_not_in(tips, commit)?;
            if count > 0 {
                let place = place.clone();
                unpushed.push(Unpushed { place, count });
            }
        }
        Ok(unpushed)
    }

    /// How many commits up to `commit` none of `tips` has. With many tips it can be too
    /// high, but it is 0 exactly if one of them has all.
    fn count_not_in(&self, tips: &[String], commit: &str) -> Step<usize> {
        let mut fewest = self.count(commit, tips.get(..PER_COMMAND).unwrap_or(tips))?;
        for tips in tips.chunks(PER_COMMAND).skip(1) {
            if fewest == 0 {
                break;
            }
            fewest = fewest.min(self.count(commit, tips)?);
        }
        Ok(fewest)
    }

    fn count(&self, commit: &str, tips: &[String]) -> Step<usize> {
        // The clone does not have the tips that were not fetched.
        let mut args = vec!["rev-list", "--count", "--ignore-missing", commit, "--not"];
        args.extend(tips.iter().map(String::as_str));
        let output = self.run(&args)?;
        output
            .trim()
            .parse()
            .map_err(|_| git_failure(format!("unexpected output from git rev-list: {output}")))
    }
}

/// `2 commits on wip and 1 commit on tag v1 that are not on the host`.
pub(super) fn describe_commits(commits: &[Unpushed]) -> Option<String> {
    let places: Vec<_> = commits
        .iter()
        .map(|Unpushed { place, count }| {
            let noun = if *count == 1 { "commit" } else { "commits" };
            match place {
                Place::Branch(name) => format!("{count} {noun} on {name}"),
                Place::Tag(name) => format!("{count} {noun} on tag {name}"),
                Place::Detached => format!("{count} {noun} on no branch"),
            }
        })
        .collect();
    let verb = match commits {
        [] => return None,
        [Unpushed { count: 1, .. }] => "is",
        _ => "are",
    };
    let places = places.join(" and ");
    Some(format!("{places} that {verb} not on the host"))
}

/// Reads lines of a full name, what it points at if it is only another name, the type
/// and ID of its object, and for a tag with a message the object that this is on.
fn parse_local_refs(output: &str) -> Vec<(Place, String)> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split('\0').collect();
            let [name, "", kind, object, tagged] = fields[..] else {
                return None;
            };
            let commit = match kind {
                "commit" => object,
                "tag" => tagged,
                // A tag can also be on a file.
                _ => return None,
            };
            let place = match name.strip_prefix("refs/heads/") {
                Some(branch) => Place::Branch(branch.to_owned()),
                None => Place::Tag(name.strip_prefix("refs/tags/")?.to_owned()),
            };
            Some((place, commit.to_owned()))
        })
        .collect()
}

/// Reads lines of an object and a full name. They come from the host, so those that could
/// mean something else to git are left out (P-11). Branches come first, as one of them
/// most often has the commit in question.
fn parse_remote_refs(output: &str) -> Vec<RemoteRef> {
    let is_object = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit());
    let mut refs: Vec<_> = output
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(object, name)| {
            is_object(object) && name.starts_with("refs/") && !name.contains([':', '*'])
        })
        .map(|(object, name)| RemoteRef {
            commit: object.to_owned(),
            name: name.to_owned(),
        })
        .collect();
    refs.sort_by_key(|tip| !tip.is_branch());
    refs
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::local_work::testing::{FakeGit, exited};
    use super::*;

    #[test]
    fn a_commit_is_looked_for_in_every_group_of_tips() {
        let tips: Vec<_> = (0..=PER_COMMAND).map(|n| format!("{n:x}")).collect();
        let last = tips[PER_COMMAND].clone();
        let git = FakeGit(|args: &[&str]| {
            assert!(args.len() < PER_COMMAND + 10);
            let count = if args.contains(&&*last) { "0" } else { "7" };
            Ok(exited(true, count, ""))
        });
        let reader = Reader {
            git: &git,
            folder: Path::new("."),
        };
        assert_eq!(reader.count_not_in(&tips, "ab").unwrap(), 0);
        assert_eq!(reader.count_not_in(&tips[..PER_COMMAND], "ab").unwrap(), 7);
        // The first group is enough if it has the commit.
        let mut first = tips.clone();
        first.rotate_right(1);
        assert_eq!(reader.count_not_in(&first, "ab").unwrap(), 0);
        assert_eq!(reader.count_not_in(&[], "ab").unwrap(), 7);
    }

    #[test]
    fn local_refs_are_read() {
        let output = "refs/heads/main\0\0commit\0aa\0\n\
                      refs/heads/alias\0refs/heads/main\0commit\0aa\0\n\
                      refs/tags/light\0\0commit\0bb\0\n\
                      refs/tags/v1\0\0tag\0cc\0dd\n\
                      refs/tags/file\0\0blob\0ee\0\n\
                      odd\n";
        let expected = [
            (Place::Branch("main".to_owned()), "aa".to_owned()),
            (Place::Tag("light".to_owned()), "bb".to_owned()),
            (Place::Tag("v1".to_owned()), "dd".to_owned()),
        ];
        assert_eq!(parse_local_refs(output), expected);
    }

    #[test]
    fn only_safe_remote_refs_are_read() {
        let output = "aa\trefs/tags/v1\n\
                      bb\trefs/heads/main\n\
                      --all\trefs/heads/option\n\
                      \trefs/heads/empty\n\
                      cc\t--upload-pack=x\n\
                      dd\trefs/heads/a:refs/heads/b\n\
                      ee\trefs/heads/*\n\
                      odd\n";
        let names: Vec<_> = parse_remote_refs(output)
            .into_iter()
            .map(|tip| (tip.commit, tip.name))
            .collect();
        let expected = [("bb", "refs/heads/main"), ("aa", "refs/tags/v1")]
            .map(|(commit, name)| (commit.to_owned(), name.to_owned()));
        assert_eq!(names, expected);
    }

    #[test]
    fn commits_are_described_with_their_place() {
        let unpushed = |place, count| Unpushed { place, count };
        let commits = [
            unpushed(Place::Branch("wip".to_owned()), 2),
            unpushed(Place::Tag("v1".to_owned()), 1),
            unpushed(Place::Detached, 1),
        ];
        assert_eq!(
            describe_commits(&commits).unwrap(),
            "2 commits on wip and 1 commit on tag v1 and 1 commit on no branch that are not on the host"
        );
        assert_eq!(describe_commits(&[]), None);
    }
}
