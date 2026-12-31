# Prune

`gitctl prune` deletes the local branches whose work is merged, in every repository.
It also finds branches that were squashed when they were merged. It never deletes
anything on the host.

```console
$ gitctl prune
platform/accounts      pruned       deleted fix-login (in main, was 3f2a91c), new-api (merged in !42, was 77b01de), kept wip
platform/api-gateway   up-to-date   kept feature-y (checked out)
platform/web           up-to-date
3 repos: 1 pruned, 2 up-to-date
```

To see what would be deleted first, use `--dry-run`:

```console
$ gitctl prune --dry-run
```

In a [root](init.md), it covers the repositories of the whole root, except those
that the [configuration](configuration.md) leaves out. Elsewhere, it covers those
below the current folder. `--include` and `--exclude` select some of them, with
[the same patterns as in sync](sync.md#selecting-repositories). It can run during a
sync.

## Which branches are deleted

Each local branch has the first of these that applies:

| Situation | Result |
|-----------|--------|
| It is the default branch | Kept, and not mentioned |
| It is checked out, also in a linked worktree, or a rebase or bisect uses it | Kept: `checked-out` |
| All its commits are in the default branch of `origin` | Deleted: `merged` |
| A merge request, or pull request, into the default branch was merged with all its commits | Deleted: `merge-request` |
| The host could not be asked | Kept: `not-checked` |
| Anything else | Kept: `not-merged` |

- **Fetch first:** prune goes by what was last fetched. With an old state it only keeps
  more branches, so run `gitctl sync` before it for the best result.
- **Merge requests:** in a root, gitctl asks the host through `glab` or `gh` about the
  branches that Git does not know to be merged. It looks for the last commit of the
  branch, so its name does not matter. Outside a root, only Git decides.
- **New branches:** one without commits of its own looks the same as a merged one, so it
  is deleted too, unless it is checked out.
- **Deleted on the host:** this does not prove that a branch was merged, so it is kept.

When gitctl cannot be sure, it keeps the branch. This happens for some branches that
were merged:

- The host changed the branch before merging it, for example with the rebase button of
  GitLab or the button on GitHub that updates a branch, and you did not fetch that.
- `origin` uses another name for the host than the configuration, such as an alias from
  your SSH configuration.
- The merge request went from a fork to the repository it was forked from.

To delete such a branch, use `git branch -D <name>`.

## Bringing a branch back

The message has the last commit of each deleted branch:

```console
$ git branch fix-login 3f2a91c
```

## Outcomes

| Outcome | Meaning |
|---------|---------|
| `pruned` | At least one branch was deleted. |
| `would-prune` | With `--dry-run`: at least one would be. |
| `up-to-date` | There was nothing to delete. |
| `skipped:no-origin` | The repository has no `origin` remote. |
| `skipped:no-default-branch` | The default branch of `origin` is not known. `gitctl sync` asks the host for it. |
| `error:git`, `error:timeout` | Git failed, or took too long. The message says what was deleted before. |

A repository that the host could not be asked about has the warning `not-checked`. Its
branches that Git knows to be merged are still deleted.

## Scripting

`-o json` prints one document, with a list of the repositories in `repos`, [as in
sync](sync.md#scripting). Each also has its branches. This is one of them:

```json
{
  "deleted": [
    {
      "branch": "new-api",
      "commit": "77b01de0c5a1f2b9d8e7c6a5b4938271605f4e3d",
      "merge_request": "https://gitlab.com/acme/platform/accounts/-/merge_requests/42",
      "reason": "merge-request"
    }
  ],
  "kept": [{ "branch": "wip", "reason": "not-merged" }],
  "message": "deleted new-api (merged in !42, was 77b01de), kept wip",
  "outcome": "pruned",
  "repo": "platform/accounts",
  "warnings": []
}
```

With `--dry-run`, `deleted` has the branches that would be deleted. `-q` hides
`up-to-date` repositories without a warning from text output. The exit code is `1` if a
repository has an `error:` outcome or the prune could not start, and `0` otherwise.
