# 012 - Clean

| Field      | Value                                                                              |
|------------|------------------------------------------------------------------------------------|
| Status     | Implemented                                                                        |
| Depends on | 000-foundation, 003-roots, 004-cloning, 009-remote-matching, 010-prune, 011-doctor |
| Criteria   | `CLEAN-`                                                                           |
| Updated    | 2026-12-31                                                                         |

## Context

Some clones are no longer needed. Deleting the folder by hand is easy, but work that was never
pushed is then lost for good.

## Goals

- `gitctl clean <repo>...` removes the clones you name from disk.
- `gitctl clean --unused` removes those that are archived or gone from the host.
- A clone with work that is nowhere else is kept, and clean says what it found.
- `gitctl doctor` suggests clean where it helps.

## Non-goals

- Deleting anything on the host.
- Changing the config: 014.
- Removing worktrees: 015. Deleting merged branches: 010.

## Behavior

### What happens to a clone

The first row that applies gives the outcome. The message lists everything that was found:

| The clone | `clean` | With `--force` |
|-----------|---------|----------------|
| Has linked worktrees | Kept: `skipped:worktrees` | Kept: `skipped:worktrees` |
| Git fails in it, e.g. because it is damaged | Kept: `error:git` | Removed |
| Has local work | Kept: `skipped:local-work` | Removed |
| The host gives no answer | Kept: `skipped:not-checked` | Removed |
| Its repo is gone from the host | Removed, warns that it may be the last copy | Removed, same warning |
| Everything is on the host | Removed | Removed |

### What local work is

| In the clone | Local work? |
|--------------|-------------|
| Edits or untracked files | Yes |
| Edits that `git status` does not show, because of `git update-index --skip-worktree` or `--assume-unchanged` | Yes |
| A stash | Yes |
| A rebase, merge or similar in progress | Yes |
| Commits that are not on the host, on any branch, tag or detached `HEAD` | Yes |
| Any commit, if the clone has no `origin` | Yes |
| Another repo inside its folder, such as a submodule | Yes |
| Ignored files, such as `.env` | No, but the message names up to ten |

- Clean asks the host which branches and tags it has now. If the repo is gone, it uses what the
  last fetch saw.
- A branch that was squashed when it was merged counts as local work. The message says to run
  `gitctl prune` first.
- If the list of linked worktrees cannot be read, the clone is kept as `error:git`, also with
  `--force`: it could have some.
- With `--force`, the local work that will be lost is listed too. If git fails, the message says
  that it could not be checked.

### Which clones are unused

| What `doctor` finds | Taken by `--unused`? | Does `doctor` suggest clean? |
|---------------------|----------------------|------------------------------|
| `archived` | Yes | Yes |
| `gone` | Yes | Yes |
| `not-listed`: from another group or host | No, you may still use it | Yes |
| `renamed`, and now outside the group | No, it is still active | Yes |
| `renamed` within the group | No, `doctor --fix` repairs it | No |
| `remote-mismatch` | No, its `origin` or path is wrong | No |
| No `origin` | No, it may only exist on this disk | No |
| `not-checked`: the host gave no answer | No, it is shown as `skipped:not-checked` | No |

- `gone` means that the host does not find the repo. No answer is not `gone`.
- Only the host of the root can say `gone`. On another host, a repo that is not found is
  `skipped:not-checked`. The message says to check your access, or to use `--force` if the repo
  was deleted.
- To keep an archived or gone clone, add it to `exclude`. For an archived one, its exact path
  in `include` works too.
- `doctor --fix` never removes a clone.

### What you run

| Command | What happens |
|---------|--------------|
| `gitctl clean api web` | Lists what it would remove, asks once, then removes |
| `gitctl clean --unused` | The same, for every unused clone. If there are none, it says so |
| `--dry-run` | Only lists what it would remove |
| `--yes` | Does not ask |
| `--force` | Also removes local work, after listing it and asking |
| `--force --yes` | Also removes local work, without asking |

These fail with exit code 1, and remove nothing:

| Command | Why |
|---------|-----|
| `gitctl clean` | It needs a name or `--unused` |
| `gitctl clean typo api` | `typo` is not a clone |
| `gitctl clean --unused api` | Use names or `--unused`, not both |
| `gitctl clean --unused --force` | `--force` needs names |
| `gitctl clean --unused`, and the group cannot be listed | It cannot know what is unused |
| `gitctl clean api`, and you answer no | You did not confirm |
| `gitctl clean api` without a terminal | It needs `--yes` |
| `gitctl clean api` outside a root | It only works in a root |

