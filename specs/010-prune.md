# 010 - Prune

| Field      | Value                                                                        |
|------------|------------------------------------------------------------------------------|
| Status     | Implemented                                                                  |
| Depends on | 000-foundation, 002-sync-engine, 003-roots, 007-status, 009-remote-matching  |
| Criteria   | `PRUNE-`                                                                     |
| Updated    | 2026-12-30                                                                   |

## Context

Local branches stay after their work is merged, and pile up in every repo. Git can delete
the ones whose commits are in the default branch, one repo at a time. It cannot tell that a
branch was squashed or rebased when it was merged, as most teams do: the default branch then
has other commits with the same changes. So people keep the branches, or delete them by force
and hope that they were merged.

## Goals

- `gitctl prune` deletes the local branches that are merged, in every selected repo.
- Squashed and rebased branches count as merged when the host says so.
- A branch with work that is not merged is never deleted.

## Non-goals

- Deleting anything on the host, or the `origin/...` branches that git keeps of it. Git does
  the latter when it fetches, if the user sets `fetch.prune`.
- Deleting branches that are not merged. `git branch -D` does that.
- Removing worktrees: 015. Removing clones: 014.
- Merge requests from a fork to the repo it was forked from. Such a branch is kept.

## Behavior

### Which repos

The same as status (007): in a root, the whole root without the repos the config leaves out,
and elsewhere the repos below the current folder. `--include` and `--exclude` select among
them. Prune takes no lock, so it can run during a sync or another prune.

### Which branches

Every local branch gets the first of these that applies:

| Situation | Result |
|-----------|--------|
| It is the default branch | Kept, and not mentioned |
| It is checked out, in the repo or in a linked worktree, or a rebase or bisect uses it | Kept: `checked-out` |
| All its commits are in the default branch of `origin` | Deleted: `merged` |
| A merge request into the default branch was merged with all its commits | Deleted: `merge-request` |
| The host could not be asked | Kept: `not-checked` |
| Anything else | Kept: `not-merged` |

- The default branch is the one of `origin` as last fetched. Prune does not fetch: with an
  old state, it only keeps more. `gitctl sync` first gives the best result.
- "Merge request" also means a pull request on GitHub.
- The host is asked which merge requests have the last commit of the branch, so the name of
  the branch does not matter. If the branch has a commit that was not in the merge request
  when it was merged, or gitctl cannot tell, the branch is kept.
- A branch that is gone from the host is not merged because of that.
- A new branch without commits of its own looks the same as a merged one, so it is deleted
  too, unless it is checked out. Only its name is lost.
- The host is only asked in a root, for repos on its host, and about branches that git does
  not already know to be merged. Elsewhere, only git decides.
- When the host cannot be asked, the repo has the warning `not-checked` (009). The others go
  on, and branches that git knows to be merged are still deleted.

### Deleting

- Nothing is lost, so prune does not ask first (P-6). The message has the last commit of each
  deleted branch, and `git branch <name> <commit>` brings it back.
- Others can work in the repo at the same time. Right before a branch is deleted, prune
  looks at it again, and keeps it as `not-merged` if it has another commit than before.
- `--dry-run` deletes nothing and shows what would be deleted.
- As with `git branch -d`, git also removes its own settings for the branch, such as which
  branch it follows, from the config of the repo.

### Outcomes

| Outcome | Meaning |
|---------|---------|
| `pruned` | At least one branch was deleted. |
| `would-prune` | With `--dry-run`: at least one would be. |
| `up-to-date` | There was nothing to delete. |
| `skipped:no-origin`, `skipped:no-default-branch` | As in 002. |
| `error:git`, `error:timeout` | Git failed, or took too long. The message names what was deleted before. |

The message lists the deleted branches, then the kept ones.

## CLI surface

```
gitctl prune [--include <glob>]... [--exclude <glob>]... [--dry-run]
```

```
$ gitctl prune
platform/accounts      pruned       deleted fix-login (in main, was 3f2a91c), new-api (merged in !42, was 77b01de), kept wip
platform/api-gateway   up-to-date   kept feature-y (checked out)
platform/web           up-to-date
3 repos: 1 pruned, 2 up-to-date
```

`gitctl prune -o json --include platform/accounts` prints:

