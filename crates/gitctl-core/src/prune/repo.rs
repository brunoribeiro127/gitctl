//! Pruning one repo, by the rules of spec 010.

use std::cell::LazyCell;
use std::collections::HashSet;

use super::{DeletedBranch, KeepReason, KeptBranch, MergeRequestLink, Outcome, PruneReport};
use crate::discover::LocalRepo;
use crate::git::{DEFAULT_TIMEOUT, Git, did_not_finish_text, git_failed_text};
use crate::operation::branches_in_use;
use crate::process::{Output, RunError};
use crate::provider::{MergedRequest, Provider};
use crate::remote_url::Origin;
use crate::source::Host;
use crate::warning::{Warning, WarningCode};

/// The host of a root.
pub(super) struct RemoteHost<'a> {
    pub(super) host: &'a Host,
    pub(super) provider: Box<dyn Provider + Sync>,
}

/// Prunes one repo.
pub(super) struct RepoPruner<'a> {
    pub(super) git: &'a dyn Git,
    pub(super) repo: &'a LocalRepo,
    /// `None` if only git decides.
    pub(super) remote: Option<&'a RemoteHost<'a>>,
    pub(super) dry_run: bool,
}

/// Why pruning a repo stopped early.
struct Stopped {
    outcome: Outcome,
    message: String,
}

impl Stopped {
    fn new(outcome: Outcome, message: impl Into<String>) -> Self {
        Self {
            outcome,
            message: message.into(),
        }
    }
}

/// The result of one step of pruning a repo.
type Step<T> = Result<T, Stopped>;

/// What to do with each branch of a repo, decided before any is deleted.
struct Plan {
    /// The name of the default branch.
    default_branch: String,
    to_delete: Vec<DeletedBranch>,
    to_keep: Vec<KeptBranch>,
    warning: Option<Warning>,
}

/// What to do with a branch.
enum Decision {
    /// It is merged, by a merge request if there is one here.
    Delete(Option<MergeRequestLink>),
    Keep(KeepReason),
}

/// How deleting a branch ended, if git did not fail.
enum Deletion {
    Deleted,
    /// It has another commit than when it was decided to delete it, so it is kept.
    Changed,
    /// Someone else deleted it.
    AlreadyGone,
}

/// A repo on the host of the root.
struct RepoOnHost<'a> {
    remote: &'a RemoteHost<'a>,
    path: String,
}

