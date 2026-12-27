# Contributing

This guide is for people (and coding agents) working on gitctl itself. User
documentation lives in [`docs/`](docs/).

## Setup

1. Install Rust with [rustup](https://rustup.rs). The pinned toolchain in
   `rust-toolchain.toml` installs itself on first build.
2. Install [just](https://github.com/casey/just#installation).
3. Install the remaining tools: `just install-dev-tools`.
4. Run `just check`. It must pass on a fresh clone.

## Tasks

| Task | What it does |
|------|--------------|
| `just check` | Every quality gate: format, lint, test, supply chain, docs. Run before pushing. |
| `just fmt` | Format the code. |
| `just lint` | Clippy with warnings as errors. |
| `just test` | All tests, all features. |
| `just coverage` | HTML coverage report. |
| `just docs` | Regenerate the CLI reference and build the mdBook site. |
| `just changelog` | Regenerate `CHANGELOG.md` from commits. |

## Workflow: spec first

All behavior is specified before it is built. Specs live in [`specs/`](specs/),
listed with their status in [`specs/README.md`](specs/README.md), and follow
[`specs/TEMPLATE.md`](specs/TEMPLATE.md).
[`specs/000-foundation.md`](specs/000-foundation.md) holds the principles every
spec obeys.

1. **Draft.** Write or change a spec in its own PR. Status: Draft.
2. **Accept.** Open questions are answered and the PR is merged. Status:
   Accepted.
3. **Implement.** One or more PRs build it. Each acceptance criterion gets a
   test that carries its ID.
4. **Done.** When every criterion has a passing test, the status becomes
   Implemented, in the last implementation PR.

Each status change is also made in `specs/README.md`.

Behavior that is not in an accepted spec is not built. If implementation shows
the spec is wrong, fix the spec first.

### Commits and PRs

- [Conventional Commits](https://www.conventionalcommits.org): `feat:`, `fix:`,
  `docs:`, `test:`, `refactor:`, `chore:`, `ci:`. The changelog is generated
  from them.
- Reference criterion IDs when a commit implements them:
  `feat(sync): switch clean feature branches to default (SYNC-001)`.
- Keep specs and their implementation in separate PRs.

## Project layout

| Path | Contents |
|------|----------|
| `crates/gitctl` | The binary: argument parsing, rendering, exit codes. |
| `crates/gitctl-core` | The library: config, sources, git operations, sync engine. |
| `docs/` | User documentation (mdBook). `docs/src/reference/cli.md` is generated: do not edit it. |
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
  structs (`ConfigError`, `GitError`, ...) with a backtrace, the upstream cause
  and `is_xxx()` helpers. No exposed `ErrorKind` enum. `thiserror` may implement
  the boilerplate.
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
- `M-DI-HIERARCHY`: prefer concrete types, then generics, then `dyn Trait`.

**Testing**
- `M-MOCKABLE-SYSCALLS`: running git, HTTP calls and the clock sit behind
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
- Integration test names start with the criterion ID:
  `sync_001_clean_feature_branch_switches_to_default`.
- Snapshot tests (`insta`) for rendered text and JSON output.
