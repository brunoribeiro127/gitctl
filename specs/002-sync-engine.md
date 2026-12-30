# 002 - Sync engine

| Field      | Value          |
|------------|----------------|
| Status     | Implemented    |
| Depends on | 000-foundation |
| Criteria   | `SYNC-`        |
| Updated    | 2026-12-29     |

## Context

People who work across many repositories fall behind: the default branch
moves, and they are often parked on an old feature branch. Running `git pull`
in every folder fails as soon as a repo is dirty or on another branch, and
then that repo is not even fetched.

This spec makes `gitctl sync` bring every repo below the current folder up to
date as far as it safely can, and report why it stopped where it could not.
Roots come with sources in 003, and cloning missing repos from a git host in 004.

## Goals

- `gitctl sync` fetches every repo and updates its default branch whenever
  that loses nothing (P-1), including repos that are dirty or on another
  branch.
- Each repo ends with exactly one outcome and a reason (P-10).
- Bigger steps, stashing or discarding local state, are separate opt-in flags
  (P-6).

## Non-goals

- Roots (`.gitctl/` and `init`), sources and the config format: 003. 003 also
  defines how sync uses a root.
- Cloning: 004. Repos that the group does not list: 009.
- A read-only view of repo state: 007.
- Updating feature branches. gitctl only ever moves the default branch.
- Submodules. They are left as they are.

## Behavior

### Repos

- Sync works on the folder it runs in, or the one given with `-C`.
- A repo is that folder, or any folder below it, whose `.git` is a directory.
  gitctl does not look inside a repo for more repos.
- With no repos found, sync reports `0 repos` and exits 0.
- `--include <glob>` and `--exclude <glob>` select repos by path, e.g.
  `--include 'platform/*'`. Both can be repeated, and `--exclude` wins.

### The default branch

The default branch is the branch the `origin` remote points its `HEAD` at,
read when fetching. It is never guessed from a name. A repo without an
`origin` is `skipped:no-origin`, and one whose `origin` names no default
branch is `skipped:no-default-branch`.

### Syncing one repo

Every selected repo is fetched first, whatever its state, so its remote
branches are current even when nothing else can be done. The fetch follows
the user's git config, including whether to prune branches deleted on the
remote (P-4).

Then the first matching row applies:

| State | What happens | Outcome |
|-------|--------------|---------|
| A rebase, merge, cherry-pick, revert or bisect is in progress | Nothing more. | `skipped:rebasing`, `skipped:merging`, `skipped:cherry-picking`, `skipped:reverting`, `skipped:bisecting` |
| The local default branch has commits the remote lacks | Nothing more. | `skipped:diverged` |
| The default branch is checked out in another worktree | Nothing more. | `skipped:checked-out-elsewhere` |
| On the default branch, behind, and the fast-forward does not touch local edits | Fast-forward. | `updated` |
| On the default branch, behind, and local edits are in the way | Nothing more. | `skipped:dirty` |
| On another branch with no local edits | Switch to the default branch and fast-forward. The old branch keeps its commits. | `switched` |
| On another branch with local edits, or a detached `HEAD` | Fast-forward the default branch if it is behind, without checking it out. Stay put. | `updated`, or `up-to-date` if it was current |
| On the default branch and current | Nothing. | `up-to-date` |

Untracked files never count as local edits. If one would be overwritten by a
switch or fast-forward, git refuses and the repo is `skipped:dirty`.

The message says what happened, e.g. `switched from feature-x (3 unpushed) to
main, fast-forwarded 12 commits`, so the user can find their way back.

Failures are outcomes too: `error:fetch` (including authentication),
`error:timeout` when a git operation runs longer than `--timeout`, and
`error:git` for anything unexpected. Git and SSH run so they cannot prompt
(P-2): a fetch that would ask for a password fails instead.

### Flags that change what sync does