impl RepoPruner<'_> {
    pub(super) fn prune(&self) -> PruneReport {
        let mut report = PruneReport {
            repo: self.repo.relative_path.clone(),
            outcome: Outcome::UpToDate,
            message: String::new(),
            warnings: Vec::new(),
            deleted: Vec::new(),
            kept: Vec::new(),
        };
        let plan = match self.plan() {
            Ok(plan) => plan,
            Err(stopped) => {
                report.outcome = stopped.outcome;
                report.message = stopped.message;
                return report;
            }
        };
        report.warnings.extend(plan.warning);
        report.kept = plan.to_keep;

        let result = if self.dry_run {
            report.deleted = plan.to_delete;
            Ok(())
        } else {
            self.delete_all(plan.to_delete, &mut report)
        };
        let deleted = describe_deleted(&report.deleted, &plan.default_branch, self.dry_run);
        let kept = describe_kept(&report.kept);
        let (outcome, rest) = match result {
            Err(stopped) => (stopped.outcome, Some(stopped.message)),
            Ok(()) if report.deleted.is_empty() => (Outcome::UpToDate, kept),
            Ok(()) if self.dry_run => (Outcome::WouldPrune, kept),
            Ok(()) => (Outcome::Pruned, kept),
        };
        report.outcome = outcome;
        report.message = [deleted, rest]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
        report
    }

    /// Decides about every branch, by the first rule that applies.
    fn plan(&self) -> Step<Plan> {
        let Refs {
            default_branch,
            branches,
        } = self.read_refs()?;
        let Some(default_branch) = default_branch else {
            return Err(self.no_default_branch()?);
        };
        let merged = self.branches_merged_into(&default_branch)?;
        let in_use = branches_in_use(&self.repo.path.join(".git"));
        // Only looked up if there is something to ask.
        let on_host = LazyCell::new(|| self.repo_on_host());

        let mut plan = Plan {
            default_branch,
            to_delete: Vec::new(),
            to_keep: Vec::new(),
            warning: None,
        };
        for branch in branches {
            if branch.name == plan.default_branch {
                continue;
            }
            let decision = if branch.is_checked_out || in_use.contains(&branch.name) {
                Decision::Keep(KeepReason::CheckedOut)
            } else if merged.contains(&branch.name) {
                Decision::Delete(None)
            } else if let Some(on_host) = &*on_host {
                self.decide_by_host(on_host, &branch, &plan.default_branch, &mut plan.warning)?
            } else {
                Decision::Keep(KeepReason::NotMerged)
            };
            plan.add(branch, decision);
        }
        Ok(plan)
    }

    fn read_refs(&self) -> Step<Refs> {
        let output = self.run_checked(&[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(objectname:short)%00%(symref)%00%(worktreepath)",
            "refs/heads",
            "refs/remotes/origin/HEAD",
        ])?;
        Ok(parse_refs(&output))
    }

    /// Why the default branch is not known.
    fn no_default_branch(&self) -> Step<Stopped> {
        let remotes = self.run_checked(&["remote"])?;
        Ok(if remotes.lines().any(|name| name == "origin") {
            Stopped::new(
                Outcome::SkippedNoDefaultBranch,
                "default branch not known, `gitctl sync` asks the host for it",
            )
        } else {
            Stopped::new(Outcome::SkippedNoOrigin, "no remote named origin")
        })
    }

    /// The local branches whose commits are all in `default_branch` of `origin`. The
    /// local one does not count, as it can have commits that `origin` lacks.
    fn branches_merged_into(&self, default_branch: &str) -> Step<HashSet<String>> {
        let output = self.run_checked(&[
            "for-each-ref",
            &format!("--merged=refs/remotes/origin/{default_branch}"),
            "--format=%(refname)",
            "refs/heads",
        ])?;
        Ok(output
            .lines()
            .filter_map(|name| name.strip_prefix("refs/heads/"))
            .map(str::to_owned)
            .collect())
    }

    /// This repo on the host of the root, if its `origin` is there.
    fn repo_on_host(&self) -> Option<RepoOnHost<'_>> {
        let remote = self.remote?;
        let origin = Origin::read(self.git, &self.repo.path)?;
        [origin.used, origin.written]
            .iter()
            .find(|id| id.host() == remote.host.name())
            .map(|id| RepoOnHost {
                remote,
                path: id.path().to_owned(),
            })
    }

    /// Decides about a branch that git does not know to be merged. Sets `warning` if the
    /// host cannot be asked, and does not ask again once it is set.
    fn decide_by_host(
        &self,
        on_host: &RepoOnHost<'_>,
        branch: &Branch,
        default_branch: &str,
        warning: &mut Option<Warning>,
    ) -> Step<Decision> {
        if warning.is_some() {
            return Ok(Decision::Keep(KeepReason::NotChecked));
        }
        let RemoteHost { host, provider } = on_host.remote;
        match provider.merged_requests(host, &on_host.path, &branch.commit) {
            Ok(requests) => {
                let request = self.find_merge(requests, &branch.commit, default_branch)?;
                Ok(match request {
                    Some(request) => Decision::Delete(Some(request)),
                    None => Decision::Keep(KeepReason::NotMerged),
                })
            }
            Err(reason) => {
                *warning = Some(Warning {
                    code: WarningCode::NotChecked,
                    message: format!("could not ask {host} about its branches: {reason}"),
                });
                Ok(Decision::Keep(KeepReason::NotChecked))
            }
        }
    }

    /// The one of `requests` that merged `commit`, and all before it, into the default
    /// branch.
    fn find_merge(
        &self,
        requests: Vec<MergedRequest>,
        commit: &str,
        default_branch: &str,
    ) -> Step<Option<MergeRequestLink>> {
        for request in requests {
            if request.target_branch == default_branch
                && self.is_same_or_ancestor(commit, &request.last_commit)?
            {
                return Ok(Some(MergeRequestLink {
                    name: request.name,
                    url: request.url,
                }));
            }
        }
        Ok(None)
    }

    /// Whether `commit` is `last_commit` of a merge request, or one of those before it.
    /// The host also finds requests by commits that were replaced before the merge. No if
    /// the repo does not have `last_commit`, as there is no way to tell then.
    fn is_same_or_ancestor(&self, commit: &str, last_commit: &str) -> Step<bool> {
        if commit == last_commit {
            return Ok(true);
        }
        // It comes from the host, so it is checked before git gets it (P-11).
        let is_commit =
            !last_commit.is_empty() && last_commit.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !is_commit {
            return Ok(false);
        }
        let output = self.run(&["merge-base", "--is-ancestor", commit, last_commit])?;
        Ok(output.success)
    }

    /// Deletes `branches` until git fails, and adds what happened to `report`.
    fn delete_all(&self, branches: Vec<DeletedBranch>, report: &mut PruneReport) -> Step<()> {
        for branch in branches {
            match self.delete(&branch)? {
                Deletion::Deleted => report.deleted.push(branch),
                Deletion::Changed => {
                    report.kept.push(KeptBranch {
                        branch: branch.branch,
                        reason: KeepReason::NotMerged,
                    });
                    report.kept.sort_by(|a, b| a.branch.cmp(&b.branch));
                }
                Deletion::AlreadyGone => {}
            }
        }
        Ok(())
    }

    /// Deletes a branch, unless it changed since the decision: asking the host takes a
    /// while, and others can work in the repo. git refuses if it was checked out
    /// meanwhile.
    fn delete(&self, branch: &DeletedBranch) -> Step<Deletion> {
        let name = format!("refs/heads/{}", branch.branch);
        let current = self.run(&["rev-parse", "--verify", "--quiet", &name])?;
        if !current.success {
            return Ok(Deletion::AlreadyGone);
        }
        if current.stdout.trim() != branch.commit {
            return Ok(Deletion::Changed);
        }
        self.run_checked(&["branch", "--quiet", "-D", "--", &branch.branch])?;
        Ok(Deletion::Deleted)
    }

    fn run(&self, args: &[&str]) -> Step<Output> {
        self.git.run(&self.repo.path, args).map_err(|error| {
            let outcome = match error {
                RunError::Timeout => Outcome::ErrorTimeout,
                RunError::Spawn(_) => Outcome::ErrorGit,
            };
            Stopped::new(
                outcome,
                did_not_finish_text(&error, args[0], DEFAULT_TIMEOUT),
            )
        })
    }

    /// Runs git and returns its stdout. A non-zero exit stops the repo.
    fn run_checked(&self, args: &[&str]) -> Step<String> {
        let output = self.run(args)?;
        if output.success {
            Ok(output.stdout)
        } else {
            let message = git_failed_text(args[0], &output.stderr);
            Err(Stopped::new(Outcome::ErrorGit, message))
        }
    }
}

