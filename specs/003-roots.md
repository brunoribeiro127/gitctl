# 003 - Roots

| Field      | Value                           |
|------------|---------------------------------|
| Status     | Implemented                     |
| Depends on | 000-foundation, 002-sync-engine |
| Criteria   | `ROOT-`                         |
| Updated    | 2026-12-30                      |

## Context

Sync (002) works on whatever folder it runs in. It does not know which group on
a git host the repos belong to, so it cannot tell what is missing, and its
settings have to be given on every run.

This spec connects a folder to a group. `gitctl init` records the group in a
config file, and `gitctl sync` then works on that whole folder. Cloning what is
missing builds on this in 004.

## Goals

- `gitctl init <host>/<group>` turns a folder into a root.
- In a root, `gitctl sync` works on every repo of the root, from any folder in
  it, with the settings of the root.
- gitctl never sees or stores a credential (P-3).

## Non-goals

- Cloning: 004. Until then, sync in a root only syncs the repos on disk.
- GitHub: 005. Logging in through gitctl: 012.
- More than one source per root.
- Listing projects without the host's CLI, e.g. with a token.

## Behavior

### Creating a root

`gitctl init <host>/<group> [folder]` works on the current folder, or on
`folder` when given, which is created if it does not exist. The group can be a
subgroup, e.g. `gitlab.com/acme/platform`. No folder is ever named after the
group unless the user asks for it.

It lists the group's projects to prove that the group exists and is readable,
then writes `.gitctl/config.toml` and reports how many repos it found, and how
many archived ones it left out if there are any. It clones nothing: the user can
review the config first, e.g. to exclude repos.

| Situation | Result |
|-----------|--------|
| The folder has files or repos in it | Allowed. They are left as they are. |
| The folder is a root, or is inside one | Exits 1 and changes nothing. |
| The folder is a repo or a linked worktree, or is inside one | Exits 1 and changes nothing. |
| The name of the host does not tell what kind of host it is | Exits 1 and says how to set it (005). |
| The group cannot be listed | Exits 1, says why, and writes nothing. `folder` is not created. |

### Config

```toml
[source]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
include = ["platform/**"]        # optional, and moved here from [sync] by 007
exclude = ["platform/legacy-*"]

[sync]                  # optional, as is every key in it
jobs = 8
timeout = "5m"
```

- `init` writes the source, with `include = ["**"]`: every repo. Everything else is added by hand, and gitctl never
  rewrites the file. Flags apply to one run and are not saved.
- `include` limits the root to the repos it matches, and `exclude` leaves out repos.
  Both can be set, and `exclude` wins.
- `--jobs` and `--timeout` win over the config. `--exclude` adds to it, and
  `--include` narrows it further: it never brings back a repo the config leaves out.
- Destructive flags have no config key: they are given on each run (P-6).
- An unreadable file, an unknown key, an invalid value, or a missing or repeated
  source stops the run before it changes anything. The message names the file and
  the problem.

### Listing the group

Projects are listed through the user's `glab`, which must be installed and
logged in to the host. gitctl never asks it for the token.

The rules of 000 for listing a group apply: forks are included, archived
projects are not. For GitLab:

- Subgroups are included, at any depth.
- Projects scheduled for deletion, and projects that belong to another group and
  are only shared with this one, are left out.

When listing fails, the message says what to do, e.g. log in with `glab`.

Listing a large group takes a while, so in a terminal a line says which group is
being listed. It is gone when the command ends, and piped output and JSON do not
have it.

### Syncing a root

In a root, or any folder inside it, sync works on the whole root, even from
inside a repo. Repo paths, and the globs of `--include` and `--exclude`, are
relative to the root. Outside a root, sync works as 002 says.

## CLI surface

```
gitctl init <host>/<group> [folder]
```

`folder` is relative to the current folder, or to the one given with `-C`.

```
$ gitctl init gitlab.com/acme work
created work/.gitctl/config.toml for gitlab.com/acme: 42 repos (3 archived left out)
```

`gitctl -o json init` prints one document. It has no repo entries, because init
processes none. `version` is the version of the JSON format (000), not of gitctl:

