# gitctl

[![ci](https://img.shields.io/github/actions/workflow/status/brunoribeiro127/gitctl/ci.yml?branch=main)](https://github.com/brunoribeiro127/gitctl/actions/workflows/ci.yml)
[![release](https://img.shields.io/github/v/release/brunoribeiro127/gitctl.svg)](https://github.com/brunoribeiro127/gitctl/releases/latest)
[![license](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue.svg)](#license)
[![codecov](https://codecov.io/github/brunoribeiro127/gitctl/graph/badge.svg)](https://codecov.io/github/brunoribeiro127/gitctl)

**gitctl** is a command-line tool to clone, update and manage all your
repositories from a Git provider. It does only what is safe, and says what it did
for each repository.

Only GitLab and GitHub are supported for now, on `gitlab.com`, `github.com` or a
company's own host.

## Features

- Clone every repository of a GitLab group or a GitHub organization or account,
  and keep their default branches up to date
- See the branch and state of every repository at once
- Run a command, such as a search or the tests, in all of them
- Delete local branches that are merged, also when they were squashed
- Find and repair repositories that were renamed on the host
- Remove repositories you no longer need, but never by accident those with work
  that is nowhere else
- Print JSON for scripts

## Installation

With [Homebrew](https://brew.sh), on macOS or Linux:

```sh
brew install brunoribeiro127/tap/gitctl
```

With the install script, on macOS or Linux:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/brunoribeiro127/gitctl/releases/latest/download/gitctl-installer.sh | sh
```

With the install script, on Windows:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/brunoribeiro127/gitctl/releases/latest/download/gitctl-installer.ps1 | iex"
```

Or download a prebuilt binary for Linux, macOS or Windows from the
[latest release](https://github.com/brunoribeiro127/gitctl/releases/latest).

Or from source, with [Rust](https://rustup.rs) 1.101 or newer:

```sh
cargo install --locked gitctl
```

gitctl uses the `git` on your system, and the command-line tool of your host:
[`glab`](https://gitlab.com/gitlab-org/cli) for GitLab or
[`gh`](https://cli.github.com) for GitHub.

To set up shell completion and read the manual pages, see
[Shell completion and manual pages](https://brunoribeiro127.github.io/gitctl/main/shell.html).

## Usage

Log in to your host, then make a folder for a group and clone its repositories:

```sh
gitctl auth login gitlab.com
gitctl init gitlab.com/acme work
cd work
gitctl sync
```

Later, `gitctl sync` brings all of them up to date, and keeps your work:

```console
$ gitctl sync
platform/accounts      cloned       cloned main
platform/api-gateway   switched     switched from feature-x (3 unpushed) to main, fast-forwarded 12 commits
platform/billing       updated      fast-forwarded main 4 commits, stayed on feature-y (local edits)
platform/web           up-to-date
4 repos: 1 cloned, 1 switched, 1 updated, 1 up-to-date
```

| Command | Description |
|---------|-------------|
| `init`, `config` | Set up a folder for a group, and show or edit its settings |
| `auth` | Log in to the host, and check that login |
| `sync` | Clone what is missing, and update the default branches |
| `status`, `list` | Show the state of the repositories, and which ones there are |
| `exec` | Run a command in every repository |
| `prune`, `clean` | Delete merged branches, and remove repositories from disk |
| `doctor` | Find problems, and repair repositories that were renamed |

For more, see the [documentation](https://brunoribeiro127.github.io/gitctl/) or
run `gitctl help <command>`.

## Contributing

See [CONTRIBUTING.md](https://github.com/brunoribeiro127/gitctl/blob/main/CONTRIBUTING.md). To report a vulnerability, see
[SECURITY.md](https://github.com/brunoribeiro127/gitctl/blob/main/SECURITY.md).

## License

Licensed under either of [Apache License 2.0](https://github.com/brunoribeiro127/gitctl/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/brunoribeiro127/gitctl/blob/main/LICENSE-MIT), at your option.
