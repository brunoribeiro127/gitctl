# gitctl

gitctl is a command-line tool for working across many Git repositories as if
they were one.

When your work spans dozens of repositories, keeping them current by hand is
slow and error-prone: default branches move on, repositories are left on old
feature branches, and a single dirty working tree stops a `git pull` loop.
gitctl handles every repository in one command, does only what is safe, and
reports what it did for each one.

gitctl is in development and has no release yet. This documentation covers
what exists today.

## Commands

| Command | Description |
|---------|-------------|
| [`gitctl sync`](sync.md) | Fetch every repository below a folder and update its default branch. |
| [`gitctl completions`](shell.md) | Print the shell completion script for a shell. |
| [`gitctl man`](shell.md) | Print the manual page of gitctl or of one of its commands. |

## Requirements

gitctl runs the `git` installed on your system and uses your existing Git and
SSH configuration as it is. It never changes that configuration.
