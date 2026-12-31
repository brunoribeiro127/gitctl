//! Deciding whether one clone can be removed.

use super::local_work::{Failure, LocalWork, Reader};
use super::unpushed::HostCheck;
use super::worktrees::{describe_worktrees, linked_worktrees};
use super::{CleanReport, Outcome};
use crate::discover::LocalRepo;
use crate::git::Git;

/// A clone to remove, if nothing keeps it.
#[derive(Debug)]
pub(super) struct Target {
    pub(super) repo: LocalRepo,
    pub(super) host_state: HostState,
    /// The project that the next sync would clone in its place.
    pub(super) cloned_again: Option<String>,
}

/// What the host said about the repo of a clone.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum HostState {
    /// Nothing that matters here, or it could not be asked. Its `origin` tells more.
    NotKnown,
    Archived,
    /// The host does not find it.
    Gone,
    /// The host could not say whether it is unused. Holds why.
    NoAnswer(String),
}

pub(super) struct Checker<'a> {
    pub(super) git: &'a dyn Git,
    pub(super) force: bool,
}

impl Checker<'_> {
    /// Says whether `target` would be removed, and what is in it. Changes nothing.
    pub(super) fn check(&self, target: &Target) -> CleanReport {
        let (outcome, message) = self.decide(target);
        CleanReport {
            repo: target.repo.relative_path.clone(),
            outcome,
            message,
        }
    }

    /// The first rule of spec 012 that applies, and all that was found.
    fn decide(&self, target: &Target) -> (Outcome, String) {
        let reason = match &target.host_state {
            HostState::NoAnswer(why) => return (Outcome::SkippedNotChecked, why.clone()),
            HostState::NotKnown => None,
            HostState::Archived => Some("archived"),
            HostState::Gone => Some("gone from the host, this may be the last copy"),
        };
        let folder = &target.repo.path;
        let worktrees = match linked_worktrees(folder) {
            Ok(worktrees) => worktrees,
            Err(error) => {
                let message = format!("cannot read its linked worktrees: {error}");
                return (Outcome::ErrorGit, message);
            }
        };
        let mut parts: Vec<_> = reason.map(str::to_owned).into_iter().collect();
        parts.extend(describe_worktrees(&worktrees));

        let folders: Vec<_> = worktrees
            .iter()
            .filter_map(|worktree| worktree.folder.canonicalize().ok())
            .collect();
        let reader = Reader {
            git: self.git,
            folder,
        };
        let work = reader.read(target.host_state == HostState::Gone, &folders);
        match &work {
            Ok(work) => parts.extend(work.describe()),
            Err(failure) => parts.push(format!(
                "could not be checked for local work: {}",
                failure.message
            )),
        }
        let (outcome, advice) = if worktrees.is_empty() {
            self.decide_by_work(&work)
        } else {
            (Outcome::SkippedWorktrees, Some(WORKTREE_ADVICE))
        };
        let message = sentences([Some(parts.join(", ")), advice.map(str::to_owned)]);
        (outcome, message)
    }

    /// The rules for a clone without linked worktrees, and what to do.
    fn decide_by_work(&self, work: &Result<LocalWork, Failure>) -> (Outcome, Option<&'static str>) {
        match work {
            _ if self.force => (Outcome::WouldRemove, None),
            Err(failure) => (failure.outcome, Some("name it with --force to remove it")),
            Ok(work) if work.is_any() => {
                // Only the host knows of branches that were squashed when they were merged.
                let advice = (work.has_branch_commits() && work.host_check == HostCheck::Done)
                    .then_some("if they were squashed and merged, run `gitctl prune` first");
                (Outcome::SkippedLocalWork, advice)
            }
            Ok(work) if matches!(work.host_check, HostCheck::NoAnswer(_)) => (
                Outcome::SkippedNotChecked,
                Some("check your access, or name it with --force if it was deleted"),
            ),
            Ok(_) => (Outcome::WouldRemove, None),
        }
    }
}

const WORKTREE_ADVICE: &str =
    "remove them with `git worktree remove`, or a missing one with `git worktree prune`";

/// Joins sentences, which have no full stop. The first one starts as it is, like any
/// other message.
pub(super) fn sentences<const N: usize>(parts: [Option<String>; N]) -> String {
    let mut text = String::new();
    for part in parts.into_iter().flatten() {
        if text.is_empty() {
            text = part;
        } else {
            let mut letters = part.chars();
            text.push_str(". ");
            text.extend(letters.next().into_iter().flat_map(char::to_uppercase));
            text.push_str(letters.as_str());
        }
    }
    text
}
