# 008 - Exec

| Field      | Value                                                                 |
|------------|-----------------------------------------------------------------------|
| Status     | Implemented                                                           |
| Depends on | 000-foundation, 002-sync-engine, 003-roots, 007-status                |
| Criteria   | `EXEC-`                                                               |
| Updated    | 2026-12-30                                                            |

## Context

Some questions are about all the repos at once: who still calls this function, which
Rust version does each one use, which ones have a license file. Some work is too, such
as running the tests of each repo or the same fix in all of them. Today that takes a
shell loop, which runs one repo at a time, mixes the output, and knows nothing about
the root or its `include` and `exclude`.

## Goals

- `gitctl exec -- <command>` runs a command in every selected repo, several at a time.
- It is clear which output belongs to which repo.
- A command that exits with an error is told apart from one that could not be run.

## Non-goals

- Commands that need a terminal, such as an editor or `git rebase -i`.
- A shell of our own. For pipes and variables, run one: `gitctl exec -- sh -c '...'`.
- Running in the worktrees of a workspace: 015.
- Undoing what a command did.

## Behavior

### Which repos

The same as status (007): in a root, the repos of the whole root from any folder in it,
without those the config leaves out, and elsewhere the repos below the current folder.
`--include` and `--exclude` select among them, e.g. `--include 'platform/*'` for one
folder of a large group. The host is not contacted.

### Running the command

- The command runs in the folder of each repo, with its arguments exactly as given. No
  shell reads them again.
- `--` is required. The options of gitctl go before it, and everything after it belongs to
  the command, so `gitctl exec -- git grep -q x` gives `-q` to `git grep`. Without it,
  nothing runs, and the message shows where it goes.
- A program given as a relative path, such as `./gradlew`, is looked up in each repo.
- It has no input and no terminal, and git and SSH cannot prompt (P-2). The rest of the
  user's environment is passed on, language included.
- `--jobs` says in how many repos it runs at the same time, 8 by default.
- `--timeout` limits the command in each repo on its own, not the whole run. It is 5
  minutes by default. A command that takes longer is stopped with everything it started,
  and the message says how to raise the limit. Ctrl-C stops them too.
- In a root, the user can add `[exec]` to the config by hand to set other defaults.
  Those of `[sync]` do not apply. Options win over the config and count for one run:
  gitctl never saves them.

```toml
[exec]                  # optional, as is every key in it
jobs = 4
timeout = "30m"
```

A command can change or delete anything in the repos. It is the user's own, so gitctl
does not ask or check first. It can run during a sync, and git's own locks apply.

### Outcomes

| Situation | Code |
|-----------|------|
| The command exits with 0 | `ok` |
| It exits with anything else, or is stopped by a signal | `failed` |
| It takes longer than `--timeout` | `error:timeout` |
| It cannot be started, e.g. because there is no such program | `error:start` |

`error:` is for when gitctl could not do its part. With `failed` it did, and the command
itself says that something is wrong, or only that `git grep` found nothing. The message
has the exit code or the signal.

### Output

The results are shown at the end, sorted by path. Each repo has its line, as in other
commands, followed by what the command printed and an empty line. This is an exception
to the one line per repo of 000.

- What the command wrote to standard output comes first, then what it wrote to standard
  error. Both go to the standard output of gitctl.
- The output is passed on as it is. As the command has no terminal, most programs leave
  out colors.
- `-q` leaves out the repos where the command printed nothing, unless they are errors.
  The summary still counts them. This makes a search show only the repos with a match.

JSON is one document with the repos in `repos`, as in other commands. Each also has
`exit_code`, which is `null` without one, `stdout` and `stderr`. Bytes that are not UTF-8 are replaced.

### Exit code

0 if every repo is `ok`, and 1 otherwise. Unlike in 000, a code without `error:` can
make it 1: `failed` does.

## CLI surface

```
gitctl exec [--include <glob>]... [--exclude <glob>]... [-j <n>] [--timeout <duration>] -- <command> [<args>...]
```

```
$ gitctl exec -q -- git grep -n old_name
platform/accounts   ok
src/client.rs:42:    old_name(id);
src/client.rs:57:    old_name(other);

platform/web        ok
lib/api.ts:7:import { old_name } from "./legacy";

5 repos: 2 ok, 3 failed

$ gitctl exec --include 'platform/*' -- test -f LICENSE
platform/accounts   ok
platform/web        failed   exit code 1
2 repos: 1 ok, 1 failed
```