| Flag | Effect |
|------|--------|
| `--fetch-only` | Fetch every repo and change nothing else. Outcome `fetched`. Cannot be combined with `--autostash` or `--reset`. |
| `--no-switch` | A clean repo on another branch stays put. Its default branch is updated without checking it out. |
| `--autostash` | A repo that would be `skipped:dirty` on its default branch has its edits stashed, is fast-forwarded, and gets its edits back. If they do not apply cleanly, they stay in the stash, and the message says how to recover them. |
| `--reset` | A repo that would be `skipped:dirty` or `skipped:diverged` has its edits and untracked files stashed, is switched to the default branch, and is reset to the remote. The message names any commits that were dropped and how to recover them. Outcome `reset`. A default branch checked out in another worktree is still `skipped:checked-out-elsewhere`. Cannot be combined with `--autostash`. |

`--reset` asks for confirmation in a terminal. Without one, it also needs
`--yes`, or the run stops before changing anything (P-2).

### The run

- Repos are processed in parallel, `-j <n>` at a time (default 8). One repo
  failing never stops the others (P-7).
- Each git operation is stopped after `--timeout <duration>` (default `5m`).
- In a terminal, a progress line shows how many repos are done and which are
  running. It is replaced by the results when the run ends.
- Results are printed when the run ends, one line per repo sorted by path,
  then a summary counting repos per outcome. `-o json` gives the
  same as one document; `-q` hides `up-to-date` repos. Piped output and JSON
  have no progress line.
- A second run with no remote changes reports every repo `up-to-date` and
  changes nothing (P-8).

### Untrusted values

The default branch name comes from the remote (P-11). It is always passed to
git as a branch name, never where it could be read as an option, so a branch
named `--upload-pack=...` is harmless.

## CLI surface

```
gitctl sync [--include <glob>]... [--exclude <glob>]...
            [--fetch-only] [--no-switch] [--autostash] [--reset [--yes]]
            [-j <n>] [--timeout <duration>]

Global: -C <path>, -o text|json, -q, -v
```

`-C <path>` runs gitctl as if it was started in `<path>`.

