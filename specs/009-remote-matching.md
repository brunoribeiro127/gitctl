# 009 - Remote matching

| Field      | Value                                                            |
|------------|------------------------------------------------------------------|
| Status     | Implemented                                                      |
| Depends on | 000-foundation, 003-roots, 004-cloning, 005-github, 007-status   |
| Criteria   | `MATCH-`                                                         |
| Updated    | 2026-12-31                                                       |

## Context

Repos get renamed, moved to another group and deleted on the host. The clones on disk do
not follow. Today sync takes a renamed repo for a new one: it clones it a second time
under its new name, and keeps updating the old clone, since the host redirects the old
address. A clone of a deleted repo fails to fetch every time, without saying why.

## Goals

- Sync does not clone a renamed or moved repo a second time, as long as the host answers.
- Sync says which clones no longer match the host, and what happened to them.
- `list --remote` also shows the repos on disk that the host does not list.

## Non-goals

- Repairing: moving folders, changing `origin` or deleting clones. The messages say what
  changed. `doctor --fix` (011) repairs it, and `clean` (012) deletes clones.
- Anything outside a root: there is no group to compare with.

## Behavior

### Finding out what happened

A clone belongs to the project that its `origin` points at, compared as in 004. When the
host lists no such project, but `origin` is on the host of the root, gitctl asks the host
about that one repo. GitLab and GitHub both answer an old name with the current one.

- gitctl keeps no record of its own: the host is asked each time.
- Only clones that match no listed project are asked about, so usually few or none.
- "Not found" and "no access" are answers. If asking about a repo fails in another way, that
  clone gets a warning and the run goes on. Only when the group itself cannot be listed does
  the run stop, as in 004.
- An old name that a new repo has taken since is that new repo. The host no longer knows
  about the old one.

### Sync

A project that is on disk under its old name is not cloned. It is
`skipped:cloned-elsewhere`, as in 004, and the message names the clone. The clone has the
warning `renamed`, which names the project, so the two lines point to each other.

`include`, `exclude` and their flags match each line by the name it shows. A rule that
matches one name does not affect the other, and the project is never cloned a second time.

A clone is synced as usual, and gets a warning if one applies:

| Situation | Warning |
|-----------|---------|
| The host does not find it, or is about to delete it | `gone` |
| The host has it under another name, in the group or outside it | `renamed` |
| It is at the path of a listed project, but its `origin` is another repo | `remote-mismatch` |
| It is from another group or another host | `not-listed` |
| It is archived, and neither `include` nor `--include` has its exact path | `archived` |
| Asking the host about it failed | `not-checked` |

- The first that applies is given. The outcome stays what it is, so a deleted repo is
  `error:fetch` with the warning `gone`.
- GitLab renames a repo that it is about to delete, so `gone` comes before `renamed`.
- The host gives the same answer for a repo that was deleted and one that the login cannot
  see. The message names both.
- A root mirrors one group, so a repo from elsewhere does not belong in it. It is still
  synced, and `exclude` leaves it out, warning included.
- A clone without an `origin` gets no warning, as `skipped:no-origin` already says it.
- An `origin` that differs from the project at its path only in the name of the host is not
  warned about, as it can be an alias from the SSH config.
- A clone of an archived repo is synced like any other, as in 004. Naming it in `include`
  says that it is wanted, as for cloning, and ends the warning. So does `exclude`, which
  also stops syncing it.

A clone that is `not-checked` holds nothing back: the others are synced and new projects are
cloned. If it was renamed, this can clone it a second time. The next sync that gets an answer
then warns that the old clone is `renamed`.

### Without cloning

`--no-clone` and `--fetch-only` list the group too, so they give the same warnings. If that
fails, they sync or fetch what is on disk without warnings, and say on stderr that the
clones were not compared with the host, and why. They still work without a login.

### Showing warnings

They are the first warnings of gitctl, so this holds for every command:

- In text, they follow the message on the line of the repo. The summary ends with how many
  repos have one.
- `-q` shows repos with a warning, even when they are `up-to-date`.
- In JSON, they are in `warnings`, as 000 says.
- A warning does not change the exit code.

### List

`list --remote` also shows the repos on disk that belong to no listed project, as
`not-listed`. The message says why: gone, now outside the group, never in it, on another
host, without an `origin`, or not checked because asking failed. `-q` leaves them out.

A project that is on disk under its old name is `cloned`, and the message says where, so
`missing` still means exactly what the next sync clones.

### A renamed group

The hosts do not find a group under its old name, so listing it fails as in 004. The message
also says that the group may have been renamed, and where its name is in the config.

## CLI surface

```
$ gitctl sync
ana/notes              up-to-date                 warning: not in acme, its origin is gitlab.com/ana/notes
platform/api-gateway   skipped:cloned-elsewhere   already cloned at platform/gateway, under its old name
platform/gateway       up-to-date                 warning: renamed to platform/api-gateway on the host
platform/old-tool      error:fetch                repository not found, warning: deleted on the host, or your login cannot see it
platform/web           up-to-date
5 repos: 3 up-to-date, 1 skipped:cloned-elsewhere, 1 error:fetch (3 with warnings)

$ gitctl list --remote
ana/notes              not-listed   not in acme, its origin is gitlab.com/ana/notes
platform/api-gateway   cloned       at platform/gateway
platform/old-tool      not-listed   deleted on the host, or your login cannot see it
platform/web           cloned
4 repos: 2 cloned, 2 not-listed
```

`gitctl sync -o json --include platform/gateway --include platform/web` prints:

