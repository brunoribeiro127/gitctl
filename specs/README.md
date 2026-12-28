# Specs

Every spec, in build order. New specs copy [`TEMPLATE.md`](TEMPLATE.md).
[`000-foundation.md`](000-foundation.md) holds the rules all specs obey. It has
no acceptance criteria, so it stays Accepted rather than becoming Implemented.

| Spec | Status | Scope |
|------|--------|-------|
| [000-foundation](000-foundation.md) | Accepted | Purpose, principles, architecture, output contract. |
| [001-bootstrap](001-bootstrap.md) | Accepted | Workspace, quality gates, CI, releases, docs site, a binary that prints its version. |
| [002-sync-engine](002-sync-engine.md) | Implemented | Finding the repos below a folder, repo selection (`--only`, `--exclude`), the per-repo sync rules, `--fetch-only`, `--no-switch`, `--autostash`, `--reset`, outcome codes, progress and run summary. |
| 003-sources-and-init | Planned | Source model, GitLab and GitHub providers, auth methods, `init <host/group>`, config format, cloning missing repos, matching local repos to remote projects, orphans, SSH access check. |
| 004-status | Planned | Read-only view across repos: branch, ahead/behind, dirty, last sync. |

## Not yet planned

`ls`, `exec`, `prune`, more providers, worktree workspaces, multi-repo diff,
an agent skill, submodules, `auth login`.