```json
{
  "version": 1,
  "repos": [
    {
      "repo": "platform/accounts",
      "outcome": "pruned",
      "message": "deleted fix-login (in main, was 3f2a91c), new-api (merged in !42, was 77b01de), kept wip",
      "warnings": [],
      "deleted": [
        { "branch": "fix-login", "commit": "3f2a91c...", "reason": "merged", "merge_request": null },
        { "branch": "new-api", "commit": "77b01de...", "reason": "merge-request", "merge_request": "https://gitlab.com/acme/platform/accounts/-/merge_requests/42" }
      ],
      "kept": [{ "branch": "wip", "reason": "not-merged" }]
    }
  ],
  "summary": { "repos": 1, "outcomes": { "pruned": 1 } }
}
```

With `--dry-run`, `deleted` has the branches that would be deleted.

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| PRUNE-001 | Given a branch whose commits are all in the default branch of `origin`, when prune runs, then it is deleted, and the message has its name and last commit. |
| PRUNE-002 | Given a branch that was squashed or rebased by a merge request into the default branch, when prune runs in a root, then it is deleted, whatever its local name, and the message has the merge request. |
| PRUNE-003 | Given a branch with a commit that is not in the default branch, and no merge request, an open or closed one, or one that was merged into another branch, when prune runs, then it is kept as `not-merged`. |
| PRUNE-004 | Given a branch that got another commit after its merge request was merged, or that has a commit that was removed from it before, when prune runs, then it is kept as `not-merged`. |
| PRUNE-005 | Given a branch that is gone from the host and was not merged, when prune runs, then it is kept. |
| PRUNE-006 | Given a merged branch that is checked out in the repo or in a linked worktree, or that a rebase or bisect uses, when prune runs, then it is kept as `checked-out`. The default branch is never deleted, checked out or not. |
| PRUNE-007 | Given commits on the local default branch that `origin` lacks, and a branch with the same commits, when prune runs, then that branch is not deleted because of them. |
| PRUNE-008 | Given a host that cannot be asked, when prune runs, then branches that git knows to be merged are deleted, the others are kept as `not-checked`, their repos have the warning `not-checked`, and the exit code is 0. |
| PRUNE-009 | Given a folder outside a root, or a repo from another host, when prune runs, then only git decides, and the host is not asked. |
| PRUNE-010 | Given repos where git knows every branch to be merged, when prune runs, then the host is not asked. |
| PRUNE-011 | Given `--dry-run`, when prune runs, then nothing changes, and it reports what it would delete as `would-prune`. |
| PRUNE-012 | Given a repo that was just pruned, when prune runs again, then it is `up-to-date` and nothing changes. |
| PRUNE-013 | Given `include` and `exclude` in the config or as flags, when prune runs, then the repos they leave out are not touched. |
| PRUNE-014 | Given a repo without an `origin`, or whose default branch is not known, when prune runs, then nothing is deleted there, and the outcome says why. |
| PRUNE-015 | Given any repos, when prune runs, then nothing is fetched, pushed or deleted on the host. |
| PRUNE-016 | Given a repo where git fails, when prune runs, then it is `error:git`, the other repos are pruned, and the exit code is 1. |
| PRUNE-017 | Given a sync that is running in the root, when prune runs, then it prunes the repos on disk, and the sync goes on. |
| PRUNE-018 | Given any repos, when prune runs with `-o json`, then each has its deleted and kept branches with the reason, and the commit of the deleted ones. |
| PRUNE-019 | Given a branch that gets another commit while prune runs, before it is deleted, then it is kept as `not-merged`. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Ask the host by commit | The host knows which commits it merged, also when they were squashed. | By the name of the branch: names are used again, so an old merge request could delete new work. Comparing changes with git: a guess that fails once the code moved on. |
| A branch gone from the host is kept | It may have been deleted without being merged. | Deleting it, as many scripts do: loses work. |
| Keep when unsure | A branch too many costs nothing. | Asking about each one: gitctl runs unattended (P-2). |
| No lock | Git protects each change of a branch, and people and agents who use git directly do not take our lock either. | The lock of sync: commands wait for each other without need. |
| Do not fetch | Prune stays about local branches, and an old state is safe. | Fetching first: slow, and `sync` does it. |
| A command of its own | Deleting branches is not part of getting up to date. | `sync --prune`: easy to take for `git fetch --prune`, which does something else. |
| No question before deleting | It is all merged and can be brought back, and `--dry-run` shows it first. | Asking, with `--yes` to skip it: one more step for nothing that can be lost. |
| No list of branches to always keep | `git switch develop` brings back a branch that is on `origin`. | A setting for it: more to configure, for little. |
| No setting to delete without checking | `git branch -D` exists. | `--force`: the one way to lose work here. |
