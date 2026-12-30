# Exec

`gitctl exec` runs a command in every repository on disk, several at a time, and
shows what it printed in each:

```console
$ gitctl exec -q -- git grep -n old_name
platform/accounts   ok
src/client.rs:42:    old_name(id);
src/client.rs:57:    old_name(other);

platform/web        ok
lib/api.ts:7:import { old_name } from "./legacy";

5 repos: 2 ok, 3 failed
```

The `--` is required. Options of gitctl go before it, and everything after it
belongs to the command.

In a [root](init.md), it covers the repositories of the whole root, except those
that the [configuration](configuration.md) leaves out. Elsewhere, it covers those
below the current folder. `--include` and `--exclude` select some of them, with
[the same patterns as in sync](sync.md#selecting-repositories):

```console
$ gitctl exec --include 'platform/*' -- cargo test
```

> gitctl does not check what the command does, and does not ask before running it.
> `gitctl exec -- git clean -fd` deletes files in every repository.

## The command

- It runs in the folder of each repository. A relative path, such as `./gradlew`, is
  a program in that repository.
- No shell is involved. To use a pipe or a variable, run one:
  `gitctl exec -- sh -c 'git log --oneline | wc -l'`.
- It has no input and no terminal, so editors and password prompts do not work. Run
  such a command in the repository itself.
- It runs in 8 repositories at the same time, or as many as `--jobs` says.
- It is stopped in a repository where it takes longer than 5 minutes, or than
  `--timeout` says. The [configuration](configuration.md#exec) can set both.

On Windows, a script such as `npm.cmd` needs its full name, or `cmd /c` before it.

## Results

| Result | Meaning |
|--------|---------|
| `ok` | The command exited with 0. |
| `failed` | It exited with another code, which the message shows. For a search, this can just mean that it found nothing. |
| `error:timeout` | It took too long and was stopped. |
| `error:start` | It could not be started, for example because it is not installed. |

Repositories are sorted by path. What the command wrote to standard output comes
first, then what it wrote to standard error.

`-q` hides the repositories where the command printed nothing, unless they have an
`error:` result. The summary still counts them.

## Scripting

`-o json` prints one document, with a list of the repositories in `repos`. Each has
the exit code and the output of the command. `exit_code` is `null` if it did not
exit by itself:

```json
{
  "repos": [
    {
      "exit_code": 0,
      "message": "",
      "outcome": "ok",
      "repo": "platform/accounts",
      "stderr": "",
      "stdout": "src/client.rs:42:    old_name(id);\n",
      "warnings": []
    },
    {
      "exit_code": 1,
      "message": "exit code 1",
      "outcome": "failed",
      "repo": "platform/web",
      "stderr": "",
      "stdout": "",
      "warnings": []
    }
  ],
  "summary": {
    "outcomes": {
      "failed": 1,
      "ok": 1
    },
    "repos": 2
  },
  "version": 1
}
```

The exit code of gitctl is `0` if every repository is `ok`, and `1` otherwise.
