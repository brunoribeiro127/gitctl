# Status

`gitctl status` shows which branch every repository is on and what state it is in.
It only reads: it does not contact the host and changes nothing, so you can run it
at any time, even during a sync.

```console
$ gitctl status
platform/accounts      off-default   feature-x, 3 unpushed
platform/api-gateway   dirty         feature-y, 2 edited, 1 untracked, main 4 behind
platform/billing       behind        main, 12 behind
platform/ledger        rebasing      feature-z
platform/web           clean         main
5 repos: 1 rebasing, 1 dirty, 1 off-default, 1 behind, 1 clean
```

In a [root](init.md), it covers the repositories of the whole root, except those
that the [configuration](configuration.md) leaves out. Elsewhere, it covers those
below the current folder. `--include` and `--exclude` select some of them, with
[the same patterns as in sync](sync.md#selecting-repositories).

## States

Each repository has the first state that applies. The message has the branch and
everything else worth knowing.

| State | Meaning |
|-------|---------|
| `rebasing`, `merging`, `cherry-picking`, `reverting`, `bisecting` | The operation is in progress. |
| `dirty` | Tracked files have local edits. Untracked files are counted in the message, but do not make a repository dirty. |
| `detached` | No branch is checked out. |
| `off-default` | A branch other than the default one is checked out. |
| `unpushed` | The current branch has commits that are on no branch of `origin`. |
| `behind` | The default branch is behind `origin`. |
| `clean` | None of these. |
| `error:git` | The repository cannot be read. The message shows Git's error. |

What is unpushed or behind, and which branch is the default one, is as of the last
fetch. To see what is new on the host, fetch first:

```console
$ gitctl sync --fetch-only
$ gitctl status
```

## Only what needs attention

`-q` hides the `clean` repositories. The summary still counts them.

## Scripting

`-o json` prints one document, with a list of the repositories in `repos`, [as in
sync](sync.md#scripting). Each also has the facts behind its message. `null` means
not known, or for `branch`, that none is checked out. This is one of them:

```json
{
  "behind": 4,
  "branch": "feature-y",
  "default_branch": "main",
  "edited": 2,
  "message": "feature-y, 2 edited, 1 untracked, main 4 behind",
  "outcome": "dirty",
  "repo": "platform/api-gateway",
  "unpushed": 0,
  "untracked": 1,
  "warnings": []
}
```

The exit code is `1` if a repository cannot be read, and `0` otherwise: a
repository that needs attention is not an error.