A name is the path of the clone from the root, as `gitctl list` shows it. It can be a clone that
`exclude` matches.

### The lock

Clean takes the lock of the root, like `sync` and `doctor --fix`, but only to remove:

| Step | Holds the lock? |
|------|-----------------|
| Check the clones and list them | No, it changes nothing |
| Wait for your answer | No, it would block every sync |
| Check each clone again and remove it | Yes |

- If another command has the lock, clean fails and removes nothing.
- The second check finds what changed while the question was open.

### Removing

- A clone is never left half removed at its path, also if clean is stopped.
- If some files cannot be deleted, it is `error:remove`, and the message says where they are and
  why.
- The next `sync`, or the next `clean` that removes something, deletes what is left. If it
  cannot, it warns and goes on, and you have to delete it.
- Folders that this leaves empty are removed too, up to the root.
- If the next sync would clone the repo again, the message says to add it to `exclude`.

### Outcomes

| Outcome | Meaning | Exit code |
|---------|---------|-----------|
| `removed` | It is no longer on disk | 0 |
| `would-remove` | It would be removed | 0 |
| `skipped:worktrees` | Kept: it has linked worktrees | 0 |
| `skipped:local-work` | Kept: it has local work | 0 |
| `skipped:not-checked` | Kept: the host gave no answer | 0 |
| `error:remove` | It could not be removed, or not completely | 1 |
| `error:git`, `error:timeout` | Kept: git failed or took too long. `--force` removes it, unless its linked worktrees cannot be read | 1 |

## CLI surface

```
gitctl clean <repo>... [-f | --force] [-y | --yes] [--dry-run]
gitctl clean --unused [-y | --yes] [--dry-run]
```

```
$ gitctl clean platform/api platform/web
platform/api   would-remove         ignored files: .env, target/
platform/web   skipped:local-work   1 stash, 2 commits on wip that are not on the host. If they were squashed and merged, run `gitctl prune` first
2 repos: 1 would-remove, 1 skipped:local-work

Remove 1 repo from disk? This cannot be undone. [y/N] y
platform/api   removed              ignored files: .env, target/. The next sync clones it again, add it to exclude to prevent that
platform/web   skipped:local-work   1 stash, 2 commits on wip that are not on the host. If they were squashed and merged, run `gitctl prune` first
2 repos: 1 removed, 1 skipped:local-work
```

```
$ gitctl clean --unused --dry-run
platform/old-api    would-remove         archived
platform/old-tool   would-remove         gone from the host, this may be the last copy
platform/old-web    skipped:local-work   archived, 1 stash
3 repos: 2 would-remove, 1 skipped:local-work
```

What comes before the answer goes to stderr, so stdout only has the result.

`gitctl clean -o json --yes platform/api` prints:

