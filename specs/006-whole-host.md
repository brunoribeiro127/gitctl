# 006 - Whole host

| Field      | Value                                              |
|------------|----------------------------------------------------|
| Status     | Accepted                                           |
| Depends on | 000-foundation, 003-roots, 004-cloning, 005-github |
| Criteria   | `HOST-`                                            |
| Updated    | 2026-12-30                                         |

## Context

A root belongs to one group (003, 005). A company with its own GitLab or GitHub
often has no single group that holds everything: its GitLab has several top-level
groups, or its GitHub several organizations, with nothing above them. Its people
need a root per group today, and do not notice when a new group appears.

## Goals

- One root for all the groups of a company's own host.
- New groups and their repos show up on the next sync, like new repos do.
- Nobody sets up a root for all of `github.com` or `gitlab.com`, even by mistake.

## Non-goals

- `github.com` and `gitlab.com` without a group. Every repo there already belongs to
  a group, organization or account, which `init` can be given.
- Several groups of `github.com` or `gitlab.com` in one root. That needs more than one
  source per root.
- The repos in people's personal accounts.
- Repos on disk whose group is gone, or that the user can no longer read: 013.
- Trying it on a real GitHub Enterprise Server: as in 005, only against a fake `gh`.

## Behavior

What 003, 004 and 005 say about a group holds for a whole host. Only the
differences are below.

### Setting up the root

`init` is given a host without a group, e.g. `gitctl init gitlab.acme.dev`. The kind
of host is told as in 005, from its name or from `--provider`.

For `github.com` and `gitlab.com`, `init` exits 1 and asks for a group, without
running `gh` or `glab`. They are open to everyone, so a whole-host root makes no sense
there.

In the config, `group` is left out. This changes 003, where it was required. A config
for `github.com` or `gitlab.com` without `group` is a mistake like any other in the
config: `sync` stops before it changes anything.

### Listing the repos

The list has every repo in a group of the host, or in an organization on GitHub, that
the user's login can read. The user does not have to be a member: repos that everyone
in the company can read are included.

Repos in personal accounts are not in the list, the user's own included. On GitLab and
GitHub, a repo belongs either to a group or to a person:

| Belongs to | Example | How it gets there | In the list |
|------------|---------|-------------------|-------------|
| A group, or an organization on GitHub | `platform/web` | Created in the group, or forked into it | Yes |
| A person | `ana/web` | Ana creates or forks a repo and picks her own username as the place for it | No |

The paths look alike, but the host says which kind each one is, so gitctl does not guess.

Someone who needs one of those repos, e.g. to work on Ana's fork next to the company's
repo, clones it into the root once with `git clone`. From then on sync updates it, as it
does every repo on disk (002).

The other rules stay: forks in a group are included, and archived repos are left out unless
named. If any part of the list cannot be read, the whole listing fails, so that no
group is missing without a word.

### Paths

A repo's path is its full path on the host, group included: `platform/web` on the host
is `platform/web` in the root. Two groups can each have a repo named `web`.

To work with some of the groups, use `include` or `exclude`, e.g.
`include = ["platform/**", "data/**"]`.

### Leaving a group

When the user can no longer read a repo that is on disk, sync does not remove it. Its
fetch fails, so every sync reports an error for it, as in 002, and goes on with the
others. Saying that the repo is no longer on the host, and what to do about it, is for
013.

## CLI surface

```
gitctl init <host>[/<group>] [folder] [--provider <github|gitlab>]
```

```
$ gitctl init gitlab.acme.dev work
created work/.gitctl/config.toml for gitlab.acme.dev: 214 repos (12 archived left out), run `gitctl sync` to clone them

$ gitctl init gitlab.com
error: gitlab.com needs a group, such as gitlab.com/acme. Only a company's own host can be used without one
```

```toml
[[sources]]
provider = "gitlab"
host = "gitlab.acme.dev"
```

In JSON, `group` is `null`:

```json
"source": { "provider": "gitlab", "host": "gitlab.acme.dev", "group": null }
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| HOST-001 | Given a company's GitLab with several top-level groups and more projects than fit in one response, when init runs without a group, then the config has no `group`, and every project in a group that the login can read is counted, member or not, except archived ones, which are reported as left out, and ones scheduled for deletion. |
| HOST-002 | Given a company's GitHub with several organizations, when init runs without a group, then the repos of all of them that the login can read are counted, member or not, except archived ones, which are reported as left out. |
| HOST-003 | Given repos in personal accounts, the user's own included, when init or sync runs for a whole host, then they are neither counted nor cloned. |
| HOST-004 | Given `github.com` or `gitlab.com` without a group, with or without `--provider`, when init runs, then it exits 1, asks for a group, writes nothing and runs neither `gh` nor `glab`. |
| HOST-005 | Given a config for `github.com` or `gitlab.com` without `group`, when sync runs, then it exits 1, names the file and the problem, and changes nothing. |
| HOST-006 | Given a root for a whole host, when sync runs, then missing repos are cloned to their full path on the host, and the others are synced as in 002. |
| HOST-007 | Given two groups that each have a repo of the same name, when sync runs, then both are cloned. |
| HOST-008 | Given `include` or `exclude` with a group, such as `platform/**`, when sync runs, then only the selected repos are cloned and synced. |
| HOST-009 | Given a group created after init, when sync runs, then its repos are cloned. |
| HOST-010 | Given one organization that cannot be listed, or a listing that fails part way, when init or sync runs, then it exits 1 before it writes, fetches or clones, and says why. |
| HOST-011 | Given a repo on disk that the host no longer lists, when sync runs, then it is not removed, and the other repos are synced. |
| HOST-012 | Given JSON output, when init runs for a whole host, then `group` is `null`. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Only on a company's own host | That is where nothing sits above the groups. On `github.com` and `gitlab.com`, leaving the group out is almost always a mistake, and the next sync would clone hundreds of repos. | Allowing it there for the repos the user is a member of: mixes employers, personal and open source repos in one root. Asking to confirm: gitctl never prompts (P-2). |
| Everything the login can read | It is the rule of a group (005), and on a company's host the readable repos are the company's. | Only repos the user is a member of: leaves out those that everyone in the company can read, without a word. |
| Leave out personal accounts | They would add the forks of every colleague. | Including them: `exclude` cannot tell an account from a group by its path. Including the user's own, or the ones named in `include`: one more rule to learn, for repos that can be cloned by hand. |
| Leave `group` out of the config | Nothing to learn, and the same as on the command line. | `group = "*"`: looks like a glob, which `group` does not take. |
| Fail when one organization cannot be listed | A partial list looks complete. | Going on with the others and warning: easy to miss in an unattended run. |