```json
{
  "version": 1,
  "repos": [
    {
      "repo": "platform/gateway",
      "outcome": "up-to-date",
      "message": "",
      "warnings": [
        { "code": "renamed", "message": "renamed to platform/api-gateway on the host" }
      ]
    },
    {
      "repo": "platform/web",
      "outcome": "up-to-date",
      "message": "",
      "warnings": []
    }
  ],
  "summary": { "repos": 2, "outcomes": { "up-to-date": 2 } }
}
```

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| MATCH-001 | Given a clone of a repo that was renamed or moved within the group, when sync runs, then it is not cloned again, the new name is `skipped:cloned-elsewhere` with the path of the clone, and the clone is synced with the warning `renamed` and its new name. |
| MATCH-002 | Given a clone of a repo that was moved out of the group, when sync runs, then it is synced with the warning `renamed`, and the message has its new full path. |
| MATCH-003 | Given a clone of a repo that the host does not find, or is about to delete, when sync runs, then it has the warning `gone`, and the others are synced. |
| MATCH-004 | Given a clone at the path of a listed project whose `origin` is another repo, when sync runs, then it is synced with the warning `remote-mismatch`, and the message has both. |
| MATCH-005 | Given clones of a repo that was always outside the group and of one on another host, when sync runs, then they are synced with the warning `not-listed`, and the message has their `origin`. Given `exclude` matches them, then they are neither synced nor warned about. Given a clone through an SSH alias at its own path, or one without an `origin`, then it has no warning. |
| MATCH-006 | Given clones that all belong to listed projects, when sync runs, then the host is asked about none of them. |
| MATCH-007 | Given a host that lists the group but fails when asked about one clone, when sync runs, then that clone is synced with the warning `not-checked`, the others are synced, projects not on disk are cloned, and the exit code is that of the outcomes. When `list --remote` runs, then it shows every repo, and the message of that clone says that asking failed. |
| MATCH-008 | Given `--no-clone` or `--fetch-only` in a root, when sync runs, then nothing is cloned and the warnings are the same as without the flag. Given that the group cannot be listed, then what is on disk is still synced or fetched, without warnings, stderr says why, and the exit code is that of the outcomes. Given a folder outside a root, then the host is not asked. Replaces CLONE-011 and GITHUB-010. |
| MATCH-009 | Given a repo with a warning, when sync runs, then text, `-q` and JSON show it, the summary counts it, and the exit code is that of the outcomes. |
| MATCH-010 | Given repos on disk that belong to no listed project, when `list --remote` runs, then they are `not-listed`, with the reason in the message, and `-q` leaves them out. |
| MATCH-011 | Given a clone of a renamed repo, when `list --remote` runs, then the new name is `cloned` with the path of the clone, and the old one has no line of its own. |
| MATCH-012 | Given a group that the host does not find, when sync or `list --remote` runs, then it exits 1, changes nothing, and the message says that the group may have been renamed. |
| MATCH-013 | Given a new name from the host that is not safe to show or use, when sync runs, then it is shown without control characters, and nothing is written outside the root. |
| MATCH-014 | Given a clone of an archived repo, when sync runs, then it is synced with the warning `archived`, also when only a wildcard matches it. Given its exact path in `include` or `--include`, then it is synced without a warning. Given `exclude` matches it, then it is neither synced nor warned about. |
| MATCH-015 | Given a clone of a repo that was renamed within the group, when sync runs with an include or exclude rule, from the config or a flag, that leaves out only one of its two names, then the other name has its line as in MATCH-001, and the repo is not cloned again. |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| Ask the host about the old name | The host knows, and there is nothing to keep up to date. It also works for clones made before this, or by hand. | Saving the ID of each project in `.gitctl/`: a second truth, and useless for clones that gitctl did not make. Comparing commits: a guess, and wrong for forks. |
| Sync only warns, `doctor --fix` repairs | Moving a folder can break open editors and linked worktrees, and P-4 keeps gitctl from changing `origin` unasked. `--fix` is asking, and can check first that it is safe. | Moving the clone in sync: surprising in an unattended run. |
| The clone keeps syncing under its old name | The redirect of the host makes it work, so nothing is lost by waiting. | Skipping it: it would fall behind because of a name. |
| Clones of archived repos are synced, with a warning unless named | What is on disk is synced, which also gets the last commits from before it was archived. The warning says that nobody works on it any more, and naming it in `include` means the same as for cloning: it is wanted. | Skipping them: an exception to that rule, to save one fetch. No warning: the user may not know that it was archived. |
| Warn about repos from another group or host | A root mirrors one group, so they are likely there by mistake. Moving them out or excluding them ends the warning. | No warning: the mistake goes unnoticed. Skipping them: they would fall behind, and what is on disk is synced. |
| When asking about a clone fails, warn and go on | One clone must not stop the others. At worst a renamed repo is cloned twice, which loses nothing and shows in the next sync. | Stopping the run, or cloning nothing new: one clone would block the rest, to avoid a rare and harmless copy. |
| `not-listed` only in `list --remote` | Plain `list` does not ask the host. | Showing it in status: needs the network. |
| `--no-clone` and `--fetch-only` ask the host, and go on if they cannot | Not cloning is no reason to hide what is known about the clones. | Not asking: faster, but the warnings go missing. Stopping when asking fails: no way left to sync without a login. |
| `include` and `exclude` match the name on the line | One rule for every command, and what is left out is always clear from the output. | Matching a renamed repo by both names: `status` and `exec` do not ask the host, so they would act differently. |
| Two lines for a renamed repo | Each name is where the user may look for it, and leads to the other. It ends when the clone is moved. | One line, on the clone: when a rule leaves the clone out, nothing says why the new name was not cloned. |
