# gitctl

Rust CLI that makes working in a multi-repo setup easier, starting with keeping
a folder of repositories in sync with a group on a git host. Built spec-first.

## Read before changing anything

1. `specs/000-foundation.md`: principles, architecture, output contract.
2. The spec you are working on (`specs/README.md` lists them). Only build what an accepted spec
   says. If the spec is wrong or unclear, raise it instead of guessing.
3. `CONTRIBUTING.md`: workflow, commit style and the adopted Rust rules
   (`M-*` IDs). For a rule's full text, look it up by ID in
   https://microsoft.github.io/rust-guidelines/agents/all.txt rather than
   loading the whole file.

## Commands

- `just check` must pass before work is done.
- `just fmt` to format, `just test` to run tests.
- `just coverage` before pushing Rust changes: check the lines you changed, and say in the
  PR what stays uncovered and why.

## Rules that are easy to break

- `gitctl-core` never prints and never depends on clap.
- Only one module in core spawns git.
- Never write the user's git config, never override `GIT_SSH_COMMAND`.
- Integration tests carry their acceptance criterion ID as a doc comment.
