# List

`gitctl list`, or `gitctl ls`, shows the repositories on disk. It does not contact
the host, and works in a [root](init.md) or in any other folder.

```console
$ gitctl list
ana/web             cloned
platform/accounts   cloned
2 repos: 2 cloned
```

Repositories that the [configuration](configuration.md) leaves out are shown as
`excluded`. Those that you cloned yourself, and that the host does not list, are
shown too.

## What the host has

In a root, `--remote` asks the host for the repositories of the group, and says
which of them are on disk:

```console
$ gitctl list --remote
data/etl            missing
platform/accounts   cloned
platform/legacy     archived
sandbox/demo        excluded
4 repos: 1 missing, 1 cloned, 1 archived, 1 excluded
```

| State | Meaning |
|-------|---------|
| `missing` | Not on disk. The next [`gitctl sync`](sync.md) clones it. |
| `cloned` | On disk. The message says if it is archived on the host, or in another folder of the root. |
| `archived` | Archived on the host, so it is not cloned. To clone it, give its exact path to `include`. |
| `excluded` | Left out by the configuration. The message says if it is on disk. |
| `error:unsafe-remote` | The host gave a path or URL that is not safe to use, so it is not cloned. |

`-q` shows only what is missing, which is what the next sync would clone:

```console
$ gitctl list --remote -q
```

## Selecting and scripting

`--include` and `--exclude` select repositories, with
[the same patterns as in sync](sync.md#selecting-repositories), and `-o json` prints
a JSON document. The exit code is `1` if the host cannot be asked or a repository
has an `error:` state, and `0` otherwise.
