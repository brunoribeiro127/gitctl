# Contributing

This guide is for people (and coding agents) working on gitctl itself. User
documentation lives in [`docs/`](docs/).

## Setup

1. Install Rust with [rustup](https://rustup.rs). The pinned toolchain in
   `rust-toolchain.toml` installs itself on first build.
2. Install these tools with your package manager or `cargo binstall`:

   | Tool | Used for |
   |------|----------|
   | [just](https://github.com/casey/just) | Running the tasks below |
   | [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) | Supply-chain checks |
   | [cargo-shear](https://github.com/Boshen/cargo-shear) | Finding unused dependencies |
   | [typos](https://github.com/crate-ci/typos) | Spell-checking |
   | [mdBook](https://github.com/rust-lang/mdBook) | Building the docs site |
   | [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) | Coverage reports |
   | [git-cliff](https://github.com/orhun/git-cliff) | Generating the changelog |
   | [dist](https://github.com/axodotdev/cargo-dist) | Regenerating the release workflow |
   | [gh](https://cli.github.com) | Opening release PRs (maintainers only) |

3. Run `just check`. It must pass on a fresh clone.

## Tasks

| Task | What it does |
|------|--------------|
| `just check` | Every quality gate: format, lint, test, supply chain, docs, packages. Run before pushing. |
| `just fmt` | Format the code. |
| `just lint` | Clippy with warnings as errors. |
| `just test` | All tests, all features. |
| `just coverage` | HTML coverage report. Check the lines you changed before pushing. |
| `just docs` | Generate the CLI reference and build the mdBook site. |
| `just docs-site [<tag>...]` | Build the published site: `main` and the given releases, whose pages are downloaded. |
| `just release-pr <version>` | Open a release PR (see [Releases](#releases)). |
| `just release-tag` | Tag a merged release, which publishes it. |

## Workflow: spec first

All behavior is specified before it is built. Specs live in [`specs/`](specs/),
listed with their status in [`specs/README.md`](specs/README.md), and follow
[`specs/TEMPLATE.md`](specs/TEMPLATE.md).
[`specs/000-foundation.md`](specs/000-foundation.md) holds the principles every
spec obeys.

A spec listed in the index but not written yet is Planned.

1. **Draft.** Write the spec. Status: Draft.
2. **Accept.** Once its open questions are answered, the spec is committed as
   Accepted, in its own PR or as the first commit of its implementation PR.
3. **Implement.** One or more PRs build it. Each acceptance criterion gets a
   test that carries its ID, or the spec says how it is checked.
4. **Done.** When every criterion is met, the status becomes Implemented, in
   the last implementation PR.

Each status change is also made in `specs/README.md`.

Behavior that is not in an accepted spec is not built. If implementation shows
the spec is wrong, fix the spec first.

A spec covers a capability, not a single change to it:

| Change | Spec |
|--------|------|
| New command or large capability, with goals of its own | A new spec. |
| New flag, or a small change to a command | Edit the command's spec and add criteria with the next free IDs. |
| Bug: the code does not do what the spec says | None. The fix comes with a test. |
| Bug: the spec is wrong | Fix the spec, then the code. |
| Refactoring, dependencies, docs | None. |

An Implemented spec stays Implemented when it is edited this way: the spec
change and its code land in the same PR, the spec commit first.

### Commits and PRs

- [Conventional Commits](https://www.conventionalcommits.org): `feat:`, `fix:`,
  `docs:`, `test:`, `refactor:`, `chore:`, `ci:`. The changelog is generated
  from them.
- Every commit lands on `main` unchanged, so each one must follow the format
  and stand on its own.
- Merge by fast-forwarding `main` once CI passes:
  `git push origin <branch>:main`. Never use the "Rebase and merge" button: it
  drops commit signatures.
- Reference criterion IDs when a commit implements them:
  `feat(sync): switch clean feature branches to default (SYNC-001)`.
- Spec changes are commits of their own, before the code that depends on them.

### Releases

Releases are cut locally, so the release commit and tag are signed by you.

1. On an up-to-date `main`, run `just release-pr <version>`. It opens a PR with
   the version bump and changelog.
2. Merge it like any other PR.
3. On the updated `main`, run `just release-tag`. It pushes a signed tag on the
   release commit, which starts the release workflow. It publishes the binaries, the
   Homebrew formula and both crates.

A version on crates.io cannot be replaced or deleted. If something is wrong with a
release, fix it and release the next version.

## Project layout

| Path | Contents |
|------|----------|
| `crates/gitctl` | The binary: argument parsing, rendering, exit codes. Its argument definitions are also a library, for `xtask`. |
| `crates/gitctl-core` | The library: config, sources, git operations, sync engine. |
| `xtask/` | Development tasks, run with `cargo xtask`. `cargo xtask docs` writes the CLI reference. |
| `docs/` | User documentation (mdBook). `docs/src/cli.md` is generated by `just docs` and not committed. |
| `specs/` | Specifications: what gitctl does and why. |

Architecture rules (core never prints, git through one module, I/O behind
traits) are in the foundation spec.

## Rust guidelines

### Baseline

- [Rust Style Guide](https://doc.rust-lang.org/style-guide/), enforced by
  `rustfmt`.
- [Clippy](https://rust-lang.github.io/rust-clippy/) with `pedantic`, enforced
  by `just lint`.
- [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/).
- The subset of the
  [Microsoft Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines)
  listed below. Look up a rule by its ID when you need the full text. Rules not
  listed are not adopted.

### Adopted rules

**Writing code with agents**
- `M-DESIGN-FOR-AI`: clear names, strong types, thorough docs and tests, so
  agents and people can both work in the code.
- `M-TAUTOLOGICAL-TESTS`: tests check behavior against known expected values,
  never re-derive the expected value with the code under test.
- `M-NO-META-DESIGN-DOCUMENTATION`: rustdoc and user docs describe the end
  state, not the design journey. The "why" belongs in specs.

**Errors and panics**
- `M-APP-ERROR`: the `gitctl` binary uses `anyhow`.
- `M-ERRORS-CANONICAL-STRUCTS`: `gitctl-core` exposes situation-specific error
  structs (`ConfigError`, `GitError`, ...) with a backtrace and the upstream cause,
  and `is_xxx()` helpers only where `gitctl` needs them. No exposed `ErrorKind`
  enum. `thiserror` may implement the boilerplate.
- `M-FROM-ERROR`: convert errors with `From`, not ad-hoc `map_err`.
- `M-PANIC-IS-STOP`, `M-PANIC-ON-BUG`: a panic means a programming bug and
  stops the program. Anything the environment can cause is an error.

**Types and APIs**
- `M-STRONG-TYPES`, `M-STRONG-TYPES-GUARD`: newtypes for domain values (repo
  path, branch name, host) that validate on construction.
- `M-PUBLIC-DEBUG`, `M-PUBLIC-DISPLAY`: public types implement `Debug`, and
  `Display` when users read them.
- `M-SHORT-NAMES`, `M-WEASEL-WORDS`: short names, no `Manager`, `Service`,
  `Helper`, `Util`.
- `M-DONT-LEAK-TYPES`: core's public API does not expose third-party types.
- `pub(crate)` by default in `gitctl-core`, and `pub` only for what `gitctl` uses. The
  compiler does not warn about unused code that is `pub`.
- `M-DI-HIERARCHY`: prefer concrete types, then generics, then `dyn Trait`.

**Testing**
- `M-MOCKABLE-SYSCALLS`: running git, the hosts' CLIs and the clock sit behind
  traits so tests can replace them.
- `M-TEST-UTIL`: fakes and fixture builders live in `gitctl-core` behind the
  `test-util` feature.
- `M-INTEGRATION-TESTS`: integration tests live in each crate's `tests/`.

**Logging**
- `M-LOG-NOT-PRINT`: `gitctl-core` never calls `println!`/`eprintln!`. It
  uses `tracing`. Only the binary writes output.

**Workspace and lints**
- `M-CARGO-WORKSPACE`, `M-CRATES-FLAT-FOLDER`: shared settings in the
  workspace manifest, crates as siblings under `crates/`.
- `M-LATEST-EDITION`, `M-MSRV`: edition 2024, MSRV equals the pinned toolchain.
- `M-STATIC-VERIFICATION`: clippy, rustfmt and cargo-deny run in CI.
- `M-LINT-OVERRIDE-EXPECT`: silence a lint with
  `#[expect(lint, reason = "...")]`, never `#[allow]`.
- `M-DOCUMENTED-MAGIC`: every magic value (timeouts, limits, defaults) is a
  named constant with a comment explaining it.

**Docs and modules**
- `M-CANONICAL-DOCS`, `M-FIRST-DOC-SENTENCE`, `M-MODULE-DOCS`: every public
  item and module has docs. The first sentence is one line of about 15 words.
- `M-BALANCED-MODULES`: modules are neither huge nor trivial.
- `M-SINGLE-ITEM-PATH`, `M-NO-GLOB-REEXPORTS`: each item is reachable through
  one path. No glob re-exports.

### Not adopted

- `M-MIMALLOC-APPS`, `M-TARGET-CPU`: gitctl is not CPU-bound, and release
  binaries must run on any CPU of their target.
- FFI, macro, async and performance-tuning rules: not applicable.

### Project choices

- Add a dependency only when std cannot reasonably do the job, and say why in
  the PR.
- Prefer hand-written fakes over mocking frameworks.
- Integration tests are one program, `tests/integration/`, with one file per
  command, such as `sync.rs`. What several commands share is in `common.rs`,
  `sandbox.rs` and `terminal.rs`.
- Integration tests are named after the behavior they check, with the
  criterion ID as their doc comment: `/// SYNC-008`.
- Integration tests run on Linux, macOS and Windows. What is set up differently there,
  such as a folder that cannot be written, is a helper in `sandbox.rs`. Use `#[cfg]` on a
  test only when the system itself works differently, such as with Unix signals.
- Rendered text and JSON are tested against the full expected output.
- Check the coverage of the lines you changed before pushing, with `just coverage`. Test
  every behavior and every error a user can run into. Say in the PR what stays uncovered
  and why. Do not write tests only to raise the number.
