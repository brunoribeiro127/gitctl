# 014 - Config

| Field      | Value                                          |
|------------|------------------------------------------------|
| Status     | Implemented                                    |
| Depends on | 000-foundation, 003-roots, 008-exec, 013-auth  |
| Criteria   | `CONFIG-`                                      |
| Updated    | 2026-12-31                                     |

## Context

To change the settings of a root, you have to find `.gitctl/config.toml`, and a mistake only shows
when the next command fails. Settings that you leave out have defaults, which are only in the docs.

## Goals

- `gitctl config show` prints every setting in effect, defaults included.
- `gitctl config edit` opens the config in your editor, and only saves it if it is valid.

## Non-goals

- Reading or changing a single setting: scripts can use `show -o json`.
- New settings, or a config for all roots.
- Checking the config against the host, e.g. whether the group exists: `doctor` does that (011).

## Behavior

Both work in a root and in any folder below it. Elsewhere they exit 1 and say to run `gitctl init`.

### Show

It prints every setting as TOML. Those that the file does not set have their default and the
comment `# default`. The output is itself a valid config.

- `include` is `["**"]` by default, and `exclude` is `[]`.
- A whole host (006) has no `group`, so that line is left out.
- Times use the largest whole unit: `3600s` is shown as `1h`, and `90s` as `90s`.
- Comments in the file are not shown.
- If the config is not valid, it exits 1 with the same message as other commands, such as `sync`.

### Edit

1. gitctl opens a copy of the config in the editor that git uses for commit messages.
2. When you close the editor, gitctl checks the copy. If it is valid, it replaces the config.
3. If not, gitctl says what is wrong and asks `Edit again? [Y/n]`. Yes opens the same copy again.
   No drops your changes.

A config that is already not valid opens too, so you can fix it.

It exits 0 when the config is valid in the end, changed or not. In these cases it says why, leaves
the config alone and exits 1:

- You answer no, or press Ctrl-C at the question.
- The editor fails or cannot be started.
- Something else changed the config while the editor was open. Your changes are dropped.

It also exits 1, without starting the editor, if there is no config file that can be read, no
terminal, or with `-o json`.

While the editor is open, Ctrl-C only goes to the editor. gitctl keeps running.

`edit` is a new exception to "never prompt" (P-2), next to `auth login`.

## CLI surface

```
gitctl config show
gitctl config edit
```

```
$ gitctl config show
[source]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
include = ["**"]
exclude = [] # default

[sync]
jobs = 4
timeout = "5m" # default

[exec]
jobs = 8 # default
timeout = "5m" # default
```

```
$ gitctl config edit
(your editor opens here)
updated .gitctl/config.toml

$ gitctl config edit
(your editor opens here, and you change nothing)
no changes to .gitctl/config.toml

$ gitctl config edit
(your editor opens here, and you type `job = 4`)
error: the config is not valid: TOML parse error at line 8, column 1
  |
8 | job = 4
  | ^^^
unknown field `job`, expected `jobs` or `timeout`
Edit again? [Y/n] n
no changes to .gitctl/config.toml
```

`gitctl config show -o json` prints the following. `group` is `null` for a whole host, and
`defaults` has the keys that the file does not set.

```json
{
  "version": 1,
  "source": {
    "provider": "gitlab",
    "host": "gitlab.com",
    "group": "acme",
    "include": ["**"],
    "exclude": []
  },
  "sync": { "jobs": 4, "timeout": "5m" },
  "exec": { "jobs": 8, "timeout": "5m" },
  "defaults": ["source.exclude", "sync.timeout", "exec.jobs", "exec.timeout"]
}
```

## Acceptance criteria

"Both" means `config show` and `config edit`.

| ID | Given / When / Then |
|----|---------------------|
| CONFIG-001 | Given a root, when both run in it or in a folder below, then they use its config. Given no root, then they exit 1 and say to run `gitctl init`. |
| CONFIG-002 | Given a config that sets only some keys, when show runs, then it prints every setting with the value in effect, and marks those the file does not set as defaults. |
| CONFIG-003 | Given what show printed, when it replaces the config, then the config is valid and has the same settings. |
| CONFIG-004 | Given a timeout of `3600s` and one of `90s`, when show runs, then they are `1h` and `90s`. |
| CONFIG-005 | Given a root for a whole host, when show runs, then the text has no `group`, and in JSON it is `null`. |
| CONFIG-006 | Given `-o json`, when show runs, then stdout is one JSON document with the fields above. |
| CONFIG-007 | Given a config that is not valid, when show runs, then it exits 1 and names the file and the problem. |
| CONFIG-008 | Given a terminal, when edit runs, then a copy of the config opens in the editor that git uses, which can use the terminal. If the copy is valid when the editor closes, it replaces the config, and edit exits 0. If nothing changed, edit says so. |
| CONFIG-009 | Given a copy that is not valid when the editor closes, then edit says what is wrong and asks whether to edit again. Yes or Enter opens the same copy. No or Ctrl-C exits 1 and leaves the config as it was. |
| CONFIG-010 | Given a config that is already not valid, when edit runs, then the editor opens. Once the config is fixed, edit exits 0. |
| CONFIG-011 | Given an editor that fails or cannot be started, when edit runs, then it exits 1, says so, and leaves the config as it was. |
| CONFIG-012 | Given no terminal, `-o json`, or no config file that can be read, when edit runs, then it exits 1, says why, and does not start the editor. |
| CONFIG-013 | Given an open editor, when Ctrl-C is pressed, then the editor and gitctl keep running. |
| CONFIG-014 | Given a config that something else changed while the editor was open, when the editor closes, then edit exits 1, says so, and does not overwrite it. |
| CONFIG-015 | Given an edit that ended with exit code 0 or 1, then no copy is left behind. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| The editor that git uses | There is nothing to set up. It covers `core.editor`, `VISUAL` and `EDITOR`. | Only `VISUAL` and `EDITOR`: opens another editor than git for those who set `core.editor`. A setting of our own: one more to know. |
| Edit a copy, and only save it if it is valid | A mistake never reaches the config, where it would stop every other command. | Editing the file itself, as `git config --edit` does: a mistake stays until it is fixed. |
| Ask whether to edit again | You can go on with what you typed, or give up. | Opening the editor again without asking, as `kubectl edit` does: it is not obvious how to stop. |
| Show prints TOML | It is what you write in the file, so you can copy a line from it. | A table: another format for the same settings. The file as it is: `cat` does that, without the defaults. |
| Defaults have the comment `# default` | You see the value and where it comes from on one line, and the output is still a valid config. | Commented-out lines: look as if the setting is off. No mark: you cannot tell what you set yourself. |
| No `get` and `set` | The file has nine keys and is edited rarely. | `config set`: has to keep comments and handle lists, for little. |
