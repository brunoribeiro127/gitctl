# Init

`gitctl init` makes a folder the root of a group on a Git host. In a root,
[`gitctl sync`](sync.md) works on every repository of the root, from any folder
in it, with the settings in its [configuration](configuration.md).

```console
$ gitctl init gitlab.com/acme work
created work/.gitctl/config.toml for gitlab.com/acme: 42 repos (3 archived left out), run `gitctl sync` to clone them
```

The first argument is the host and the group, which can be a subgroup such as
`gitlab.com/acme/platform`. The second is the folder, which is created if it
does not exist. Without it, the current folder becomes the root. A folder that
already has repositories in it can become a root, and they are left as they are.

`gitctl init` does not clone anything: [`gitctl sync`](sync.md) does. A folder that is a repository or a root,
or is inside one, cannot become a root.

## Requirements

gitctl supports GitLab, on `gitlab.com` or self-hosted. It lists the group with
[`glab`](https://gitlab.com/gitlab-org/cli), GitLab's own command-line tool, and
never asks for, reads or stores a token itself. Install `glab` and log in to the
host first:

```console
$ glab auth login --hostname gitlab.com
```

## Which repositories count

Repositories in subgroups are included, at any depth, and so are forks. Archived
projects, projects scheduled for deletion, and projects that another group only
shares with this one are left out.

## Scripting

With `-o json`, `gitctl init` prints a single JSON document:

```json
{
  "archived_left_out": 3,
  "repos_found": 42,
  "root": "/home/ana/work",
  "source": {
    "group": "acme",
    "host": "gitlab.com",
    "provider": "gitlab"
  },
  "version": 1
}
```

The exit code is `0` when the root was created and `1` otherwise.
