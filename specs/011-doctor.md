# 011 - Doctor

| Field      | Value                                                                       |
|------------|-----------------------------------------------------------------------------|
| Status     | Implemented                                                                 |
| Depends on | 000-foundation, 003-roots, 004-cloning, 006-whole-host, 009-remote-matching |
| Criteria   | `DOCTOR-`                                                                   |
| Updated    | 2026-12-31                                                                  |

## Context

When something is wrong with the setup, such as an expired login or an SSH key that is not
loaded, sync fails for that reason, sometimes once per repo. Finding the cause means trying
git, the host's CLI and SSH by hand. And since 009, sync says which clones were renamed on
the host, but the user has to move each one and change its `origin`.

## Goals

- `gitctl doctor` says whether gitctl can work in this root, and what to do if not.
- It lists the clones that do not match the host, and what to do about each.
- `gitctl doctor --fix` repairs the renamed ones, when that is safe.

## Non-goals

- Installing anything, logging in (013) or editing the config (014).
- Deleting clones, such as those that are gone from the host: 012.
- Repairing worktrees that broke in another way: 015.
- Fixing clones without being asked. Sync still only warns.

## Behavior

### Checking the setup

The checks run in this order. When one fails, those that need it are `skipped`.

| Check | It is `ok` when |
|-------|-----------------|
| `git` | git runs. The message has its version. |
| `config` | The config of the root can be read and is valid. The message has the host, with the group if there is one. |
| `cli` | The CLI of the host (`glab` or `gh`) runs. The message has its version. |
| `host-access` | The host's CLI can list the repos of the group, or all of its repos in a root without a group (006). This also needs a login that works. The message has how many there are. |
| `git-access` | git can read one of those repos, over the protocol that sync clones with. It can fail when `host-access` is `ok`, e.g. when the SSH key is not loaded. |

- A failed check is `error`, and its message says what to do, as sync does for the same
  problem.
- `git-access` runs git as sync does, so SSH config, agents and credential helpers apply. Nothing
  is cloned or fetched. It is `skipped` if no repos are listed.
- Doctor only works in a root. Elsewhere it fails and says so.

### Checking the clones

If the repos could be listed, every selected repo on disk is compared with the host, by the
rules of 009. It has the same warning as in sync, and the message says what to do.
`--include` and `--exclude` select repos as in sync.

| Outcome | Meaning |
|---------|---------|
| `ok` | It matches the host. |
| `fixable` | `--fix` would repair it. The message says how. |
| `fixed` | `--fix` repaired it. The message says how. |
| `needs-attention` | It does not match the host, and `--fix` cannot repair it. The message says what to do. It is not an error. |
| `error:move` | Its folder could not be moved. Nothing was changed. |
| `error:git`, `error:timeout` | git failed, or took too long. The message says what was already done. |

A clone is `needs-attention` in these cases:

| Situation | What the message says to do |
|-----------|-----------------------------|
| `gone`: the host does not find it | Check that the login can see the repo, or remove the clone with `gitctl clean` (012). |
| `renamed`, and now outside the group | Move it out of the root, add it to `exclude`, or remove it with `gitctl clean`. |
| It could be repaired, but not safely (see below) | What is in the way, and how to solve it. |
| `not-listed`: from another group or host | Move it out of the root, add it to `exclude`, or remove it with `gitctl clean`. |
| `remote-mismatch`: its `origin` is not the repo that belongs at its path, and not another repo of the root either | Move it out of the root, or correct its `origin`. |
| `archived`: nobody works on it any more, and `include` does not have its exact path | Name it in `include` or `exclude` to keep it, or remove it with `gitctl clean`. |
| `not-checked`: asking the host about it failed | Run doctor again. |
| It has no `origin` | Add one, or add it to `exclude`. |

Without `--fix`, doctor changes nothing and takes no lock.

### Fixing

Clones are repaired when their `origin` tells which repo of the root they are:

| Situation | Repair |
|-----------|--------|
| `renamed`, and the repo has another path in the root now | Move the folder there, reconnect its linked worktrees, then update `origin`. |
| `renamed`, but only `origin` has the old name, e.g. after the group was renamed | Update `origin`. |
| `remote-mismatch`, and `origin` is another repo of the root | Move the folder to the path of that repo, and reconnect its linked worktrees. The next sync clones the repo that belongs where it was. |

In `origin`, only the path of the repo changes. The protocol, user and host stay as the user
wrote them, so a short name from an `insteadOf` rule still works. A clone whose `origin` has an
alias from the SSH config as its host is not known to be on the host of the root (009), so it is
`not-listed` once it is renamed, and not repaired.

A clone is only repaired if all of this holds. Otherwise it is `needs-attention`, nothing
about it changes, and the message says why:

| Condition | Applies to |
|-----------|------------|
| git can read the repo at its new address | Updating `origin` |
| `origin` has one URL, which contains the old path, and no other one to push to | Updating `origin` |
| The new path is free and inside the root, as for cloning (004) | Moving |
| The config does not leave out the new path | Moving |
| None of its linked worktrees is missing | Moving |

