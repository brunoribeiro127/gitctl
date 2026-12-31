# 004 - Cloning

| Field      | Value                                      |
|------------|--------------------------------------------|
| Status     | Implemented                                |
| Depends on | 000-foundation, 002-sync-engine, 003-roots |
| Criteria   | `CLONE-`                                   |
| Updated    | 2026-12-31                                 |

## Context

Someone joining a group with dozens of repositories clones them by hand, and
finds out about new ones when they need them. A root (003) knows its group, so
`gitctl sync` can clone what is missing, in the same folder structure as the
host.

## Goals

- In a root, `gitctl sync` clones every repo of the group that is missing, and
  syncs the others as 002 says.
- A clone that fails never leaves something that looks like a repo.

## Non-goals

- Handling moved or renamed projects, a different `origin`, and repos that
  the group does not list: 009.
  This spec only avoids cloning a project twice.
- An SSH access check: 011.
- Deleting or moving local repos. Sync never does either.
- Shallow or partial clones, and submodules.

## Behavior

### What sync does in a root

Sync lists the group as 003 says. If that fails, the run exits 1 before it
fetches or clones anything. The message says what to do, e.g. log in with
`glab`, or use `--no-clone`.

A project's repo path is its path on the host without the configured group:
in a root for `acme`, `acme/platform/api-gateway` is `platform/api-gateway`.

Sync processes the repos on disk and the projects of the group as one list.
`--include` and `--exclude`, and `include` and `exclude` in the config, apply to both,
so a project they leave out is not cloned.
Archived projects are left out (003), so they are not cloned, but one that is
already on disk is still synced. To clone one, name its exact path in `include`
or `--include`. A pattern with a wildcard never matches an archived project that
is not on disk, so this takes the whole group and one archived project:

```toml
[source]
# provider, host and group
include = ["**", "platform/old-api"]
```

A repo the user deleted from disk is missing like any other, so it is cloned
again unless `exclude` matches it.

The first matching row applies:

