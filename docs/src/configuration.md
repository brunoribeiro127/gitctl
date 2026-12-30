# Configuration

The settings of a root are in `.gitctl/config.toml`. [`gitctl init`](init.md)
writes the source, with every repository in `include`, and you add the rest by
hand. Options such as `--include` apply to one run and never change this file.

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
