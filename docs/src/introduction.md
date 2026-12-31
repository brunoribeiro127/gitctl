# gitctl

gitctl is a command-line tool to clone, update and manage all your repositories
from a Git provider. Only GitLab and GitHub are supported for now.

When your work spans dozens of repositories, keeping them current by hand is
slow and error-prone: default branches move on, repositories are left on old
feature branches, and a single dirty working tree stops a `git pull` loop.
gitctl handles every repository in one command, does only what is safe, and
reports what it did for each one.

To install it, see the
[README](https://github.com/brunoribeiro127/gitctl#installation).

## Commands

| Command | Description |
|---------|-------------|
| [`gitctl init`](init.md) | Make a folder the root of a group on GitLab, of an organization or account on GitHub, or of a company's whole host. |
| [`gitctl sync`](sync.md) | Clone what is missing in a root, and update the default branch of every repository in it, or below a folder. |
| [`gitctl status`](status.md) | Show the branch and state of every repository, and which ones need attention. |
| [`gitctl list`](list.md) | List the repositories on disk, or those on the host and whether they are cloned. |
| [`gitctl exec`](exec.md) | Run a command, such as a search or the tests, in every repository. |
| [`gitctl prune`](prune.md) | Delete the local branches that are merged, in every repository. |
| [`gitctl doctor`](doctor.md) | Check that gitctl can work in a root, and repair repositories that were renamed on the host. |
| [`gitctl clean`](clean.md) | Remove repositories from disk that you no longer need, and keep those with work that is nowhere else. |
| [`gitctl auth`](auth.md) | Log in to the Git host of a root, and check that login. |
| [`gitctl config`](configuration.md) | Show every setting of a root, or edit them. |
| [`gitctl completions`](shell.md) | Print the shell completion script for a shell. |
| [`gitctl man`](shell.md) | Print the manual page of gitctl or of one of its commands. |

## Requirements

gitctl runs the `git` installed on your system and uses your existing Git and
SSH configuration as it is. It never changes that configuration. Only `gitctl doctor --fix`
changes the `origin` of a repository, when it was renamed on the host.

`gitctl init`, `gitctl doctor`, `gitctl clean`, `gitctl list --remote`, and `gitctl sync` and `gitctl prune` in a root, also need the command-line tool of
your host, logged in: [`glab`](https://gitlab.com/gitlab-org/cli) for GitLab or
[`gh`](https://cli.github.com) for GitHub. [`gitctl auth login`](auth.md) logs in with it.
