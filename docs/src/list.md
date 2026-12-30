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
shown too. To tell them apart, use `--remote`.

## What the host has

In a root, `--remote` asks the host for the repositories of the group, and says
which of them are on disk. It also shows those on disk that are not in the group:

```console
$ gitctl list --remote
ana/notes              not-listed   not in acme, its origin is gitlab.com/ana/notes
data/etl               missing
platform/accounts      cloned
platform/api-gateway   cloned       at platform/gateway
platform/legacy        archived
sandbox/demo           excluded
6 repos: 1 missing, 2 cloned, 1 archived, 1 excluded, 1 not-listed
```

| State | Meaning |
|-------|---------|
| `missing` | Not on disk. The next [`gitctl sync`](sync.md) clones it. |
| `cloned` | On disk. The message says if it is in another folder of the root, for example under an old name, archived on the host, or has the wrong `origin`. |
| `archived` | Archived on the host, so it is not cloned. To clone it, give its exact path to `include`. |
| `excluded` | Left out by the configuration. The message says if it is on disk. |
| `not-listed` | On disk, but not in the group. The message says why, as the [warnings of sync](sync.md#warnings) do. |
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
