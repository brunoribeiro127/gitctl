# 013 - Auth

| Field      | Value                                             |
|------------|---------------------------------------------------|
| Status     | Accepted                                          |
| Depends on | 000-foundation, 003-roots, 005-github, 011-doctor |
| Criteria   | `AUTH-`                                           |
| Updated    | 2026-12-31                                        |

## Context

gitctl reaches a host through its CLI, `glab` or `gh`, which must be logged in. To log in today,
you have to know which CLI the root uses and the exact name of its host.

## Goals

- `gitctl auth login` logs in to the host of the root.
- `gitctl auth status` says whether that login works, and who you are.
- Both take a host by name, so you can log in before `gitctl init`.

## Non-goals

- Tokens: gitctl never asks for, reads or stores one (P-3).
- Logging out, switching accounts, or logging in without a terminal: use `glab` or `gh`.
- Access to the repos, through the host or git: `doctor` checks it (011).

## Behavior

### Which host and CLI

| You run | Host |
|---------|------|
| `gitctl auth login` in a root | The one in the config |
| `gitctl auth login <host>`, anywhere | The one you name |
| `gitctl auth login` outside a root | None: it fails and says to name one |

Without a named host, the config also gives the provider, and so the CLI. For a named host, the
first of these that applies does:

1. `--provider`, which is only allowed with a named host
2. the config of the root, if it is for the same host
3. the name of the host, as in 005

If none applies, it fails and says to give `--provider`. `auth status` follows the same rules.

gitctl uses one login per host. `gh` can keep several accounts for a host: gitctl uses the active
one, which `gh auth switch` changes.

### Login

1. gitctl runs `glab auth login` or `gh auth login` for the host, in your terminal. That CLI asks
   the questions, opens the browser and keeps the token.
2. If that ends well, gitctl checks the login and prints the result, as `auth status` does.

It exits 1 in these cases:

| Case | What happens |
|------|--------------|
| No terminal, or `-o json` | It says why. The CLI is not started. |
| The CLI is not installed | It says where to get it. |
| The login fails, or you cancel it, e.g. with Ctrl-C | The CLI and gitctl both stop. |
| The check afterwards fails | It prints the result of the check. |

### Status

gitctl asks the host, through the CLI, who you are. This shows that the login works now, not
only that there is one.

| Result | Meaning | Message | Exit code |
|--------|---------|---------|-----------|
| `logged-in` | The host knows you | Your user name and the CLI | 0 |
| `not-logged-in` | There is no login, or the host refuses it | The command to log in | 1 |
| `error` | It cannot tell, e.g. the CLI is not installed or the host does not answer | The reason | 1 |

### Messages of other commands

When a login is missing, other commands now say to run `gitctl auth login` instead of
`glab auth login --hostname <host>` or the same with `gh`. They add the host, and `--provider` if
its name does not tell, when there is no root yet, as in `init`. They say it even if the message
of the CLI already names its own command.

## CLI surface

```
gitctl auth login [<host>] [--provider <github|gitlab>]
gitctl auth status [<host>] [--provider <github|gitlab>]
```

```
$ gitctl auth status
gitlab.com   not-logged-in   run `gitctl auth login`

$ gitctl auth login
(glab asks its questions here)
gitlab.com   logged-in   as ana, through glab 1.80.0

$ gitctl auth login git.acme.dev
error: cannot tell the provider of git.acme.dev from its name. Set it with --provider, to one of: github, gitlab
```

`gitctl auth status -o json` prints the following. `user` is `null` unless you are `logged-in`.

```json
{
  "version": 1,
  "host": "gitlab.com",
  "provider": "gitlab",
  "result": "logged-in",
  "user": "ana",
  "message": "as ana, through glab 1.80.0"
}
```

## Acceptance criteria

"Both" means `auth login` and `auth status`.

| ID | Given / When / Then |
|----|---------------------|
| AUTH-001 | Given a root for GitLab or GitHub, when both run in it or in a folder below, then they use the host and the CLI of its config. |
| AUTH-002 | Given a named host, when both run, then the CLI comes from `--provider`, else from a root for the same host, else from the name of the host. |
| AUTH-003 | Given no root and no host, a host whose provider cannot be told, or `--provider` without a host, when both run, then they exit 1, say what to give, and start no CLI. |
| AUTH-004 | Given a terminal, when login runs, then the CLI can ask and read answers in it. Once it ends well, the result of the check is shown, and the exit code is 0 if the login works. |
| AUTH-005 | Given no terminal, or `-o json`, when login runs, then it exits 1, says why, and does not start the CLI. |
| AUTH-006 | Given a CLI that is not installed, a login that fails, or one that ends well but does not work, when login runs, then it exits 1. |
| AUTH-007 | Given a login that waits for an answer, when it gets Ctrl-C, then the CLI and gitctl both stop, and it exits 1. |
| AUTH-008 | Given a login that works, when status runs, then it is `logged-in` with the user name and the CLI, and exits 0. |
| AUTH-009 | Given no login, or one that the host refuses, when status runs, then it is `not-logged-in` with the command to log in, and exits 1. |
| AUTH-010 | Given a CLI that is not installed, or a host that does not answer, when status runs, then it is `error` with the reason, and exits 1. |
| AUTH-011 | Given `-o json`, when status runs, then stdout is one JSON document with the fields above. |
| AUTH-012 | Given a missing login, when init, sync, `list --remote` or doctor runs, then the message has the `gitctl auth login` command that works from there. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Run the login of the host's CLI | It already supports single sign-on, browsers and companies' own hosts. | Our own login: needs tokens, which P-3 rules out. |
| Outside a root, name the host | The commands are about the root. There is always one host, one result and one exit code. | Checking every host that `glab` and `gh` know: their own `auth status` does that. |
| Ask the host who you are | It is the only proof that the login works. | Showing what `glab auth status` or `gh auth status` prints: a different format for each. |
| Check after login | It costs one request, and shows at once if the login does not work. | Trusting the exit code of the CLI: says nothing about the host. |
| Other commands say `gitctl auth login` | One command to know, whatever the host. | The command of each CLI: differs per host. |
| No logout | It is rare, and one command in the CLI. | `auth logout`: also logs out other tools that use the same login. |