| State | What happens | Outcome |
|-------|--------------|---------|
| The host lists it with a path that could write outside the root, or a URL that could make git run something (see [Untrusted values](#untrusted-values)) | Nothing. | `error:unsafe-remote` |
| The repo is on disk, listed or not | Synced by the rules of 002. | The one 002 gives it, e.g. `updated`, `up-to-date` or `skipped:dirty` |
| Listed, not at its path, and a repo elsewhere in the root has it as `origin` | Not cloned. The message names that repo, which is synced as usual. | `skipped:cloned-elsewhere` |
| Listed, and nothing or an empty folder is at its path | Cloned. | `cloned` |
| Listed, and something else is at its path, or the path is inside another repo | Nothing. | `skipped:path-taken` |
| Cloning fails | Nothing is left at its path. | `error:clone` |
| Cloning takes longer than `--timeout` | Nothing is left at its path. | `error:timeout` |

A repo has a project as its `origin` when both URLs have the same host and
path after the user's `insteadOf` rules, ignoring protocol, user, port, a
`.git` ending and case. The whole root is searched, including repos that
`--include` or `--exclude` leave out. A host alias from the SSH config is not
resolved, so a project cloned through one is not recognized.

Two flags make sync work only with the repos on disk. With either, nothing is
cloned, and the run goes on when the host cannot be asked (009):

| Flag | Repos on disk | Missing repos | Use it to |
|------|---------------|---------------|-----------|
| none | Fetched and updated | Cloned | Get everything current. |
| `--no-clone` (new) | Fetched and updated | Left out | Update what is there, e.g. when `glab` is not logged in. |
| `--fetch-only` (002) | Fetched, and nothing else changes | Left out | See what is new without touching any branch or file. |

`--fetch-only` already does everything `--no-clone` does, so giving both is the
same as `--fetch-only`. Outside a root nothing is ever cloned, so `--no-clone`
changes nothing there.

While the group is being listed, a terminal shows the same line as for `init`
(003).

Only one sync runs in a root at a time, whatever its flags and whichever folder
of the root it starts in. It holds a lock on the file `.gitctl/root.lock` until it
ends. A second one does not wait: it exits 1 before it lists, fetches or clones,
and says that another gitctl command is changing the root. The operating system releases the lock
when the process ends, even if it is killed, so there is never an old lock to
clean up. The file itself stays and means nothing on its own. Outside a root
there is no lock.

Ctrl-C, or a request to terminate, stops the run with everything it started,
such as git and SSH, and exits 1. They get 2 seconds to clean up first, as they do
after `--timeout`, so git leaves no lock file behind that blocks the next sync.

### Cloning

- The repo is a full clone with a remote named `origin`, on its default branch.
  A project with no commits is cloned too.
- Repos are cloned over the git protocol, SSH or HTTPS, that `glab` is set to use
  for the host. gitctl has no setting of its own for it.
- The user's git and SSH config apply as in a terminal, including `includeIf`
  rules for the folder the repo goes in (P-4). An `insteadOf` rule can
  therefore change the protocol that is used. A clone cannot prompt (P-2).
- `--timeout` limits each clone on its own, not the whole run. The message of a
  clone that ran out of time says how to raise it.
- A repo appears at its path only once it is complete. What an interrupted run
  leaves behind is never treated as a repo, and the next sync removes it.
- No two runs clone into the same folder. If gitctl is killed so abruptly that it
  cannot stop git, a clone that is still running cannot mix with a new one.

### Untrusted values

Project paths and URLs come from the host (P-11). A project is
`error:unsafe-remote`, and the others still sync, when:

- its path is absolute, has an empty, `.`, `..`, `.git` or `.gitctl` part, or
  has a name the operating system does not allow;
- its path leads outside the root, including through a symbolic link;
- its URL does not use that protocol, or could be read by git as an
  option or as a command to run.

## CLI surface

```
gitctl sync [--include <glob>]... [--exclude <glob>]...
            [--no-clone] [--fetch-only] [--no-switch]
            [--autostash] [--reset [-y|--yes]]
            [-j <n>] [--timeout <duration>]
```

Only `--no-clone` and `-y` are new. The others are from 002.

`--yes` also gets a short form, `-y`. `--reset` has none, so that it is always
typed on purpose.

```
$ gitctl sync
platform/api-gateway   cloned                cloned main
platform/billing       updated               fast-forwarded main 4 commits
platform/ledger        skipped:path-taken    platform/ledger exists and is not a repo
platform/web           up-to-date
4 repos: 1 cloned, 1 updated, 1 up-to-date, 1 skipped:path-taken
```

`gitctl init` now also says what to do next:

```
$ gitctl init gitlab.com/acme
created .gitctl/config.toml for gitlab.com/acme: 42 repos (3 archived left out), run `gitctl sync` to clone them
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| CLONE-001 | Given a group with nested subgroups and more projects than fit in one response, when sync runs, then every project, forks included, is cloned to its path without the configured group. |
| CLONE-002 | Given archived projects that are not named exactly in `include` or `--include`, projects scheduled for deletion and projects shared from another group, when sync runs, then they are not cloned, and a repo on disk whose project was archived is still synced. |
| CLONE-003 | Given `glab` is missing or not logged in, or listing fails part way, when sync runs, then it exits 1 before fetching or cloning, and the message says what to do. |
| CLONE-004 | Given a root with some repos on disk, listed or not, and others missing, when sync runs, then the missing ones are `cloned` and the others are synced as in 002. |
| CLONE-005 | Given `--include` and `--exclude` globs, or `include` and `exclude` in the config, when sync runs in a root, then projects they leave out are not cloned. |
| CLONE-006 | Given an empty folder at a project's path, when sync runs, then the project is cloned into it. |
| CLONE-007 | Given a file, a non-empty folder or a linked worktree at a project's path, or a repo above it, when sync runs, then nothing changes there and the outcome is `skipped:path-taken`. |
| CLONE-008 | Given a clone that fails, needs credentials or exceeds `--timeout`, when sync runs, then it does not prompt, nothing is left at the path, the outcome is `error:clone` or `error:timeout`, and the other repos still sync. |
| CLONE-009 | Given a sync that was killed while cloning, when sync runs again, then what it left behind is gone and the repo is `cloned`. |
| CLONE-010 | Given a sync running in a root, when a second one starts there, then the second exits 1 and changes nothing. |
| ~~CLONE-011~~ | ~~Given `--no-clone` or `--fetch-only`, when sync runs in a root, then nothing is cloned and `glab` is not run.~~ Removed: MATCH-008 replaces it. |
| CLONE-012 | Given a project with no commits, when sync runs, then it is `cloned`. |
| CLONE-013 | Given a project whose path or URL is unsafe in any of the listed ways, when sync runs, then nothing is written outside the root, nothing from the URL is executed, the outcome is `error:unsafe-remote`, and the other repos still sync. |
| CLONE-014 | Given an `includeIf` rule for a folder in the root, when sync clones a repo into that folder, then the rule applies to the clone. |
| CLONE-015 | Given either protocol set in `glab` for the host, when sync runs, then repos are cloned over it, unless one of the user's `insteadOf` rules changes it. |
| CLONE-016 | Given a project whose repo is elsewhere in the root, cloned over either protocol and selected or not, when sync runs, then it is not cloned again, the outcome is `skipped:cloned-elsewhere`, and the message names the existing repo. |
| CLONE-017 | Given a root that was just synced and no remote changes, when sync runs again, then nothing changes and every repo with commits is `up-to-date`. |
| CLONE-018 | Given an archived project whose exact path is in `include` or `--include`, when sync runs, then it is cloned unless `exclude` matches it or the `include` of the config leaves it out. Given only a wildcard that matches its path, then it is not cloned. |
| CLONE-019 | Given a cloned repo whose folder was deleted, when sync runs, then it is cloned again, or not if `exclude` matches it. |
| CLONE-020 | Given `-y`, when sync runs with `--reset`, then it does the same as `--yes`. |
| CLONE-021 | Given a terminal, when sync lists the group, then a line says so until it is done. Given piped output or JSON, then there is no such line. |
| CLONE-022 | Given a sync that is cloning, when it gets Ctrl-C or a request to terminate, then git and what it started stop too, it exits 1, and nothing is at the path of the unfinished clone. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Stop when listing fails | Going on would report success while repos may be missing. `--no-clone` is the explicit way to go on. | Syncing what is on disk with a warning: easy to miss in an unattended run. |
| Clone beside the final path, then move into place | A half-finished clone is never mistaken for a repo, and `includeIf` rules for the parent folder still apply. A rule for that one repo's exact path only applies after the move. | Cloning in place: a killed run leaves a broken repo. Cloning inside `.gitctl/`: `includeIf` rules for subfolders would not apply, so the wrong SSH key could be used. |
| Do not clone a project that is elsewhere in the root | Someone who runs `init` in a folder of existing clones would otherwise get a second copy of each. | Moving the repo to its path: sync never moves local repos. Leaving it to remote matching: the copies would already be there. |
| Take the protocol from `glab` | The user already chose it for that host, so there is one place to set it. Git has no setting for a preferred protocol, only `insteadOf` rewrites, which apply anyway. | A config key or a flag: a second copy that can disagree with `glab`. Always SSH: fails for anyone set up for HTTPS only. |
| An archived project is cloned when `include` names it exactly | Few people want them, and those who do want a few, e.g. to read old code. Naming one is a clear request, and needs no extra setting. | Letting wildcards match them: `platform/**` would clone every archived project in it. A separate key such as `include_archived`: a third list to know. Never cloning them: they have to be cloned by hand on every machine. |
| One sync at a time per root, with a lock held by the operating system | Two runs would clone the same repos and remove each other's unfinished clones. | Letting them race. A file that marks a running sync: it stays behind when a run is killed, and blocks the next one. Waiting for the first run: an unattended run could hang. |
| Ctrl-C stops git explicitly | Git runs detached from the terminal so it cannot prompt (P-2), so Ctrl-C does not reach it. | Leaving it running: it goes on using the network and disk, unseen. Letting git hold the lock too: helpers that git leaves running, such as its credential cache, would keep the root locked after the sync. |
| On Windows, a hidden copy of gitctl sends Ctrl-C to git | Git only cleans up when it gets Ctrl-C, which has to come from a process in git's own hidden console. gitctl cannot leave its own console for that. | Ending git at once: `.git/index.lock` stays, and the next sync of that repo fails. Deleting the lock file: it could belong to a git that the user runs. |
| One `--timeout` for fetching and cloning | One setting to know. A repo too large for the default needs it raised once, in the config. | A separate, longer limit for clones: one more flag and config key for a rare case. |