```json
{
  "version": 1,
  "repos": [
    {
      "repo": "platform/accounts",
      "outcome": "ok",
      "message": "",
      "warnings": [],
      "exit_code": 0,
      "stdout": "src/client.rs:42:    old_name(id);\n",
      "stderr": ""
    },
    {
      "repo": "platform/web",
      "outcome": "failed",
      "message": "exit code 1",
      "warnings": [],
      "exit_code": 1,
      "stdout": "",
      "stderr": ""
    }
  ],
  "summary": { "repos": 2, "outcomes": { "failed": 1, "ok": 1 } }
}
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| EXEC-001 | Given several repos, when exec runs a command, then it runs once in the folder of each. |
| EXEC-002 | Given a folder inside a root, when exec runs, then it covers the whole root without the repos the config leaves out. Given a folder outside any root, then it covers the repos below it. `--include` and `--exclude` select among them. |
| EXEC-003 | Given arguments with spaces, quotes, `*` or `$`, when exec runs, then the command gets them unchanged. |
| EXEC-004 | Given options after `--`, when exec runs, then the command gets them, even those that gitctl has too. |
| EXEC-005 | Given a command that exits with 0 in one repo and not in another, when exec runs, then they are `ok` and `failed`, the message and JSON have the exit code, and gitctl exits 1. Given it exits with 0 in all of them, then gitctl exits 0. |
| EXEC-006 | Given a program that does not exist, when exec runs, then the repos are `error:start`, the message names the program, and gitctl exits 1. |
| EXEC-007 | Given a command that takes longer than `--timeout`, or than 5 minutes without it, when exec runs, then the repo is `error:timeout`, everything the command started is stopped, the others still run, and gitctl exits 1. |
| EXEC-008 | Given a command that reads its input or prompts for a password, when exec runs, then it gets none and does not wait. |
| EXEC-009 | Given commands that print at the same time, when exec runs, then the output of each repo is whole, below its line, and the repos are sorted by path. |
| EXEC-010 | Given `-q`, when exec runs, then repos without output are left out unless they are errors, and the summary counts all of them. |
| EXEC-011 | Given `-o json`, when exec runs, then each repo has its `exit_code`, `stdout` and `stderr`, also when the output is not UTF-8. |
| EXEC-012 | Given a relative path to a program that only some repos have, when exec runs, then those run their own and the others are `error:start`. |
| EXEC-013 | Given no command, or a command without `--` before it, when exec runs, then it exits 1, runs nothing and shows how to use it. |
| EXEC-014 | Given `jobs` and `timeout` in `[exec]`, when exec runs in the root, then they apply, `--jobs` and `--timeout` win over them, those in `[sync]` are not used, and the config file is not changed. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Output grouped by repo | It can be read and copied as the command printed it, also when it has many lines. | The repo in front of each line, as `grep` does with files: good for searching, but breaks up diffs, tables and test results. |
| gitctl exits 1 if the command fails in any repo | `gitctl exec -- cargo test && ...` must not go on after a failed test. | Exit 0, as a search without a match is not a failure: hides real failures, and few people look at the exit code of a search. |
| `failed` for a command that exits with an error | It says what happened in one word, and is apart from the `error:` codes, where gitctl could not run the command or had to stop it. | `error:failed`: `-q` would show every repo without a match. `nonzero`: only clear to those who know exit codes. |
| A config section of its own | Tests and builds need other limits than a fetch. | Using `[sync]`: raising the limit for a build would raise it for every fetch. |
| `--` is required | An `--include` typed after the command would go to the command, which would then run in every repo. With `--` required, that is an error before anything runs. | Optional `--`: less to type, but such a mistake can change repos the user meant to leave out. It can still become optional later, while requiring it later would break scripts. |
| No shell | Arguments arrive as typed, and it works the same on Windows. | Running the text with `sh -c`: needs quoting twice, and Windows has no `sh`. |
| 5 minutes per repo by default | A command that hangs in one repo does not block the run for good. The same as in sync. | No limit: an unattended run could hang. |
| Results at the end, with progress in a terminal | The same as sync, and sorted. | Each repo as it finishes: in a different order each time. |
| Standard output and error apart | Scripts that read JSON need the first without warnings in it. | Both mixed as they were written: closer to a terminal, but cannot be taken apart again. |
| No confirmation | The user typed the command. | Asking first: gets in the way of every search, and P-2 keeps prompts for our own destructive flags. |