impl Plan {
    fn add(&mut self, branch: Branch, decision: Decision) {
        match decision {
            Decision::Delete(merge_request) => self.to_delete.push(DeletedBranch {
                branch: branch.name,
                commit: branch.commit,
                merge_request,
                short_commit: branch.short_commit,
            }),
            Decision::Keep(reason) => self.to_keep.push(KeptBranch {
                branch: branch.name,
                reason,
            }),
        }
    }
}

/// The local branches of a repo, and the default one of its `origin`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Refs {
    /// git leaves out `origin/HEAD` when the branch it points at is gone.
    default_branch: Option<String>,
    /// Sorted by name, as git lists them.
    branches: Vec<Branch>,
}

/// A local branch.
#[derive(Debug, PartialEq, Eq)]
struct Branch {
    name: String,
    commit: String,
    short_commit: String,
    is_checked_out: bool,
}

/// Reads lines of a full name, a commit, its short form, what the name points at if it
/// is only another name, and the folder where it is checked out.
fn parse_refs(output: &str) -> Refs {
    let mut refs = Refs::default();
    for line in output.lines() {
        let fields: Vec<_> = line.split('\0').collect();
        let [name, commit, short_commit, points_at, folder] = fields[..] else {
            continue;
        };
        if name == "refs/remotes/origin/HEAD" {
            refs.default_branch = points_at
                .strip_prefix("refs/remotes/origin/")
                .map(str::to_owned);
        } else if let Some(name) = name.strip_prefix("refs/heads/")
            // Another name for a branch is not a branch with work of its own.
            && points_at.is_empty()
        {
            refs.branches.push(Branch {
                name: name.to_owned(),
                commit: commit.to_owned(),
                short_commit: short_commit.to_owned(),
                is_checked_out: !folder.is_empty(),
            });
        }
    }
    refs
}

/// `deleted fix-login (in main, was 3f2a91c), new-api (merged in !42, was 77b01de)`.
fn describe_deleted(
    deleted: &[DeletedBranch],
    default_branch: &str,
    dry_run: bool,
) -> Option<String> {
    let (verb, at) = if dry_run {
        ("would delete", "at")
    } else {
        ("deleted", "was")
    };
    let branches: Vec<_> = deleted
        .iter()
        .map(|deleted| {
            let merged = match &deleted.merge_request {
                None => format!("in {default_branch}"),
                Some(request) => format!("merged in {}", request.name),
            };
            format!(
                "{} ({merged}, {at} {})",
                deleted.branch, deleted.short_commit
            )
        })
        .collect();
    (!branches.is_empty()).then(|| format!("{verb} {}", branches.join(", ")))
}

