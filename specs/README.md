# Specs

Every spec, in build order. New specs copy [`TEMPLATE.md`](TEMPLATE.md).
[`000-foundation.md`](000-foundation.md) holds the rules all specs obey. It has
no acceptance criteria, so it stays Accepted rather than becoming Implemented.

| Spec | Status | Scope |
|------|--------|-------|
| [000-foundation](000-foundation.md) | Accepted | Purpose, principles, architecture, output contract. |
| [001-bootstrap](001-bootstrap.md) | Accepted | Workspace, quality gates, CI, releases, docs site, a binary that prints its version. |
| [002-sync-engine](002-sync-engine.md) | Implemented | Finding the repos below a folder, repo selection (`--include`, `--exclude`), the per-repo sync rules, `--fetch-only`, `--no-switch`, `--autostash`, `--reset`, outcome codes, progress and run summary. |
| [003-roots](003-roots.md) | Implemented | Roots, `init <host/group> [folder]`, config format, listing a GitLab group through `glab`, sync on the whole root. |
| [004-cloning](004-cloning.md) | Implemented | Cloning the repos of the group that are missing. |
| [005-github](005-github.md) | Implemented | GitHub provider through `gh`, for organizations and personal accounts, on `github.com` and a company's own GitHub. `init --provider` for hosts whose name does not tell their kind. |
| [006-whole-host](006-whole-host.md) | Implemented | `init <host>` without a group, for a company's own GitLab or GitHub: a root with the repos of all its groups or organizations. Paths keep the group, e.g. `platform/api`. |
| [007-status](007-status.md) | Implemented | `status`: one line per repo with its state, such as local edits, a branch other than the default one, unpushed commits or being behind. `list` (alias `ls`): the repos on disk, or with `--remote` every repo of the group and whether it is cloned, missing, archived or excluded. `include` and `exclude` move from `[sync]` to the source. |
| [008-exec](008-exec.md) | Implemented | `exec`: run a command in every selected repo, e.g. `git grep` to search all of them, with the output grouped by repo. A command that exits with an error, as `git grep` does when it finds nothing, does not look like a broken repo. |
| [009-remote-matching](009-remote-matching.md) | Implemented | Clones that no longer match the host: renamed, moved, archived, gone, from another group or host, or with a different `origin`. `sync` warns about them and does not clone a renamed repo a second time, and `list --remote` shows the repos on disk that the host does not list. `doctor --fix` (011) does the repairs. |
| [010-prune](010-prune.md) | Implemented | `prune`: delete local branches that are already merged: those whose commits are all in the default branch, and those with a merged merge request on the host that has all their commits, which covers squash merges. A branch that was only deleted on the host is kept, as that does not prove a merge. Only local branches: it never deletes anything on the host. Never deletes the default branch or one that is checked out, and keeps a branch when it cannot be sure. |
| [011-doctor](011-doctor.md) | Implemented | `doctor`: read-only check of git, the config, the host's CLI and its login, and whether git can read the repos, plus what to do about each clone that does not match the host. `doctor --fix` moves a renamed repo to its new path and updates its `origin`, only after checking that it is safe, e.g. that the new path is free, and reconnects its linked worktrees. It also moves a clone that is at the path of another repo of the root. Otherwise it changes nothing and says why. When only the `origin` is old, e.g. after the whole group was renamed, it updates that and moves nothing. |
| [012-clean](012-clean.md) | Implemented | `clean <repo>...`: remove the named clones from disk, or with `--unused` those that are archived or gone from the host. Asks first (`-y`, `--yes` skips that) and keeps clones with work that is not on the host. `-f`, `--force` removes those too, but only when they are named. Never removes a clone that has linked worktrees. `doctor` suggests it where it helps. |
| [013-auth](013-auth.md) | Implemented | `auth login` hands the terminal to the login of the host's own CLI (`glab`, `gh`), and `auth status` says whether that login works and who you are. In a root they know the host, elsewhere you name it. |
| [014-config](014-config.md) | Implemented | `config show`: the settings in effect, defaults included. `config edit`: opens a copy of the config in the editor that git uses, and only saves it if it is valid. |
| 015-workspaces | Planned | `workspace` (alias `ws`) with `new`, `add`, `list` (`ls`), `remove` (`rm`), `prune`, `diff`, which shows what changed in all its repos as a summary or one patch, and `path`, which prints its folder: a folder per feature with a worktree per repo, all on one branch. Seeing the state of a workspace's worktrees, finding broken ones and running a command in all of them are part of these commands, not of `status`, `list`, `doctor` and `exec`. Likely to be split into several specs. |
| 016-azure-devops | Planned | Azure DevOps provider through `az`. The group is an organization, with a folder per project, or a single project. |
| 017-bitbucket | Planned | Bitbucket Cloud provider through Atlassian's `twg`. The group is a workspace, with its repos directly in the root. |

## Not yet planned

- **Across repos:** listing open merge requests.
- **Workspaces:** files to copy and commands to run in a new one, updating its
  branches, opening linked merge requests, jumping to one through a shell
  function.
- **Other:** an agent skill.
