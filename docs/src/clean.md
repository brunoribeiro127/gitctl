# Clean

`gitctl clean` removes repositories from disk that you no longer need. It keeps those
with work that is nowhere else, and says what it found. It never deletes anything on the
host.

```console
$ gitctl clean platform/api platform/web
platform/api   would-remove         ignored files: .env, target/
platform/web   skipped:local-work   1 stash, 2 commits on wip that are not on the host. If they were squashed and merged, run `gitctl prune` first
2 repos: 1 would-remove, 1 skipped:local-work

Remove 1 repo from disk? This cannot be undone. [y/N] y
platform/api   removed              ignored files: .env, target/. The next sync clones it again, add it to exclude to prevent that
platform/web   skipped:local-work   1 stash, 2 commits on wip that are not on the host. If they were squashed and merged, run `gitctl prune` first
2 repos: 1 removed, 1 skipped:local-work
```

It only works in a [root](init.md). Name a repository by its path in the root, as
[`gitctl list`](list.md) shows it, from whichever folder you are in.

| Command | What happens |
|---------|--------------|
| `gitctl clean api web` | Lists what it would remove, asks once, then removes |
| `gitctl clean --unused` | The same, for every repository that is archived or gone from the host |
| `--dry-run` | Only lists what it would remove |
| `--yes` | Does not ask. Needed when there is no terminal, as in a script. |
| `--force` | Also removes local work, after listing it and asking. Needs names. |

## What happens to a repository

The first row that applies gives the outcome:

| The repository | `clean` | With `--force` |
|----------------|---------|----------------|
| Has linked worktrees | Kept: `skipped:worktrees` | Kept: `skipped:worktrees` |
| Git fails in it, for example because it is damaged | Kept: `error:git` | Removed |
| Has local work | Kept: `skipped:local-work` | Removed |
| The host gives no answer | Kept: `skipped:not-checked` | Removed |
| It is gone from the host | Removed, warns that it may be the last copy | Removed, same warning |
| Everything is on the host | Removed | Removed |

## What counts as local work

| In the repository | Local work? |
|-------------------|-------------|
| Edits or untracked files | Yes |
| Edits that `git status` does not show, because of `git update-index --skip-worktree` or `--assume-unchanged` | Yes |
| A stash | Yes |
| A rebase, merge or similar in progress | Yes |
| Commits that are not on the host, on any branch or tag, or on none | Yes |
| Any commit, without an `origin` | Yes |
| Another repository inside its folder, such as a submodule | Yes |
| Ignored files, such as `.env` | No. The message names up to ten of them. |

- **Asks the host:** clean compares your commits with the branches and tags that the host
  has now, not with what you last fetched. If the repository is gone, it uses the last
  fetch.
- **Squashed branches:** a branch that was squashed when it was merged counts as local
  work. Run [`gitctl prune`](prune.md) first, which finds and deletes those.

## Unused repositories

`--unused` takes the repositories that are archived on the host or that it does not find:

```console
$ gitctl clean --unused --dry-run
platform/old-api    would-remove         archived
platform/old-tool   would-remove         gone from the host, this may be the last copy
platform/old-web    skipped:local-work   archived, 1 stash
3 repos: 2 would-remove, 1 skipped:local-work
```

- To keep one, add it to `exclude` in the [configuration](configuration.md). For an
  archived one, its exact path in `include` works too.
- A repository from another group or host is not taken, as you may still use it.
  [`gitctl doctor`](doctor.md) shows those, and you can remove them by name.
- `gone` also means that your login cannot see the repository. If you lost access, it may
  still exist.

## Removing

- A repository is never left half removed at its path, even if you stop clean.
- If some files cannot be deleted, the message says where they are. The next `sync`, or the
  next `clean` that removes something, tries again. If it cannot either, it warns and goes
  on, and you have to delete them.
- Folders that this leaves empty are removed too.
- Clean does not remove anything while a sync or `gitctl doctor --fix` runs in the same root.
  An open question does not block those, and each repository is checked again after you
  answer.

## Outcomes

| Outcome | Meaning |
|---------|---------|
| `removed` | It is no longer on disk. |
| `would-remove` | It would be removed. |
| `skipped:worktrees` | Kept: it has linked worktrees. Remove those with `git worktree remove` first. |
| `skipped:local-work` | Kept: it has local work. |
| `skipped:not-checked` | Kept: the host gave no answer. |
| `error:remove` | It could not be removed, or not completely. |
| `error:git`, `error:timeout` | Kept: Git failed, or took too long. `--force` removes it, unless its list of linked worktrees cannot be read. |

## Scripting

`gitctl clean -o json --yes platform/api` prints one document, and nothing else on standard
output:

```json
{
  "repos": [
    {
      "message": "ignored files: .env, target/. The next sync clones it again, add it to exclude to prevent that",
      "outcome": "removed",
      "repo": "platform/api",
      "warnings": []
    }
  ],
  "summary": {
    "outcomes": { "removed": 1 },
    "repos": 1
  },
  "version": 1
}
```

The exit code is `1` if a repository has an `error:` outcome, if you answered no, or if clean
could not start, for example because a name is not a repository. In the last two cases
nothing is removed. A repository that is kept for its local work does not change it.