/// `kept feature-y (checked out), wip`.
fn describe_kept(kept: &[KeptBranch]) -> Option<String> {
    let branches: Vec<_> = kept
        .iter()
        .map(|kept| match kept.reason {
            KeepReason::CheckedOut => format!("{} (checked out)", kept.branch),
            KeepReason::NotChecked => format!("{} (not checked)", kept.branch),
            KeepReason::NotMerged => kept.branch.clone(),
        })
        .collect();
    (!branches.is_empty()).then(|| format!("kept {}", branches.join(", ")))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// A git with the merged branches `a`, `moved`, `gone` and `z`, that answers the
    /// given way when `z` is deleted. Meanwhile, `moved` got another commit and `gone` was
    /// deleted.
    struct FakeGit(fn() -> Result<Output, RunError>);

    impl Git for FakeGit {
        fn run(&self, _dir: &Path, args: &[&str]) -> Result<Output, RunError> {
            let stdout = match args {
                ["branch", .., "z"] => return self.0(),
                ["branch", .., name] => {
                    assert_eq!(*name, "a");
                    ""
                }
                ["rev-parse", .., "refs/heads/gone"] => {
                    return Ok(Output {
                        success: false,
                        stdout: String::new(),
                        stderr: String::new(),
                    });
                }
                ["rev-parse", .., "refs/heads/moved"] => "78ab\n",
                ["rev-parse", ..] => "12ab\n",
                ["for-each-ref", merged, ..] if merged.starts_with("--merged") => {
                    "refs/heads/a\nrefs/heads/moved\nrefs/heads/gone\nrefs/heads/z\n"
                }
                ["for-each-ref", ..] => {
                    "refs/heads/a\x0012ab\x0012\0\0\nrefs/heads/moved\x0012ab\x0012\0\0\n\
                     refs/heads/gone\x0012ab\x0012\0\0\nrefs/heads/z\x0012ab\x0012\0\0\n\
                     refs/remotes/origin/HEAD\x0056ef\x0056\0refs/remotes/origin/main\0\n"
                }
                _ => "",
            };
            Ok(Output {
                success: true,
                stdout: stdout.to_owned(),
                stderr: String::new(),
            })
        }
    }

    fn prune_with(git: &FakeGit) -> PruneReport {
        let repo = LocalRepo {
            relative_path: "web".to_owned(),
            path: "/nonexistent/web".into(),
        };
        RepoPruner {
            git,
            repo: &repo,
            remote: None,
            dry_run: false,
        }
        .prune()
    }

    #[test]
    fn a_failure_names_what_was_deleted_before() {
        let failed = || {
            Ok(Output {
                success: false,
                stdout: String::new(),
                stderr: "error: no\n".to_owned(),
            })
        };
        for (git, outcome, why) in [
            (
                FakeGit(failed),
                Outcome::ErrorGit,
                "git branch failed: error: no",
            ),
            (
                FakeGit(|| Err(RunError::Timeout)),
                Outcome::ErrorTimeout,
                "git branch did not finish within 5m",
            ),
        ] {
            let report = prune_with(&git);
            assert_eq!(report.outcome, outcome);
            assert_eq!(
                report.message,
                format!("deleted a (in main, was 12), {why}")
            );
            assert_eq!(report.deleted.len(), 1);
        }
    }

    /// PRUNE-019
    #[test]
    fn a_branch_that_changed_meanwhile_is_kept() {
        let deleted = || {
            Ok(Output {
                success: true,
                stdout: String::new(),
                stderr: String::new(),
            })
        };
        let report = prune_with(&FakeGit(deleted));
        assert_eq!(report.outcome, Outcome::Pruned);
        assert_eq!(
            report.message,
            "deleted a (in main, was 12), z (in main, was 12), kept moved"
        );
    }

    #[test]
    fn another_name_for_a_branch_is_not_a_branch() {
        let refs = parse_refs(
            "refs/heads/main\x0012ab\x0012\0\0/work/web\nrefs/heads/master\x0012ab\x0012\0refs/heads/main\0\n",
        );
        assert_eq!(
            refs,
            Refs {
                default_branch: None,
                branches: vec![Branch {
                    name: "main".to_owned(),
                    commit: "12ab".to_owned(),
                    short_commit: "12".to_owned(),
                    is_checked_out: true,
                }],
            }
        );
    }
}