```
$ gitctl sync
platform/api-gateway   switched              switched from feature-x (3 unpushed) to main, fast-forwarded 12 commits
platform/billing       updated               fast-forwarded main 4 commits, stayed on feature-y (local edits)
platform/ledger        skipped:diverged      main has 2 commits that origin/main does not
platform/web           up-to-date
4 repos: 1 switched, 1 updated, 1 up-to-date, 1 skipped:diverged
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| SYNC-001 | Given a folder with no repos below it, when sync runs, then it reports `0 repos` and exits 0. |
| SYNC-002 | Given `-C <path>`, when sync runs from another folder, then it syncs the repos below `<path>`. |
| SYNC-003 | Given nested folders, when sync runs, then every folder whose `.git` is a directory is a repo, including the starting folder, folders inside a repo are not, and linked worktrees are not. |
| SYNC-004 | Given `--include` and `--exclude` globs, when sync runs, then only matching repos are processed and `--exclude` wins over `--include`. |
| SYNC-005 | Given a repo whose default branch is not `main` or `master`, when sync runs, then the branch `origin` points `HEAD` at is used. |
| SYNC-006 | Given a repo without an `origin`, or whose `origin` names no default branch, when sync runs, then the outcome is `skipped:no-origin` or `skipped:no-default-branch`. |
| SYNC-007 | Given a dirty repo on a feature branch, when sync runs, then its default branch is fast-forwarded without being checked out, the current branch and edits are untouched, and the outcome is `updated`. |
| SYNC-008 | Given a clean repo on a feature branch with unpushed commits, when sync runs, then it is on the default branch, fast-forwarded, the feature branch still has its commits, and the outcome is `switched`. |
| SYNC-009 | Given SYNC-008's repo, when sync runs with `--no-switch`, then it stays on its branch, its default branch is fast-forwarded, and the outcome is `updated`. |
| SYNC-010 | Given a repo on its default branch with local edits that do not touch the incoming changes, when sync runs, then it is fast-forwarded with the edits kept, and the outcome is `updated`. |
| SYNC-011 | Given a repo on its default branch with local edits that the incoming changes touch, when sync runs without flags, then nothing changes and the outcome is `skipped:dirty`. |
| SYNC-012 | Given a repo with untracked files that do not conflict, when sync runs, then they do not block a switch or fast-forward and are kept. |
| SYNC-013 | Given a local default branch with commits the remote lacks, when sync runs without flags, then nothing changes and the outcome is `skipped:diverged`. |
| SYNC-014 | Given a repo with a rebase, merge, cherry-pick, revert or bisect in progress, when sync runs, then only fetch happens and the outcome names that operation. |
| SYNC-015 | Given the default branch checked out in another worktree, when sync runs, with or without `--reset`, then the outcome is `skipped:checked-out-elsewhere`. |
| SYNC-016 | Given a repo whose fetch fails or needs credentials, when sync runs, then it ends `error:fetch` without prompting, and the other repos still sync. |
| SYNC-017 | Given a git operation that runs longer than `--timeout`, when sync runs, then that repo ends `error:timeout`. |
| SYNC-018 | Given any repos, when sync runs with `--fetch-only`, then each is fetched, nothing else changes, and the outcome is `fetched`. Combined with `--autostash` or `--reset`, the run exits 1 before fetching. |
| SYNC-019 | Given SYNC-011's repo, when sync runs with `--autostash`, then it is fast-forwarded and the edits are back. If they conflict, they stay in the stash and the message says how to recover them. Combined with `--reset`, the run exits 1. |
| SYNC-020 | Given SYNC-011's or SYNC-013's repo, when sync runs with `--reset --yes`, then the edits and untracked files are in a stash, the default branch matches the remote, dropped commits are named in the message, and the outcome is `reset`. |
| SYNC-021 | Given `--reset` without a terminal and without `--yes`, when sync runs, then it exits 1 and changes nothing. |
| SYNC-022 | Given synced repos and no remote changes, when sync runs again, then every repo is `up-to-date` and nothing changes. |
| SYNC-023 | Given any run, when it ends, then each repo has exactly one outcome, lines are sorted by path, the summary counts match, `-o json` holds the same data, and the exit code follows the foundation. |
| SYNC-024 | Given piped output, when sync runs, then there is no progress line. |
| SYNC-025 | Given a remote whose default branch is named like a git option, when sync runs, then git never treats it as one. |
| SYNC-026 | Given repos that use SHA-256 object IDs, when sync runs, then they sync like any other. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Sync works on the current folder, without a root | Usable at once on any folder of repos. A root only adds value with sources, so roots and `init` arrive with them in 003. | Requiring a root: nothing could create one before 003. `init` without a source: a command with nothing to configure. |
| Switch clean repos back to the default branch by default | Switching loses nothing when there are no local edits: the old branch keeps its commits. `--no-switch` is there for anyone who wants to stay put. | Staying put by default: the "parked on an old branch" case would need a flag every time. |
| Update the default branch without checking it out when the current branch is dirty | The default branch stays current even while work is in progress. | Skipping dirty repos entirely. |
| Untracked files do not block | Git already refuses to overwrite them, so letting them through is safe and avoids skipping repos for a stray file. | Treating untracked files as dirty. |
| No backup branch on `--reset` | The stash keeps edits, and the message names dropped commits so they can be recovered. A backup branch adds state to clean up. | A backup branch per reset. |
| Default branch from `origin`'s `HEAD` | It is what the host says, without needing an API, and works the same for repos with and without a source. | Guessing from names like `main`. Asking the host's API: the same answer, but only for repos with a source. |
| Never touch feature branches | Rebasing or merging someone's branch is not provably safe. | Updating feature branches too. |
| Fetch as the user's git config says, pruning included | A fetch behaves as it would in the user's terminal, and a prune preference is the user's to set. | Pruning by default: overrides users who never chose it. A `--prune` flag: a per-run switch for what is a standing preference. |
| 8 repos at a time by default | The work waits on the network, so CPU count says nothing. SSH servers start refusing new connections beyond 10 at once by default, and hosts rate-limit git by IP. | The number of CPUs: often 10 or more. |
| Results at the end, sorted by path | Repos finish in random order. Sorted output is the same every run, which suits scripts and comparing runs. The progress line shows the run is alive. | Printing each repo as it finishes. |
