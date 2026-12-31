# Sync

In a [root](init.md), `gitctl sync` clones every repository of the group that is
missing. It fetches the others and updates their default branch, switching clean
repositories back to it. A repository where that could lose work is skipped,
with the reason. Stashing or discarding work only happens when you ask for it.

Outside a root, it does the same for the repositories below the current folder,
and clones nothing.

```console
$ gitctl sync
platform/accounts      cloned             cloned main
platform/api-gateway   switched           switched from feature-x (3 unpushed) to main, fast-forwarded 12 commits
platform/billing       updated            fast-forwarded main 4 commits, stayed on feature-y (local edits)
platform/ledger        skipped:diverged   main has 2 commits that origin/main does not
platform/web           up-to-date
5 repos: 1 cloned, 1 switched, 1 updated, 1 up-to-date, 1 skipped:diverged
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

## Cloning missing repositories

In a root, gitctl lists the group with `glab` or `gh` and clones each project that is
not on disk to the same path as on the host, without the group: in a root for
`acme`, `acme/platform/web` goes to `platform/web`, and `acme/web` to `web`.
In a root for [a whole host](init.md#a-whole-host), paths keep the group. If the group cannot be
listed, the sync stops before it changes anything.

- **What is left out:** projects that `--include`, `--exclude` or the
  [configuration](configuration.md) leave out, and archived projects. To clone
  an archived project, give its exact path to `--include` or `include`.
- **Deleted repositories:** a repository you delete from disk is cloned again,
  unless `exclude` matches it.
- **Protocol:** SSH or HTTPS, as `glab` or `gh` is set for the host. To change it, run
  `glab config set git_protocol https --host gitlab.com` or
  `gh config set git_protocol https --host github.com`. Your Git and SSH
  configuration apply as usual.
- **Existing clones:** a project that you already cloned elsewhere in the root, or
  that was renamed after you cloned it, is not cloned again.
- **Large repositories:** a clone that takes longer than `--timeout` is stopped.
  Allow more with `--timeout 30m`, or with `timeout` in the configuration.

A repository appears at its path only once its clone is complete. If a sync is
interrupted, the next one removes what was left and clones it again.

To clone nothing, use `--no-clone`. It also works when the group cannot be listed, for
example without a login. Only one sync can run in a root at a time,
and not together with [`gitctl doctor --fix`](doctor.md#repairing).

## How each repository is synced

This applies to the repositories that are already on disk.

The default branch is the one the host says it is, so a change there is followed.
Every repository is fetched first, and Git updates `origin/HEAD`, which
[`gitctl status`](status.md) reads. Then the first matching situation applies:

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
| `cloned` | It was missing and has been cloned. |
| `switched` | Switched from another branch to the default branch. |
| `updated` | The default branch was fast-forwarded. |
| `reset` | Local state was stashed and the default branch reset to `origin` (`--reset`). |
| `fetched` | Fetched, and nothing else changed (`--fetch-only`). |
| `up-to-date` | Nothing to do. |
| `skipped:no-origin` | The repository has no `origin` remote. |
| `skipped:no-default-branch` | `origin` does not name a default branch, or the clone does not fetch that branch. |
| `skipped:cloned-elsewhere` | Not cloned, because another folder of the root has it. The message says which. |
| `skipped:path-taken` | Not cloned, because something else is at its path. |
| Other `skipped:` codes | Left as it was, for the reason in the table above. |
| `error:clone` | The clone failed, for example because of authentication. Nothing is left at its path. |
| `error:unsafe-remote` | The host gave a path or URL that is not safe to use, so the repository was left alone. |
| `error:fetch` | The fetch failed, or the host could not be asked for the default branch, for example because of authentication. |
| `error:timeout` | A Git operation ran longer than `--timeout`. |
| `error:git` | Git failed unexpectedly. The message shows Git's error. |

## Warnings

In a root, sync compares the repositories on disk with the host. One that does not
match is still synced, with a warning after its message:

```console
$ gitctl sync
platform/api-gateway   skipped:cloned-elsewhere   already cloned at platform/gateway, under its old name
platform/gateway       up-to-date                 warning: renamed to platform/api-gateway on the host
platform/web           up-to-date
3 repos: 2 up-to-date, 1 skipped:cloned-elsewhere (1 with warnings)
```

| Warning | Meaning | What to do |
|---------|---------|------------|
| `gone` | The host does not find it: it was deleted, or your login cannot see it. | Check your access, or remove the clone with [`gitctl clean`](clean.md). |
| `renamed` | It has another name on the host, or moved to another group. | Run [`gitctl doctor --fix`](doctor.md#repairing), which moves the folder and updates `origin`. If it left the root, move it out, add it to `exclude`, or remove it with [`gitctl clean`](clean.md). |
| `remote-mismatch` | It is at the path of a project, but its `origin` is another repository. | Run [`gitctl doctor --fix`](doctor.md#repairing), which moves it if it belongs elsewhere in the root. Otherwise, move it out or correct its `origin`. |
| `not-listed` | It is from another group or another host. | Move it out of the root, add it to `exclude`, or remove it with [`gitctl clean`](clean.md). |
| `archived` | It is archived on the host. | To keep it, add its exact path to `include` or `exclude`. Otherwise, remove it with [`gitctl clean`](clean.md). |
| `not-checked` | The host could not be asked about it. | Nothing: the next sync asks again. |

- Each repository has at most one warning, the first that applies. Warnings do not
  change the exit code.
- `exclude` leaves a repository out of the sync, and so of the warnings. A renamed one
  has a line for each name, and a pattern applies to the name on the line.
- With `--no-clone` or `--fetch-only`, a group that cannot be listed does not stop the
  sync. There are then no warnings, and a message on standard error says so.

## Failures

A failure in one repository never stops the others. Git and SSH cannot prompt
for input during a sync: a fetch or clone that would ask for a password fails
instead.

## Options

| Option | Effect |
|--------|--------|
| `--no-clone` | Do not clone missing repositories. If the group cannot be listed, sync what is on disk without [warnings](#warnings). |
| `--fetch-only` | Fetch every repository on disk and change nothing else. Nothing is cloned either. |
| `--no-switch` | Leave clean repositories on their current branch. Their default branch is still fast-forwarded. |
| `--autostash` | When local edits are in the way of a fast-forward, stash them, fast-forward, and restore them. If they conflict, they stay in the stash and the message explains how to recover them. |
| `--reset` | For repositories that are dirty or diverged: stash edits and untracked files, switch to the default branch and reset it to `origin`. The message names any dropped commits. gitctl asks for confirmation; without a terminal, `-y` or `--yes` is required. |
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

- `-q` hides `up-to-date` repositories without a warning from text output. The summary
  still counts them.
- `warnings` has the `code` and the `message` of each warning.
- The exit code is `0` when no repository ended with an `error:*` outcome, and
  `1` otherwise, including when the sync could not start.
- The progress line is shown only in a terminal, so piped output contains only
  the results.

See the [command-line reference](cli.md) for every option.
