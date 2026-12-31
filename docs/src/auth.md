# Auth

gitctl reaches a Git host through the host's own command-line tool, `glab` for GitLab
and `gh` for GitHub. `gitctl auth` logs in with that tool, and checks the login. gitctl
never asks for, reads or stores a token itself.

```console
$ gitctl auth status
gitlab.com   not-logged-in   run `gitctl auth login`

$ gitctl auth login
(glab asks its questions here)
gitlab.com   logged-in   as ana, through glab 1.80.0
```

## Which host

In a [root](init.md), both commands use the host of the root. Anywhere else, name the
host, for example to log in before the first `gitctl init`:

```console
$ gitctl auth login gitlab.com
```

If the name of the host has neither `gitlab` nor `github` in it, and you are not in a
root for it, also say what kind of host it is:

```console
$ gitctl auth login git.acme.dev --provider gitlab
```

You can be logged in to several hosts, and each root uses the login of its own. For one
host, gitctl uses one login. `gh` can keep several accounts for a host: gitctl uses the
active one, which `gh auth switch` changes.

## Login

`gitctl auth login` starts `glab auth login` or `gh auth login` for the host. That tool asks
the questions, opens the browser and keeps the login. Then gitctl checks that it works.

It needs a terminal. To log in without one, or to log out, use `glab` or `gh` directly.

## Status

`gitctl auth status` asks the host who you are, so it also notices a login that has
expired.

| Result | Meaning | Exit code |
|--------|---------|-----------|
| `logged-in` | The host knows you. | `0` |
| `not-logged-in` | There is no login, or the host refuses it. | `1` |
| `error` | It cannot tell, for example because the tool is not installed or the host does not answer. The message has the reason. | `1` |

To check whether you can also read the repositories of a root, use
[`gitctl doctor`](doctor.md).

## Scripting

`gitctl auth status -o json` prints a single JSON document:

```json
{
  "host": "gitlab.com",
  "message": "as ana, through glab 1.80.0",
  "provider": "gitlab",
  "result": "logged-in",
  "user": "ana",
  "version": 1
}
```

`user` is `null` unless the result is `logged-in`.
