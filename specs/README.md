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
| 007-status | Planned | `status`: branch, ahead/behind and local edits per repo, marking clones with local edits or off their default branch. `list` (alias `ls`): the repos on disk, marking those the config excludes, or with `--remote` every project of the group and whether it is cloned, missing, archived, scheduled for deletion or excluded. Without `--remote`, both work offline. In a root they show its repos, and in a folder of linked worktrees, such as a workspace, they show those. |
| 008-diff | Planned | `diff`: what changed across repos compared with their default branches, as a summary or one patch, for the current branches or a named one. |
| 009-exec | Planned | `exec`: run a command in every selected repo, e.g. `git grep` to search all of them. A command that exits with an error, as `git grep` does when it finds nothing, must not look like a broken repo. |
| 010-doctor | Planned | `doctor`: read-only check of git, the host's CLI and its login, SSH access, the config and broken worktrees. |
| 011-auth | Planned | `auth login` and `auth status`: hand over to the login of the host's own CLI (`glab`, `gh`). |
| 012-prune | Planned | `prune`: delete local branches that are already merged. |
| 013-remote-matching | Planned | Moved, renamed and archived projects, a different `origin`, orphans: warnings in `sync`, listed by `doctor` with what can be fixed, repaired by `doctor --fix`. |
| 014-clean | Planned | `clean [<repo>...]`: remove clones from disk, either every excluded one or the ones named. Asks first (`-y`, `--yes` skips that) and refuses clones with local edits, stashes or unpushed commits. `-f`, `--force` removes those too, but only when they are named. Never removes a clone that has linked worktrees, and points out ignored files, which git cannot bring back. Does not edit the config: it says what to add to `exclude` so that `sync` does not clone the repo again. |
| 015-azure-devops | Planned | Azure DevOps provider through `az`. The group is an organization, with a folder per project, or a single project. |
| 016-bitbucket | Planned | Bitbucket Cloud provider through Atlassian's `twg`. The group is a workspace, with its repos directly in the root. |
| 017-workspaces | Planned | `workspace` (alias `ws`) with `new`, `add`, `list` (`ls`), `remove` (`rm`), `prune` and `path`, which prints a workspace's folder: a folder per feature with a worktree per repo, all on one branch. |

## Not yet planned

- **Across repos:** listing open merge requests.
- **Workspaces:** files to copy and commands to run in a new one, updating its
  branches, opening linked merge requests, jumping to one through a shell
  function.
- **Config:** `config show`, the settings in effect, and `config edit`, which opens
  the user's editor and checks the file afterwards.
- **Other:** an agent skill.
