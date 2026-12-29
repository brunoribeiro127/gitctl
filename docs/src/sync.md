# Sync

`gitctl sync` fetches every repository below the current folder and updates
its default branch, switching clean repositories back to it. A repository where
that could lose work is skipped, with the reason. Stashing or discarding work
only happens when you ask for it.

```console
$ gitctl sync
platform/api-gateway   switched           switched from feature-x (3 unpushed) to main, fast-forwarded 12 commits
platform/billing       updated            fast-forwarded main 4 commits, stayed on feature-y (local edits)
platform/ledger        skipped:diverged   main has 2 commits that origin/main does not
platform/web           up-to-date
4 repos: 1 switched, 1 updated, 1 up-to-date, 1 skipped:diverged
```

## Selecting repositories

gitctl syncs every folder whose `.git` is a directory, starting from the
current folder, or from the folder given with `-C <path>`. The starting folder
counts too. Folders inside a repository are not searched.

In a [root](init.md), gitctl syncs the whole root, whichever of its folders you
run it in. Paths are then relative to the root.

To sync only some repositories, select them by path with `--include` and
`--exclude`. Both can be repeated, and `--exclude` takes precedence:

```console
$ gitctl sync --include 'platform/*' --exclude 'platform/legacy-*'
```

| Pattern | Matches |
|---------|---------|
| `*` | Any characters within one folder level |
| `**` | Any number of folder levels |
| `?` | Any single character |

## How each repository is synced

The default branch is the branch that `origin` points its `HEAD` at. Every
repository is fetched first. Then the first matching situation applies:

| Situation | Action | Outcome |
|-----------|--------|---------|
| A rebase, merge, cherry-pick, revert or bisect is in progress | None | `skipped:rebasing`, `skipped:merging`, `skipped:cherry-picking`, `skipped:reverting` or `skipped:bisecting` |
| The local default branch has commits that `origin` does not | None | `skipped:diverged` |
| The default branch is checked out in another worktree | None | `skipped:checked-out-elsewhere` |
| On the default branch, behind `origin` | Fast-forward, unless local edits are in the way | `updated` or `skipped:dirty` |
| On another branch, with no local edits | Switch to the default branch and fast-forward it. The other branch keeps its commits. | `switched` |
| On another branch with local edits, or on a detached `HEAD` | Fast-forward the default branch without checking it out | `updated` or `up-to-date` |
| On the default branch, up to date | None | `up-to-date` |

Untracked files do not count as local edits. If a fast-forward or switch would
overwrite one, Git refuses and the repository is `skipped:dirty`.

## Outcomes

Each repository ends with exactly one outcome:

| Outcome | Meaning |
|---------|---------|
| `switched` | Switched from another branch to the default branch. |
| `updated` | The default branch was fast-forwarded. |
| `reset` | Local state was stashed and the default branch reset to `origin` (`--reset`). |
| `fetched` | Fetched, and nothing else changed (`--fetch-only`). |
| `up-to-date` | Nothing to do. |
| `skipped:no-origin` | The repository has no `origin` remote. |
| `skipped:no-default-branch` | `origin` does not name a default branch. |
| Other `skipped:` codes | Left as it was, for the reason in the table above. |
| `error:fetch` | The fetch failed, for example because of authentication. |
| `error:timeout` | A Git operation ran longer than `--timeout`. |
| `error:git` | Git failed unexpectedly. The message shows Git's error. |

A failure in one repository never stops the others. Git and SSH cannot prompt
for input during a sync: a fetch that would ask for a password fails with
`error:fetch` instead.

## Options

| Option | Effect |
|--------|--------|
| `--fetch-only` | Fetch every repository and change nothing else. |
| `--no-switch` | Leave clean repositories on their current branch. Their default branch is still fast-forwarded. |
| `--autostash` | When local edits are in the way of a fast-forward, stash them, fast-forward, and restore them. If they conflict, they stay in the stash and the message explains how to recover them. |
| `--reset` | For repositories that are dirty or diverged: stash edits and untracked files, switch to the default branch and reset it to `origin`. The message names any dropped commits. gitctl asks for confirmation; without a terminal, `--yes` is required. |
| `-j`, `--jobs <n>` | Number of repositories synced at the same time. Default: the root's `jobs`, or 8. |
| `--timeout <duration>` | Maximum time for one Git operation, such as `30s`, `5m` or `1h`. Default: the root's `timeout`, or `5m`. |

`--fetch-only`, `--autostash` and `--reset` cannot be combined with each other.

## Scripting

With `-o json`, gitctl prints a single JSON document:

```json
{
  "repos": [
    {
      "message": "fast-forwarded main 4 commits",
      "outcome": "updated",
      "repo": "platform/billing",
      "warnings": []
    }
  ],
  "summary": {
    "outcomes": { "updated": 1 },
    "repos": 1
  },
  "version": 1
}
```

- `-q` hides `up-to-date` repositories from text output. The summary still
  counts them.
- The exit code is `0` when no repository ended with an `error:*` outcome, and
  `1` otherwise, including when the sync could not start.
- The progress line is shown only in a terminal, so piped output contains only
  the results.

See the [command-line reference](cli.md) for every option.
