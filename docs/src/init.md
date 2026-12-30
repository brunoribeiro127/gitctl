# Init

`gitctl init` makes a folder the root of a group on a Git host. In a root,
[`gitctl sync`](sync.md) works on every repository of the root, from any folder
in it, with the settings in its [configuration](configuration.md).

```console
$ gitctl init gitlab.com/acme work
created work/.gitctl/config.toml for gitlab.com/acme: 42 repos (3 archived left out), run `gitctl sync` to clone them
```

The first argument is the host and the group:

- On GitLab, a group or a subgroup, such as `gitlab.com/acme/platform`.
- On GitHub, an organization or a personal account, such as `github.com/acme`.

The second is the folder, which is created if it
does not exist. Without it, the current folder becomes the root. A folder that
already has repositories in it can become a root, and they are left as they are.

`gitctl init` does not clone anything: [`gitctl sync`](sync.md) does. A folder that is a repository or a root,
or is inside one, cannot become a root.

## Requirements

gitctl supports GitLab and GitHub, on `gitlab.com`, `github.com` or a company's
own host. It lists the group with the host's own command-line tool, and never asks
for, reads or stores a token itself. Install the tool and log in to the host
first:

| Host | Tool | Log in |
|------|------|--------|
| GitLab | [`glab`](https://gitlab.com/gitlab-org/cli) | `glab auth login --hostname gitlab.com` |
| GitHub | [`gh`](https://cli.github.com) | `gh auth login --hostname github.com` |

## Hosts with another name

gitctl tells the kind of host from its name: it has `gitlab` or `github` in it, or
ends in `.ghe.com`. For any other, give `--provider`, with `gitlab` or `github`:

```console
$ gitctl init git.acme.dev/platform --provider gitlab
```

It is needed only once, since `gitctl init` writes it to the configuration.

## Which repositories count

Every repository of the group that your login can read counts, private ones and
forks included. Archived ones are left out.

- **GitLab:** repositories in subgroups are included, at any depth. Projects
  scheduled for deletion, and projects that another group only shares with this
  one, are left out.
- **GitHub:** for a personal account, private repositories are included if the
  account is yours or if they were shared with you. Repositories of other owners
  that you work on are not.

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