```json
{
  "version": 1,
  "root": "/home/ana/acme",
  "source": { "provider": "gitlab", "host": "gitlab.com", "group": "acme" },
  "repos_found": 42,
  "archived_left_out": 3
}
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| ROOT-001 | Given a folder and a readable group or subgroup, when init runs, then `.gitctl/config.toml` describes the source, the number of repos and of archived ones left out is reported as text or JSON, nothing is cloned, and existing files are untouched. |
| ROOT-002 | Given a `folder` argument, when init runs, then that folder becomes the root, relative to `-C` if given, and is created with its parents if missing. Without the argument, the current folder becomes the root and no folder is created for the group. |
| ROOT-003 | Given a root or a folder inside one, when init runs on it, then it exits 1 and changes nothing. |
| ROOT-004 | Given a folder that is a repo or a linked worktree, or is inside one, when init runs, then it exits 1 and changes nothing. |
| ROOT-005 | Given a group that cannot be listed, when init runs, then it exits 1, says why, and writes nothing, not even `folder`. |
| ROOT-006 | Given `glab` is missing or not logged in, or listing fails part way, when init runs, then it exits 1 and the message says what to do. |
| ROOT-007 | Given a group with nested subgroups and more projects than fit in one response, when init runs, then every project is counted, forks included, except archived ones, ones scheduled for deletion and ones shared from another group. |
| ROOT-008 | Given a config that is unreadable, has an unknown key or an invalid value, or does not have exactly one source, when sync runs, then it exits 1, names the file and the problem, and changes nothing. |
| ROOT-009 | Given `[sync]` values in the config, when sync runs, then they apply, `--jobs` and `--timeout` win over them, and `--exclude` adds to them. |
| ROOT-010 | Given a folder inside a root, including one inside a repo, when sync runs, then it works on the whole root, with paths and globs relative to it. |
| ROOT-011 | Given a folder outside any root, when sync runs, then it behaves as in 002 and does not run `glab`. |
| ROOT-012 | Given a terminal, when init lists a group, then a line says so until it is done. Given piped output or JSON, then there is no such line. |
| ROOT-013 | Given `include` in the config, when sync runs, then only the repos it matches are synced, `exclude` wins over it, and `--include` selects among them. |
| ROOT-014 | Given a group or a whole host, when init runs, then the config has `include = ["**"]`. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| `init` does not clone | A group can hold hundreds of repos. The user sees how many, and can exclude some, before anything is downloaded. | Cloning at once: surprising, and there is no config to exclude repos in yet. |
| The current folder by default, another one on request | A folder that already has clones can become a root, and its repos are kept. This is also how `git init` works. | Always creating a folder named after the group: existing clones would end up outside it and be cloned again, and a subgroup has no obvious name. Requiring a folder: more to type for the common case. |
| List projects through `glab` | gitctl never handles a token, and single sign-on and self-hosted instances work as the user already set them up. | Our own HTTP client: needs token handling and an HTTP dependency, only to serve users without `glab`. |
| Sync covers the whole root from any folder in it | The result does not depend on where it runs, and `--include` narrows it. | Only the current subfolder: closer to 002, but finds nothing when run from inside a repo. |
| `include` and `exclude`, as flags and as config keys | One pair of names to learn, familiar from other tools. | `only`: clearer on the command line, but does not pair with `exclude`. |
| `include` and `exclude` can be combined | They work like the flags of the same name: `include` picks part of a large group, and `exclude` drops some of that. | Allowing one of them: a list of every wanted repo as soon as one in a folder is unwanted. |
| `--include` narrows the `include` of the config | A run never reaches repos the user left out of the root. | Replacing it: one flag could clone hundreds of repos the config was there to avoid. |
| `init` writes `include = ["**"]` | It shows what the root covers, and adding an archived repo to the list keeps the rest. | Leaving it out: adding one repo to `include` would drop all the others. Always adding `**`: `include` could not limit a root to a part of the group. |
| One source per root, as `[source]` | A root is one folder for one group, and another group can have its own root. | A list of sources: suggests that several work, and their repos could want the same path. |
| Unknown config keys are errors | A typo in `exclude` would otherwise clone what the user meant to leave out. | Ignoring or warning about them. |
