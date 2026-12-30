# 007 - Status and list

| Field      | Value                                                                 |
|------------|-----------------------------------------------------------------------|
| Status     | Implemented                                                           |
| Depends on | 000-foundation, 002-sync-engine, 003-roots, 004-cloning, 006-whole-host |
| Criteria   | `STATUS-`                                                             |
| Updated    | 2026-12-30                                                            |

## Context

With dozens of repos, nobody remembers which ones have local edits, which are on an
old branch, and which have commits that were never pushed. Today the only way to find
out is to run sync, which changes things, or to go through the repos one by one. There
is also no way to see which repos of the group are not on disk.

## Goals

- `gitctl status` says in one line per repo what state it is in, and which ones need
  attention.
- `gitctl list` says which repos are on disk. With `--remote` it says which ones the host
  has, and which of those are on disk.
- With hundreds of repos, `-q` shows only the ones that need attention.
- Both only read. They can run at any time, even during a sync.

## Non-goals

- Fetching. `gitctl sync --fetch-only` does that, and status then shows the news.
- What changed inside the files. `gitctl exec -- git diff` (008) shows it.
- Stashes.
- Repos on disk that the host no longer has: 009.
- Linked worktrees. Status and list are about the clones, and the workspace commands
  (015) about worktrees.

## Behavior

### Which repos

Status and list find repos as sync does: in a root, the repos of the whole root from any
folder in it, and elsewhere the repos below the current folder. `list --remote` shows the
repos of the root's group, or of the whole host, so it needs a root. `--include` and
`--exclude` select among them.

### `include` and `exclude` in the config

They now say which repos belong to the root for every command, not only for sync, so they
move from `[sync]` to the source. This changes 003. What they mean stays the same:

```toml
[source]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
include = ["platform/**"]
exclude = ["platform/legacy"]

[sync]
jobs = 8
```

In `[sync]` they are now an unknown key like any other, which is an error (003).

Repos they leave out are not in `status`, as they are not in sync. `list` shows them, marked
`excluded`, with and without `--remote`.

### Status

Each repo has one code, the first that applies, and a message with the current branch
and everything else worth knowing:

| State | Code |
|-------|------|
| A rebase, merge, cherry-pick, revert or bisect is in progress | `rebasing`, `merging`, `cherry-picking`, `reverting`, `bisecting` |
| Tracked files have local edits | `dirty` |
| No branch is checked out | `detached` |
| A branch other than the default one is checked out | `off-default` |
| The current branch has commits that are on no branch of `origin` | `unpushed` |
| The default branch is behind `origin` | `behind` |
| None of these | `clean` |
| The repo cannot be read | `error:git` |

- The message counts edited files, untracked files, unpushed commits, and commits the
  default branch is behind. What is zero is left out.
- Untracked files do not make a repo `dirty`, as in 002.
- A repo without an `origin`, or whose default branch is not known, cannot be
  `off-default` or `behind`. The message says so.
- `-q` leaves out the `clean` repos. The summary still counts them.

### What status knows without the network

Status does not contact the host. How far a repo is behind, and what is unpushed, is as
of its last fetch.

The host decides what the default branch is, and gitctl never guesses it. Git keeps the
host's answer in each clone as `origin/HEAD`, next to remote branches such as
`origin/main`. It sets it when cloning, but a fetch does not follow a later change on the
host. So this adds to 002:

- Every sync, with `--fetch-only` too, asks the host for the default branch and has git
  update `origin/HEAD`. This is not part of the git config (P-4).
- If the host cannot be asked, the repo is `error:fetch`. Sync does not go on with an old
  answer or try names such as `main`.

Status reads `origin/HEAD`, so it shows what the host said at the last sync.

### List

`gitctl list`, or `gitctl ls`, shows the repos on disk. It does not contact the host or run
git, so it is fast and works offline, in a root or not. A repo is `excluded` if the config
leaves it out, and `cloned` otherwise. Repos that the host does not list, such as one the
user cloned by hand, are shown too.

With `--remote`, list asks the host for its repos as sync does, and shows each with the
first code that applies:

| State | Code |
|-------|------|
| Left out by the config | `excluded` |
| Sync refuses it, because the host sent a path or URL that is not safe to use (004) | `error:unsafe-remote` |
| On disk | `cloned` |
| Archived, and not named in `include` | `archived` |
| None of these: the next sync clones it | `missing` |

- An `excluded` repo that is on disk says so in its message, and so does a `cloned` one that
  is archived. A repo that is elsewhere in the root, which sync does not clone again
  (004), is `cloned` too, and the message says where.
- Outside a root, or when the listing fails, it exits 1 and says what to do.
- Repos that GitLab is about to delete are not shown, as in 003.

`-q` shows only the `missing` repos and errors, so it is of use with `--remote`. The summary still
counts the others.

### Output and exit code

Both follow the output contract (000): one line per repo sorted by path, then a
summary, or one JSON document. They exit 0 unless a repo has an `error:*` code or the
command could not start. A repo that needs attention is not an error.

## CLI surface

```
gitctl status [--include <glob>]... [--exclude <glob>]...
gitctl list   [--include <glob>]... [--exclude <glob>]... [--remote]     (alias: ls)
```

