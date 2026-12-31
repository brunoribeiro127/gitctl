# Configuration

The settings of a root are in `.gitctl/config.toml`. [`gitctl init`](init.md)
writes the source, with every repository in `include`, and you add the rest with
[`gitctl config edit`](#editing). Options such as `--include` apply to one run and
never change this file.

```toml
[source]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
include = ["platform/**"]
exclude = ["platform/legacy-*"]

[sync]
jobs = 8
timeout = "5m"

[exec]
timeout = "30m"
```

If the file has a mistake, such as an unknown key, every command that uses it
stops before it changes anything and says what is wrong.

## Showing

`gitctl config show` prints every setting in effect in this root. Those that the file
does not set have the comment `# default`:

```console
$ gitctl config show
[source]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
include = ["**"]
exclude = [] # default

[sync]
jobs = 4
timeout = "5m" # default

[exec]
jobs = 8 # default
timeout = "5m" # default
```

`gitctl config show -o json` prints a single JSON document. `defaults` has the settings
that the file does not set, and `group` is `null` for a whole host:

```json
{
  "defaults": ["source.exclude", "sync.timeout", "exec.jobs", "exec.timeout"],
  "exec": { "jobs": 8, "timeout": "5m" },
  "source": {
    "exclude": [],
    "group": "acme",
    "host": "gitlab.com",
    "include": ["**"],
    "provider": "gitlab"
  },
  "sync": { "jobs": 4, "timeout": "5m" },
  "version": 1
}
```

## Editing

`gitctl config edit` opens a copy of the file in the editor that Git uses for commit
messages. When you close the editor, the copy replaces the file if it is valid. If not,
gitctl says what is wrong and asks whether to edit again:

```console
$ gitctl config edit
error: the config is not valid: TOML parse error at line 8, column 1
  |
8 | job = 4
  | ^^^
unknown field `job`, expected `jobs` or `timeout`
Edit again? [Y/n]
```

If you answer no, your changes are dropped and the file stays as it was. The same happens
if the editor fails, or if something else changed the file meanwhile.

To use another editor, change it in Git, for example with
`git config --global core.editor "code --wait"`. An editor with its own window needs such
an option, so that gitctl waits until you close the file.

## `[source]`

The group the root belongs to, and which of its repositories every command works
with. A root has exactly one source. `provider` and `host` are required.

| Key | Value |
|-----|-------|
| `provider` | The kind of host: `gitlab` or `github`. |
| `host` | The host, such as `gitlab.com` or `github.com`. |
| `group` | The group or subgroup, such as `acme` or `acme/platform`. On GitHub, the organization or personal account. Left out for [a whole host](init.md#a-whole-host), which `github.com` and `gitlab.com` do not allow. |
| `include` | The repositories to work with, by path in the root. `gitctl init` writes `["**"]`, which is all of them, as is leaving it out. `--include` selects among these. The exact path of an archived project also gets it cloned. |
| `exclude` | Repositories to leave out, even when `include` matches them. `--exclude` adds to it. |

Archived projects are not cloned unless `include` has their exact path. This
takes the whole group and one archived project:

```toml
[source]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
include = ["**", "platform/old-api"]
```

In a large group, use `include` to keep the root to the part you work on. The
patterns are the same as for
[`--include` and `--exclude`](sync.md#selecting-repositories).

## `[sync]`

Defaults for [`gitctl sync`](sync.md). The section and each key in it are
optional.

| Key | Effect |
|-----|--------|
| `jobs` | Number of repositories synced at the same time. `--jobs` takes precedence. |
| `timeout` | Maximum time for one Git operation, such as a fetch or a clone: `30s`, `5m` or `1h`. `--timeout` takes precedence. |

## `[exec]`

Defaults for [`gitctl exec`](exec.md). They are separate from those of `[sync]`,
since tests and builds can take much longer than a fetch. The section and each key
in it are optional.

| Key | Effect |
|-----|--------|
| `jobs` | Number of repositories the command runs in at the same time. `--jobs` takes precedence. |
| `timeout` | Maximum time for the command in one repository. `--timeout` takes precedence. |