- Local edits, stashes, branches and ignored files move with the folder.
- A folder is moved in one step or not at all, never copied.
- Git keeps a list of the linked worktrees in the clone, so doctor knows each one. Those
  outside the folder of the clone stay where they are, and those inside move with it. All
  are reconnected and keep their edits.
- A worktree is missing when nothing is at its path on that list. It cannot be reconnected,
  as that changes a file in its folder. Doctor cannot tell why it is missing, so the message
  names it and says what to do if it was deleted and if it was moved.
- If a step fails after the move, the message says so. The next `--fix` completes a `renamed`
  clone. For a `remote-mismatch`, only reconnecting the worktrees can be left, and the message
  says how to do it.
- If the move leaves the folder that held the clone empty, that folder is removed, and so are
  those above it that become empty, up to the root. Doctor deletes nothing else.
- `--fix` takes the lock of the root, so it does not run during a sync or another `--fix`. A
  sync takes several steps in a clone, such as stashing edits and bringing them back, and a
  move in between would leave them half done.
- The other commands take no lock. One that is working in a clone while it is moved can fail
  for that repo, and works when it is run again.
- The lock is no longer only for sync, so its file is now `.gitctl/root.lock`, not
  `.gitctl/sync.lock`, and the message says that another gitctl command is changing the root.
- If a check fails, nothing is fixed.

### Exit code

`1` if a check or a repo has an error, or the run could not start. Clones that are `fixable`
or `needs-attention` do not change it, as warnings do not in sync.

## CLI surface

```
gitctl doctor [--fix] [--include <glob>]... [--exclude <glob>]...
```

```
$ gitctl doctor
git           ok   2.54.0
config        ok   gitlab.com/acme
cli           ok   glab 1.80.0
host-access   ok   4 repos
git-access    ok   over SSH

ana/notes          needs-attention   move it out of the root, add it to exclude, or run `gitctl clean ana/notes` if you do not need it, warning: not in acme, its origin is gitlab.com/ana/notes
platform/billing   needs-attention   move it out of the root, add it to exclude, or run `gitctl clean platform/billing` if you do not need it, warning: renamed to finance/billing on the host
platform/gateway   fixable           would move to platform/api-gateway and update origin, warning: renamed to platform/api-gateway on the host
platform/web       ok
4 repos: 1 ok, 1 fixable, 2 needs-attention (3 with warnings)

$ gitctl doctor --fix --include platform/gateway
git           ok   2.54.0
config        ok   gitlab.com/acme
cli           ok   glab 1.80.0
host-access   ok   4 repos
git-access    ok   over SSH

platform/gateway   fixed   moved to platform/api-gateway, updated origin
1 repo: 1 fixed
```

`-q` leaves out what is `ok`, checks included.

`gitctl doctor -o json --include platform/gateway` prints:

