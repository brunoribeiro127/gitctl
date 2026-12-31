# 000 - Foundation

| Field      | Value      |
|------------|------------|
| Status     | Accepted   |
| Depends on | -          |
| Criteria   | -          |
| Updated    | 2026-12-31 |

Every other spec must obey this one. Feature specs cite principles by ID
(`P-1`) and must not contradict them. New principles get new IDs; existing IDs
are never reused or renumbered.

## Purpose

gitctl makes working in a multi-repo setup as easy as working in one
repository: keeping many repos up to date, seeing their state at a glance, and
acting on them together.

The first capability is sync: keep a folder of repositories in step with a
group on a git host, cloning what is missing and bringing what exists up to
date, without ever losing local work and without asking questions. It serves
someone with dozens of repositories from one group who is often behind the
default branch or parked on an old feature branch.

Later capabilities build on that folder: seeing state and changes across repos,
running commands in all of them, and working on one feature in several repos at
once, each with its own worktree.

The repos of a root are meant for reading and for staying current on their
default branch. Work happens in worktrees, outside those clones. gitctl does not
enforce this: a clone someone works in is still safe.

gitctl runs on macOS, Linux and Windows.

## Glossary

| Term | Meaning |
|------|---------|
| Root | A folder managed by gitctl, marked by a `.gitctl/` directory. Commands find it by walking up from the current folder. |
| Source | Where the list of repositories comes from: provider + host + group, e.g. GitLab, `gitlab.com`, `acme`. The group can be left out for a company's own host. A root has exactly one. |
| Repo | One git repository under a root, identified by its path relative to the root, e.g. `platform/api-gateway`. |
| Default branch | The branch the host marks as default (`main`, `master`, ...). Never assumed from the name. |
| Outcome | The single result of processing one repo in one run, e.g. `updated`, `skipped:dirty`. |
| Warning | Extra information attached to an outcome, e.g. `remote-mismatch`. A repo has zero or more warnings. |

## Principles

| ID | Principle | Consequence |
|----|-----------|-------------|
| P-1 | **Never lose local work by default.** | Uncommitted changes, untracked files and unpushed commits are never discarded unless the user passes an explicit destructive flag (`--reset`). Even then, gitctl stashes first and prints how to recover discarded commits. The one exception is removing a clone from disk, which cannot be undone: it needs `--force` and the name of the repo when local work would be lost. |
| P-2 | **Never prompt.** | gitctl runs unattended. There are three exceptions, all only in an interactive terminal: confirming a destructive flag or command, `gitctl auth login`, which hands the terminal to the host's own CLI, and `gitctl config edit`, which hands it to the user's editor and asks whether to edit again after a mistake. Without a terminal, `auth login` and `config edit` fail, and a destructive flag or command also needs `--yes`. Git and SSH are run so they cannot prompt either. |
| P-3 | **Never store secrets.** | gitctl never asks for, reads or stores a token. Logging in to a host, and keeping the token, is left to the host's own CLI. |
| P-4 | **Never change the user's git or SSH setup.** | gitctl does not write global or repo git config, does not set or override `GIT_SSH_COMMAND`, and does not rewrite remotes unless explicitly asked. `includeIf`, `insteadOf`, credential helpers and `~/.ssh/config` apply as they would in a terminal. |
| P-5 | **Use the git binary.** | All git operations run the user's `git` executable. |
| P-6 | **Safe by default, aggressive by opt-in.** | The default does everything that is provably safe and reports the rest. Each step up in aggressiveness is a separate, named flag. |
| P-7 | **One repo failing never stops the run.** | Each repo is processed independently. The run always ends with a full summary. |
| P-8 | **Idempotent.** | Running the same command twice in a row with no remote changes reports `up-to-date` and changes nothing the second time. |
| P-9 | **Output is a contract.** | Outcome codes, warning codes, JSON fields and exit codes are documented and stable. Changing them is a breaking change. |
| P-10 | **Every repo gets a reason.** | Anything not updated is reported with a specific reason code, never silently skipped. |
| P-11 | **Data from hosts is untrusted.** | Paths, names and URLs from a host are validated before use: paths always stay inside the root, and values passed to git can never be read as options. |

## Architecture

```
crates/
  gitctl/        binary: argument parsing (clap), rendering text and JSON, exit codes,
                 manual pages and completion scripts
  gitctl-core/   library: config, sources, git operations, sync engine
xtask/           development tasks, such as generating the CLI reference for the docs
```

| Rule | Detail |
|------|--------|
| Core never prints. | Core returns data (outcomes, warnings, summaries). Only the binary writes to stdout/stderr. Core emits diagnostics through `tracing`, shown with `-v`. |
| Core does not depend on clap or on rendering crates. | Enforced by the crate boundary. |
| Git runs through one module. | One module in core owns spawning git, its environment, timeouts and output parsing. Nothing else spawns git. |
| I/O is mockable. | Running git, running the host's CLI and reading the clock sit behind traits, so the sync engine is tested without a network. |
| Expected conditions are outcomes, not errors. | A dirty or diverged repo is a normal outcome. Errors are reserved for failures: a fetch that fails, an unreadable config. |
| Concurrency uses OS threads. | Work is git processes and a few calls to the host's CLI, so a bounded thread pool processes repos. No async runtime. |

