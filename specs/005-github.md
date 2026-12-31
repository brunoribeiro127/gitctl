# 005 - GitHub

| Field      | Value                                  |
|------------|----------------------------------------|
| Status     | Implemented                            |
| Depends on | 000-foundation, 003-roots, 004-cloning |
| Criteria   | `GITHUB-`                              |
| Updated    | 2026-12-31                             |

## Context

A root (003) can only belong to a GitLab group. Someone whose repos are on
GitHub can sync the ones on disk (002), but has to clone them, and notice new
ones, by hand.

## Goals

- `gitctl init` and `gitctl sync` work with GitHub as they do with GitLab, for
  organizations and personal accounts.
- They work on `github.com` and on a company's own GitHub.
- gitctl never guesses the kind of host: the name tells it, or the user does.

## Non-goals

- More than one source per root, e.g. an organization and a personal account.
- Every repo on a company's own host, without naming a group: 006.
- Choosing repos by GitHub team, topic or language: `include` and `exclude` do
  the choosing.
- Gists and wikis.
- Checking the setup, such as the login and SSH access: 011. Logging in through
  gitctl: 013.
- Renamed or transferred repos: 009.
- Trying it on a real GitHub Enterprise Server, which a company runs itself: there
  is none to test on, so that is only tested against a fake `gh`.

## Behavior

What 003 and 004 say about GitLab holds for GitHub, with `gh` in place of `glab`.
Only the differences are below.

### Accounts

On GitHub, the group is an organization or a personal account, e.g.
`github.com/acme` or `github.com/ana`. gitctl finds out which one it is.

GitHub has no subgroups, so every repo is directly in the root: `acme/web` is
`web`. A group with more than one part, such as `github.com/acme/web`, exits 1
and says that GitHub needs the name of an organization or account.

### Which kind of host

`init` tells the kind of host from its name, ignoring case. The first matching
row applies:

| Host | Provider |
|------|----------|
| `--provider` is given | That one, whatever the name |
| The name ends in `.ghe.com`, where GitHub hosts companies | `github` |
| The name contains `github` and not `gitlab`, e.g. `github.com` or `github.acme.dev` | `github` |
| The name contains `gitlab` and not `github`, e.g. `gitlab.com`, `gitlab.acme.dev` or `acme.gitlab-dedicated.com`, where GitLab hosts companies | `gitlab` |
| Any other, e.g. `git.acme.dev` | None: exits 1 and says to give `--provider` |

This changes 003, where every host other than `github.com` was taken for GitLab.
`init` writes the provider to the config and `sync` reads it from there, so
existing roots work as before.

### Listing the repos

Repos are listed through the user's `gh`, which must be installed and logged in
to the host. gitctl never asks it for the token.

The list has every repo owned by the organization or account that the user's
login can read, public or private. For a personal account this includes:

- the user's own private repos, when it is their account;
- private repos that someone else shared with the user, when it is not.

Repos of other owners that the user works on are not in it. The rules of 000
apply: forks are included, and archived repos are left out unless named.

When the login works but the group cannot be listed, there is one message, whatever
the cause, for GitLab too. GitHub often does not tell a missing account from one the login has no
access to, e.g. because of single sign-on. The message has what `gh` said, which can
include a link to authorize the login, and says that the group may not exist or that
the login may not have access to it.

### Cloning

Repos are cloned over the git protocol, SSH or HTTPS, that `gh` is set to use for
the host.

## CLI surface

```
gitctl init <host>/<group> [folder] [--provider <github|gitlab>]
```

Only `--provider` is new. The help says that the group is a GitLab group or a GitHub
organization or account.

```
$ gitctl init git.acme.dev/platform
error: cannot tell the provider of git.acme.dev from its name. Set it with --provider, to one of: github, gitlab

$ gitctl init github.com/nope
error: cannot list github.com/nope: Not Found (HTTP 404). It may not exist, or your gh login may not have access to it. Check both, then try again

$ gitctl init github.com/acme work
created work/.gitctl/config.toml for github.com/acme: 18 repos (2 archived left out), run `gitctl sync` to clone them
```

```toml
[source]
provider = "github"
host = "github.com"
group = "acme"
```

JSON output has the same fields as for GitLab, with `"provider": "github"`.

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| GITHUB-001 | Given an organization with more repos than fit in one response, when init runs, then the config has the provider `github`, and every repo the login can read is counted, private ones and forks included, except archived ones, which are reported as left out. |
| GITHUB-002 | Given the user's own account, when init or sync runs, then its private repos are included, and repos of other owners are not. |
| GITHUB-003 | Given the account of someone else, when init or sync runs, then its public repos and the private ones shared with the user are included, each once. |
| GITHUB-004 | Given a GitHub group with more than one part, when init runs, then it exits 1, says what is expected, writes nothing and does not run `gh`. |
| GITHUB-005 | Given a host whose name tells its kind, when init runs without `--provider`, then the config has that provider, and init and sync use its CLI with that host. |
| GITHUB-006 | Given `gh` is missing or not logged in to the host, or listing fails part way, when init or sync runs, then it exits 1 before it writes, fetches or clones, and the message says what to do. |
| GITHUB-007 | Given a login that works and a group that does not exist or that it has no access to, when init or sync runs, then it exits 1, and the message has what `gh` said and names both possible causes. |
| GITHUB-008 | Given a root for GitHub, when sync runs, then missing repos are cloned directly into the root, including one named `.github`, and the others are synced as in 002. |
| GITHUB-009 | Given either protocol set in `gh` for the host, when sync runs, then repos are cloned over it. |
| ~~GITHUB-010~~ | ~~Given `--no-clone` or `--fetch-only`, when sync runs in a root for GitHub, then `gh` is not run.~~ Removed: MATCH-008 replaces it. |
| GITHUB-011 | Given a host whose name does not tell its kind, when init runs without `--provider`, then it exits 1, says that the provider cannot be told from the name and which values `--provider` takes, writes nothing and runs neither `gh` nor `glab`. |
| GITHUB-012 | Given `--provider`, when init and then sync run, then that provider is used, whatever the name of the host. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| List everything the login can read | GitHub's plain list of a personal account has only its public repos. Private ones would be missing without a word, which 000 forbids. | Public repos only for personal accounts: simpler, but wrong for the most common case, the user's own account. |
| Tell the provider from the host's name, and require `--provider` when it does not tell | Most names tell, so few people need the flag, and only once per root. When the name says nothing, stopping is better than a wrong guess, whose error would be about the wrong CLI. | Taking unknown hosts for GitLab, as 003 did: a guess. Asking in the terminal: gitctl never prompts (P-2). Asking `glab` and `gh` which one knows the host: depends on what is installed and logged in, and can have two answers. |
| Keep the word "group" for organizations and accounts | One word in the config, JSON and docs for every host. | `owner` or `org` for GitHub: two names for the same key, and JSON that depends on the host. |
| Repos directly in the root | It is their path on the host without the group, the same rule as for GitLab. | A folder named after the account: different from GitLab, and `init` can already be given such a folder. |