```json
{
  "version": 1,
  "checks": [
    { "check": "git", "result": "ok", "message": "2.54.0" },
    { "check": "config", "result": "ok", "message": "gitlab.com/acme" },
    { "check": "cli", "result": "ok", "message": "glab 1.80.0" },
    { "check": "host-access", "result": "ok", "message": "4 repos" },
    { "check": "git-access", "result": "ok", "message": "over SSH" }
  ],
  "repos": [
    {
      "repo": "platform/gateway",
      "outcome": "fixable",
      "message": "would move to platform/api-gateway and update origin",
      "warnings": [
        { "code": "renamed", "message": "renamed to platform/api-gateway on the host" }
      ]
    }
  ],
  "summary": { "repos": 1, "outcomes": { "fixable": 1 } }
}
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| DOCTOR-001 | Given a root where everything works, when doctor runs, then every check is `ok`, clones that match the host are `ok`, and the exit code is 0. |
| DOCTOR-002 | Given a config that is not valid, a CLI that is not installed, or a login that does not work, when doctor runs, then that check is `error` with what to do, the checks that need it are `skipped`, no clone is compared, and the exit code is 1. |
| DOCTOR-003 | Given repos that the host lists but git cannot read, when doctor runs, then `git-access` is `error` with what git said, and the exit code is 1. Given that no repos are listed, then `git-access` is `skipped`. |
| DOCTOR-004 | Given a folder outside a root, when doctor runs, with or without `--fix`, then it exits 1, says that it is not a root, and the host is not asked. |
| DOCTOR-005 | Given clones with each of the warnings of 009, and one without an `origin`, when doctor runs, then each has the same warning as in sync, those that `--fix` can repair are `fixable`, the others are `needs-attention` with what to do, and the exit code is 0. |
| DOCTOR-006 | Given any root, when doctor runs without `--fix`, then no file changes, and it also works during a sync. |
| DOCTOR-007 | Given a clone of a repo that was renamed or moved within the group, with local edits, a stash and an ignored file, when `doctor --fix` runs, then it is at the new path with all of them, its `origin` has the new address, and it is `fixed`. The next sync neither warns about it nor clones it again. |
| DOCTOR-008 | Given a group that was renamed, and its new name in the config, when `doctor --fix` runs, then every clone has its new `origin` and none is moved. |
| DOCTOR-009 | Given an `origin` over HTTPS, over SSH, or with a short name from an `insteadOf` rule, when it is updated, then only the path of the repo in it changes. |
| DOCTOR-010 | Given a renamed clone whose new path is taken, leads outside the root or is left out by the config, or with a linked worktree that is missing, when `doctor --fix` runs, then nothing about it changes, it is `needs-attention` with the reason, and the others are fixed. For a missing worktree, the message has its path and what to do if it was deleted or moved. |
| DOCTOR-011 | Given a renamed clone whose `origin` has several URLs, another one to push to, or one without the old path, or whose new address git cannot read, when `doctor --fix` runs, then nothing about it changes and it is `needs-attention` with the reason. |
| DOCTOR-012 | Given a `renamed` clone that was moved but whose worktrees were not reconnected or whose `origin` was not updated, when `doctor --fix` runs again, then it does what is left. |
| DOCTOR-013 | Given a root that was just fixed, when `doctor --fix` runs again, then it changes nothing. |
| DOCTOR-014 | Given a repo that was moved out of the group, when `doctor --fix` runs, then nothing about its clone changes, and it is `needs-attention` with the warning `renamed` and its new full path. |
| DOCTOR-015 | Given a sync or `doctor --fix` that is running in the root, when either of them is started, then it exits 1, says that another gitctl command is changing the root, and changes nothing. |
| DOCTOR-016 | Given a failed check, when `doctor --fix` runs, then nothing is changed. |
| DOCTOR-017 | Given a folder that cannot be moved, when `doctor --fix` runs, then it is `error:move`, its `origin` is unchanged, the others are fixed, and the exit code is 1. |
| DOCTOR-018 | Given `include` and `exclude` in the config or as flags, when doctor runs, then the clones they leave out are neither shown nor changed. |
| DOCTOR-019 | Given a renamed clone with linked worktrees beside it, one of them locked, and one inside its folder, all with local edits, when `doctor --fix` runs, then the clone is moved, and git works in every worktree, with its edits. |
| DOCTOR-020 | Given a move that leaves the folder of the clone's group empty, when `doctor --fix` runs, then that folder is removed. Given that it still has a file or another repo, then it stays. |
| DOCTOR-021 | Given a root for a whole host, when doctor runs, with or without `--fix`, then it checks and repairs as in a root with a group. |
| DOCTOR-022 | Given a clone at the path of one listed repo whose `origin` is another one, when `doctor --fix` runs, then it is moved to the path of the repo in its `origin`, which does not change. Given an `origin` that is not listed, then nothing about it changes and it is `needs-attention`. |
| DOCTOR-023 | Given a clone of an archived repo, when doctor runs, then it is `needs-attention`. Given its exact path in `include`, then it is `ok`. |
| DOCTOR-024 | Given `-o json` or `-q`, when doctor runs, then JSON has the checks and the repos, and `-q` shows only what is not `ok`. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Test access by reading a listed repo with git | It is what sync does, so it finds what would make sync fail. | Running `ssh` to the host: does not use the SSH command from the user's git config, and says nothing about HTTPS. |
| No check of its own for the login | Listing the group is what needs it, and already says how to log in. | Asking the CLI for its login state: it can look fine while the host refuses the group. |
| No repair when `origin` does not say which repo it is | It would be a guess. | Adding the `origin` that belongs at the path, or replacing the one there: it could connect the clone to a repo it has nothing to do with. |
| `--fix` changes `origin` | It is an explicit request, which P-4 allows. | Printing the commands to run: the same work by hand, for each clone. |
| Keep the way `origin` is written | The user may have a short name or another protocol for a reason. | The address from the host: loses that. |
| Move clones with linked worktrees, and reconnect them | Work happens in worktrees, so many clones have some. Git knows where they are and can reconnect each one that is there. | Not moving such clones: `--fix` would skip the ones in use. Moving them with a worktree missing: it would be broken when it comes back. |
| Update `origin` last | If it stops in between, the clone is still found as renamed and can be completed. | `origin` first: the clone would stay at the old path without a warning. |
| `--fix` takes the lock | A sync works in the same folders for minutes, in several steps. | No lock: a sync could stop half way with the user's edits still in a stash. A lock per repo: a move needs two of them, one for a path that does not exist yet, and few commands would gain from it. 015 looks at it again. |
| Do not fix a repo that left the group | It no longer belongs in the root, and where it goes is up to the user. | Updating only its `origin`: hides that it was moved. |
| Only in a root | Outside there is no host to check. `init` already says what is missing. | Checking git and every CLI anywhere: says little about what will work. |
| `fixable` does not fail the run | Sync works with such clones, and warnings never change the exit code. | Exit code 1: a script could not tell a broken setup from an old name. |