```json
{
  "version": 1,
  "repos": [
    {
      "repo": "platform/api",
      "outcome": "removed",
      "message": "ignored files: .env, target/. The next sync clones it again, add it to exclude to prevent that",
      "warnings": []
    }
  ],
  "summary": { "repos": 1, "outcomes": { "removed": 1 } }
}
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| CLEAN-001 | Given a clone with everything on the host, when clean runs with its name and `--yes`, then it is `removed`, and the other clones do not change. |
| CLEAN-002 | Given clones that each have one kind of local work, and one that has several, when clean runs, then each is `skipped:local-work`, and the message lists all that it has. |
| CLEAN-003 | Given a branch that was pushed and then deleted on the host without being merged, when clean runs, then the clone is `skipped:local-work`. |
| CLEAN-004 | Given a clone whose repo is gone from the host, when clean runs, then it is `removed` with a warning that it may be the last copy. Given that it also has local work, then it is `skipped:local-work`. |
| CLEAN-005 | Given a host that gives no answer, or a clone from another host that does not find its repo, when clean runs, then the clone is `skipped:not-checked`, and the message has the reason and what to do. |
| CLEAN-006 | Given the kept clones of CLEAN-002 to CLEAN-005, when clean runs with their names and `--force`, then they are `removed`, and the local work is listed before it asks. Given `--yes` too, then it does not ask, and the result lists it. |
| CLEAN-007 | Given a clone with a linked worktree, there or missing, when clean runs, with or without `--force`, then it is `skipped:worktrees`, and the message has the path of the worktree. |
| CLEAN-008 | Given a damaged clone in which git fails, when clean runs, then it is `error:git` and kept, the others are removed, and the exit code is 1. Given `--force` and its name, then it is `removed`, and the message says that it could not be checked. Given that it also has a linked worktree, then it is kept. |
| CLEAN-009 | Given a clone with ignored files, when clean runs, then the message lists them, and they do not keep the clone. |
| CLEAN-010 | Given no name, or a name that is not a clone, is a linked worktree or leads outside the root, when clean runs, then it exits 1, says why, and removes nothing. |
| CLEAN-011 | Given a name that is given twice, one that `exclude` matches, and a current folder below the root, when clean runs, then each clone is removed and shown once. |
| CLEAN-012 | Given a folder that is not in a root, when clean runs, then it exits 1 and says so. |
| CLEAN-013 | Given a terminal, when clean runs with several names, then it asks once. Given an answer other than yes, then it removes nothing and exits 1. |
| CLEAN-014 | Given nothing that can be removed, when clean runs, then it does not ask. |
| CLEAN-015 | Given no terminal and no `--yes`, when clean has something to remove, then it exits 1, says that `--yes` is needed, and removes nothing. |
| CLEAN-016 | Given `--dry-run`, when clean runs, then it shows `would-remove`, does not ask, and changes nothing, also while another command has the lock. |
| CLEAN-017 | Given another command that has the lock, when clean is about to remove, then it exits 1, says so, and removes nothing. |
| CLEAN-018 | Given a question that is open, when a sync runs, then the sync is not blocked. |
| CLEAN-019 | Given a clone that gets local work while the question is open, when the answer is yes, then it is `skipped:local-work`. |
| CLEAN-020 | Given a clone that cannot be removed, when clean runs, then it is `error:remove`, the message says where its files are, the others are removed, and the exit code is 1. |
| CLEAN-021 | Given a clean that was stopped while removing a clone, when the next sync runs, or the next clean that removes something, then no part of that clone is left in the root. Given that it still cannot be deleted, then that run warns with its path and does the rest of its work. |
| CLEAN-022 | Given the last clone in a folder, when it is removed, then the folder is gone too. Given a folder that has anything else, then it stays. |
| CLEAN-023 | Given a clone that the next sync would clone again, when it is removed, then the message says to add it to `exclude`, and the config does not change. |
| CLEAN-024 | Given `-o json`, when clean runs, then stdout is one document with the result of each clone, also when it asked first. |
| CLEAN-025 | Given clones in each situation of the table of unused clones, when clean runs with `--unused --yes`, then only the archived and gone ones are removed, the message says which of the two each was, and those without an answer are `skipped:not-checked`. |
| CLEAN-026 | Given an archived clone whose exact path is in `include`, and archived and gone ones that `exclude` matches, when clean runs with `--unused`, then they are not shown and do not change. |
| CLEAN-027 | Given unused clones with local work or linked worktrees, when clean runs with `--unused`, then they are kept as when they are named. |
| CLEAN-028 | Given `--unused` with `--force` or with a name, or a group that cannot be listed, when clean runs, then it exits 1, says why, and removes nothing. |
| CLEAN-029 | Given no unused clones, when clean runs with `--unused`, then it says so, does not ask, and exits 0. |
| CLEAN-030 | Given clones in each situation of the table of unused clones, when doctor runs, then the message suggests `gitctl clean` with the path of the clone where the table says so, and only there. With `--fix`, no clone is removed. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| `--unused` only takes archived and gone clones | The host says that nobody works on them. Nothing says that about the others. | Also what is in `exclude`: that means that sync leaves a repo alone, not that you no longer need it. |
| One flag, `--unused` | There are only two cases, and the reason is shown for each clone. To remove some of them, name them. | `--archived` and `--gone`: two flags for one task. `--all`: sounds like every clone. |
| `--force` needs names | It deletes work that is nowhere else, so you choose the clone (P-1). | Allowing it with `--unused`: one command could delete the work of many clones. |
| Ask the host what it has now | A branch can be gone from the host since the last fetch. | Going by the last fetch: works offline, but can lose commits. |
| A repo that is gone from the host does not keep the clone | A deleted repo is a common reason to remove its clone, and you see it before you answer. The warning is enough. | Asking for `--force`: it also skips the check for local work. |
| Hold the lock only while removing | An open question must not block a scheduled sync. | From the start: blocks it. No lock: a sync could update a clone while it is removed. |
| Ignored files do not keep the clone | Nearly every clone has some, such as build output. | Keeping it: everyone would always use `--force`. |
| Worktrees keep the clone, even with `--force` | Without the clone they stop working, and they were not named. | Removing them too. |
| A kept clone does not make the exit code 1 | It is the same in every other command. | Exit code 1. |