## Root layout

```
<root>/
  .gitctl/
    config.toml     written by init, edited by hand
  platform/
    api-gateway/    repo path = namespace path with the source group stripped
  backend/
```

- Commands look for `.gitctl/` in the current folder and its parents, like git looks for `.git`.
- A folder whose `.git` is a file (a linked worktree) is not a repo, but a second checkout of one. Commands that work on a whole root leave it out, and sync never touches it. Other commands may work on worktrees in a folder made of them, such as a workspace, when their spec says so.
- gitctl may keep its own data inside `.gitctl/`. The spec that first needs it defines what it holds and its format.

The config describes the source (provider, host, group) and sync defaults. Its format is owned by the spec that introduces it.

## Listing a group

These rules hold for every provider. Provider specs only add what is specific to
their host.

- Forks that belong to the group are included, like any other repo.
- Archived repos are left out, unless the user names them.
- A list that could not be read to the end is a failure, never a shorter list.

## Output contract

| Aspect | Rule |
|--------|------|
| Formats | `-o text` (default) and `-o json`. |
| Text | Colors and progress only when stdout is a terminal and `NO_COLOR` is not set. Piped text is plain, one line per repo, stable codes. |
| JSON | One document per run on stdout, with a schema `version`. Commands that process repos add one entry per repo and a summary. Diagnostics never go to stdout. |
| Per repo | Exactly one outcome code, zero or more warning codes, and a human message. |
| Codes | Lowercase, kebab-case, with a category prefix where useful (`skipped:dirty`, `error:fetch`). The full list is owned by the spec that introduces each code. |
| Quiet | `-q` shows only repos whose outcome is not `up-to-date` or that have a warning, plus the summary. |

Shape of a JSON entry. Fields may be added, never renamed or removed:

```json
{
  "repo": "platform/api-gateway",
  "outcome": "switched",
  "message": "switched from feature-x (3 unpushed) to main, fast-forwarded 12 commits",
  "warnings": [{ "code": "remote-mismatch", "message": "origin is acme/gateway, expected acme/platform/api-gateway" }]
}
```

### Exit codes

| Code | Meaning |
|------|---------|
| 0 | The run completed and every repo has a non-error outcome. Skipped repos count as success, and warnings change nothing. |
| 1 | Anything else: at least one repo has an `error:*` outcome, or the run could not start (bad usage, invalid config, root not found, auth failed). |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Rust | Strong types fit the sync state machine, it ships as a single static binary, and it is a good language to learn on a well-bounded, I/O-bound tool. | Go: simpler and faster to start, equally capable for this workload. |
| Call the git binary | Matches the user's terminal exactly: SSH config, credential helpers, `includeIf`, `insteadOf`, partial clone. | `gix` or `git2`: incomplete or divergent handling of SSH config and credential helpers. |
| TOML config | People edit it: TOML is readable, allows comments, and is native to Rust (Cargo.toml). | YAML: `serde_yaml` is deprecated. |
| OS threads for concurrency | The work is waiting on git processes and a few calls to the host's CLI, at a concurrency of about ten. Threads do that with std alone, keep code and stack traces simple, and cost nothing at this scale. | An async runtime (tokio): pays off with thousands of concurrent connections, not here. It adds a large dependency and makes every function that waits async. |
| Reach hosts through their own CLI (`glab`, `gh`) | gitctl never handles a token, and single sign-on and self-hosted hosts work as the user already set them up. | Our own HTTP calls: need token handling and an HTTP dependency, only to serve users without the CLI. Provider SDKs: the same, and uneven quality in Rust. |
| Forks are included | A fork in the group is a repo someone works on, and leaving it out silently would look like a bug. `exclude` already covers the rest. | Leaving forks out, or a flag for them: one more rule to know for what `exclude` does. |
| Separate clones | Each repo follows its own default branch, and new repos appear by themselves. | One parent repo with a submodule per repo: pins each to a commit, so every change needs another commit in the parent, and git does not fully support worktrees with submodules. |
| Hidden `.gitctl/` directory | Marks the root like `.git`, has room for gitctl's own data, and cannot collide with a repo name. | A single config file: no room for anything else. A visible `gitctl/` folder: collides with a repo named `gitctl`. |
| Two-crate Cargo workspace | Enforces the core/binary boundary from day one and lets other frontends reuse core. Cheap to set up now. | Single crate: faster to start, but a restructure later. More crates: premature. |
| Two exit codes | Scripts need to know whether everything went fine. What went wrong is in the per-repo outcomes and the message on stderr. | A separate code for runs that could not start: few scripts use the difference, and every new failure would need sorting into one of them. |
| Specs at the repo root, decisions inside specs | `docs/` stays user-facing (mdBook). One place for "what" and "why". | Separate ADR files: overlap with specs. Specs under `docs/`: mixes internal drafts with user docs. |