```
$ gitctl status
platform/accounts      off-default   feature-x, 3 unpushed
platform/api-gateway   dirty         feature-y, 2 edited, 1 untracked, main 4 behind
platform/billing       behind        main, 12 behind
platform/ledger        rebasing      feature-z
platform/web           clean         main
5 repos: 1 rebasing, 1 dirty, 1 off-default, 1 behind, 1 clean

$ gitctl status -q --include 'platform/a*'
platform/accounts      off-default   feature-x, 3 unpushed
platform/api-gateway   dirty         feature-y, 2 edited, 1 untracked, main 4 behind
2 repos: 1 dirty, 1 off-default

$ gitctl list
ana/web             cloned
platform/accounts   cloned
2 repos: 2 cloned

$ gitctl list --remote
data/etl            missing
platform/accounts   cloned
platform/legacy     archived
sandbox/demo        excluded
4 repos: 1 missing, 1 cloned, 1 archived, 1 excluded
```

In JSON, status adds the facts behind the message to each repo. `null` means not known:

```json
{
  "version": 1,
  "repos": [
    {
      "repo": "platform/api-gateway",
      "outcome": "dirty",
      "message": "feature-y, 2 edited, 1 untracked, main 4 behind",
      "warnings": [],
      "branch": "feature-y",
      "default_branch": "main",
      "edited": 2,
      "untracked": 1,
      "unpushed": 0,
      "behind": 4
    }
  ],
  "summary": { "repos": 1, "outcomes": { "dirty": 1 } }
}
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| STATUS-001 | Given a repo in each state of the status table, when status runs, then each has the first code that applies, and the message has its branch and the counts that are not zero. |
| STATUS-002 | Given a repo with only untracked files, when status runs, then it is `clean` and the message counts them. |
| STATUS-003 | Given a repo without an `origin`, or whose default branch is not known, when status runs, then it is not `off-default` or `behind`, and the message says why. |
| STATUS-004 | Given a branch that was never pushed, when status runs, then its commits count as unpushed. |
| STATUS-005 | Given a repo that cannot be read, when status runs, then it is `error:git`, the others are shown, and the exit code is 1. |
| STATUS-006 | Given a host that cannot be reached, when status or list without `--remote` runs, then it works, and no git host CLI is run. |
| STATUS-007 | Given any repos, when status or list runs, then nothing in them or in the root changes, and both work while a sync is running. |
| STATUS-008 | Given a host whose default branch changed after the clone, when sync, with or without `--fetch-only`, and then status run, then both use the new one. If the host cannot be asked, then sync reports `error:fetch` and does not use the old one. |
| STATUS-009 | Given a folder inside a root, when status or list runs, then it covers the whole root. Given a folder outside any root, then status and list without `--remote` cover the repos below it. |
| STATUS-010 | Given `include` and `exclude` in the source, when sync or status runs, then the repos they leave out are not processed or shown. When list runs, then those on disk are shown as `excluded`, and with `--remote` those on the host. |
| ~~STATUS-011~~ | ~~Given `include` or `exclude` in `[sync]`, when any command reads the config, then it exits 1 and says that they belong to the source.~~ Removed: ROOT-008 covers unknown keys. |
| STATUS-012 | Given `--include` and `--exclude`, when status or list runs, then only the selected repos are shown. |
| STATUS-013 | Given a root whose group has repos on disk, missing, archived and excluded, when list runs with `--remote`, then each has its code, and the `missing` ones are exactly those the next sync would try to clone. |
| STATUS-014 | Given a folder outside any root, or a listing that fails, when list runs with `--remote`, then it exits 1 and says what to do. |
| STATUS-015 | Given `-q`, when status runs, then `clean` repos are left out, and when list runs with `--remote`, then only `missing` ones are shown. The summary counts all of them. |
| STATUS-016 | Given any run, when it ends, then lines are sorted by path, the summary counts match, and `-o json` has the same data, with the facts of each repo for status. |
| STATUS-017 | Given `ls`, when it runs, then it does the same as `list`. |
| STATUS-018 | Given a root with repos the host lists, one it does not list and an excluded one, when list runs without `--remote`, then exactly the repos on disk are shown, the excluded one as `excluded` and the others as `cloned`. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Status does not fetch | It answers at once, works offline, and never fails because of a login. | Fetching first: slow with many repos, and the same as `sync --fetch-only` followed by status. |
| One code, with the rest in the message | The same shape as sync, so it can be read, filtered and counted in the same way. | A column per fact, or symbols as in shell prompts: compact, but has to be learned. |
| List shows the disk, and the host with `--remote` | The default is fast, works offline and in any folder, and cannot fail because of a login. It is also how `git branch` works. | The host by default, with a `--local` flag: a plain `list` would need a root, a login and a connection. |
| A list of the disk next to status | A quick answer to what is there, with the excluded repos, which status leaves out. | Only status for that: it runs git in every repo to say more than was asked. |
| `-q` for only what needs attention | The flag exists and does the same in sync. | A command or a flag of its own: a second way to do it. Showing only those by default: a repo that is missing from the output looks forgotten. |
| `include` and `exclude` in the source | They choose repos for every command, and stay next to the group they choose from. | Leaving them in `[sync]`: status and list would obey settings of another command. A section of their own: apart from the group, for no gain. Accepting both places: two ways to say one thing, and gitctl has no release to stay compatible with. |
| Counts are for the current branch and the default branch | Those are what sync works with. | Every local branch: long, and 010 deals with old branches. |
| Sync has git update `origin/HEAD` from the host | The host is always right, and sync and status read the same answer. Without it, a repo would be `off-default` for good after its host moves from `master` to `main`. | Asking the host in status: needs the network. Keeping the default branch in a file of our own: a second truth beside git's. |
