# Doctor

`gitctl doctor` checks that gitctl can work in a [root](init.md), and finds the
repositories that do not match the host. When a sync fails and you do not know why,
start here.

```console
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
```

It changes nothing, unless you ask for it with `--fix`.

## The setup

| Check | It is `ok` when |
|-------|-----------------|
| `git` | Git runs. |
| `config` | The [configuration](configuration.md) of the root is valid. |
| `cli` | `glab` or `gh` runs. |
| `host-access` | `glab` or `gh` can list the repositories of the root. This needs a [login](auth.md) that works. |
| `git-access` | Git can read one of those repositories, over SSH or HTTPS as in a sync. |

A check that fails is an `error`, and says what to do. Those that need it are
`skipped`. The repositories are compared only if Git works and the host could be
asked.

## The repositories

Each repository on disk has the same [warning as in sync](sync.md#warnings), and one
of these outcomes:

| Outcome | Meaning |
|---------|---------|
| `ok` | It matches the host. |
| `fixable` | `--fix` would repair it. The message says how. |
| `fixed` | `--fix` repaired it. The message says how. |
| `needs-attention` | Only you can solve it. The message says what to do. |
| `error:move` | Its folder could not be moved. Nothing was changed. |
| `error:git`, `error:timeout` | Git failed, or took too long. The message says what was already done. |

`--include` and `--exclude` select some of them, with
[the same patterns as in sync](sync.md#selecting-repositories).

## Repairing

```console
$ gitctl doctor --fix --include platform/gateway
git           ok   2.54.0
config        ok   gitlab.com/acme
cli           ok   glab 1.80.0
host-access   ok   4 repos
git-access    ok   over SSH

platform/gateway   fixed   moved to platform/api-gateway, updated origin
1 repo: 1 fixed
```

| Situation | What `--fix` does |
|-----------|-------------------|
| The repository was renamed or moved within the root on the host | Moves its folder to the new path and updates `origin` |
| Only `origin` has an old name, for example because the group was renamed | Updates `origin` |
| It is at the path of another repository of the root | Moves it to its own path. The next sync clones the one that belongs there. |

- **Your work:** local edits, stashes, branches and ignored files move with the folder.
  Linked worktrees keep working. If one is missing, the repository is not moved, and the
  message says what to do.
- **`origin`:** only the path in it changes. The protocol, the user and the host stay as
  you wrote them. gitctl checks first that Git can read the new address.
- **Only when it is safe:** if the new path is taken, for example, the repository is left
  as it was and `needs-attention`, with the reason.
- **Empty folders:** a folder that a move leaves empty is removed. Nothing else is
  deleted. To remove a repository, use [`gitctl clean`](clean.md).
- **If a check fails**, nothing is repaired.
- **SSH aliases:** if `origin` uses an alias from your SSH configuration as its host,
  gitctl does not know which host it is. A renamed repository is then `not-listed`, and
  you have to move it yourself.

`--fix` cannot run at the same time as a sync, a clean that removes something, or another
`--fix` in the same root. Other
commands can, but one that is working in a repository while it is moved can fail for it.

## Scripting

With `-o json`, gitctl prints a single JSON document. This is the one of
`gitctl doctor -o json --include platform/gateway`:

```json
{
  "checks": [
    { "check": "git", "message": "2.54.0", "result": "ok" },
    { "check": "config", "message": "gitlab.com/acme", "result": "ok" },
    { "check": "cli", "message": "glab 1.80.0", "result": "ok" },
    { "check": "host-access", "message": "4 repos", "result": "ok" },
    { "check": "git-access", "message": "over SSH", "result": "ok" }
  ],
  "repos": [
    {
      "message": "would move to platform/api-gateway and update origin",
      "outcome": "fixable",
      "repo": "platform/gateway",
      "warnings": [
        {
          "code": "renamed",
          "message": "renamed to platform/api-gateway on the host"
        }
      ]
    }
  ],
  "summary": {
    "outcomes": { "fixable": 1 },
    "repos": 1
  },
  "version": 1
}
```

`repos` is empty if they could not be compared with the host. `-q` hides what is `ok`
from text output. The exit code is `1` if a check or a repository has an error, or if
doctor could not start. Repositories that are `fixable` or `needs-attention` do not
change it.
