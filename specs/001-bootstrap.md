# 001 - Bootstrap

| Field      | Value          |
|------------|----------------|
| Status     | Accepted       |
| Depends on | 000-foundation |
| Criteria   | `BOOT-`        |
| Updated    | 2026-12-31     |

## Context

The repository is empty. Before feature work, it needs the structure, quality
gates and release automation every later spec relies on, so feature specs only
add behavior.

## Goals

- Every quality gate runs with one command, locally and in CI.
- A version tag publishes verifiable binaries for every platform.
- A `gitctl` binary that prints its version and help, and nothing else.

## Non-goals

- Subcommands and global flags beyond `--help`, `--version` and `-v`. They
  arrive with the specs that define them.
- A Rust API for others. `gitctl-core` is on crates.io only because `gitctl` needs
  it there.

## Behavior

### Platforms

macOS, Linux and Windows, each on x86_64 and arm64. Linux binaries are
statically linked so they run on any distribution.

The code stays portable from the first line: paths are built with path types,
never by joining strings, git is found on `PATH`, and tests behave the same on
every OS.

### Quality gates

`just check` runs all of them, locally and in CI:

| Gate | Fails when |
|------|------------|
| Format | Code is not `rustfmt`-formatted. |
| Lint | Clippy (pedantic) reports any warning, including `unwrap`/`expect` outside tests. `unsafe` code does not compile unless its use site allows it with the reason it is sound. |
| Spelling | Code, docs or specs contain a typo. |
| Unused dependencies | A declared dependency is not used. |
| Tests | Any test fails. |
| Supply chain | A dependency has a known vulnerability, a non-permissive license, or comes from outside crates.io. |
| Docs | The docs site does not build. |
| Packages | A crate cannot be packaged for crates.io. |

The toolchain is pinned, and the declared minimum Rust version always equals
it.

### CI

- Runs the quality gates on Linux, macOS and Windows for every pull request
  and every push to `main`, except changes that only touch specs.
- Publishes a coverage report.
- Dependency updates arrive as at most one grouped PR per month for Cargo and
  one for GitHub Actions. Security fixes arrive immediately.

### Workflow security

- Third-party actions are pinned to a commit, not a tag, and dependency
  updates keep the pins current.
- CI jobs are read-only. Only the release workflow can write to the
  repository.
- The docs workflow can deploy the docs site and nothing else.

### Releases

Pushing a version tag publishes a GitHub release with, for every platform:
an archive, a checksum, a build provenance attestation and an SBOM. The
release also ships install scripts (shell and PowerShell) and the pages of its docs,
updates the Homebrew formula and has notes generated from the commit history.

It also publishes `gitctl` and `gitctl-core` to crates.io, both with the version of the
release, so `cargo install gitctl` works. `gitctl` asks for exactly that version of
`gitctl-core`, whose page says that it is internal and can change in any release.
A version that is already there is skipped, so a failed release can run again. The
workflow logs in with a token that crates.io gives it for that run, and none is
stored.

crates.io only accepts that login for a crate it already has. So the maintainer
publishes the first version by hand, from the release commit, before pushing its tag.

The maintainer cuts a release from their machine in two steps. The first opens
a PR with a signed commit that sets the version and generates the changelog.
Once that PR is merged, the second pushes a signed tag on the release commit.
Commits and tags stay signed by the maintainer, and the release workflow is the
only automation that writes to the repository.

### Docs

The docs site builds from `docs/` and is published to GitHub Pages with every
version: `main`, updated when the docs or the code change, and each release.
The address of the site opens the latest release, or `main` before the first
one, and a picker on every page switches version. Prereleases are left out.

The pages of a release, with its CLI reference, are packed by the release and do
not change. Every version is built from its pages each time the site is published,
with the look and the picker of `main`, so a fix to those reaches all versions.

The CLI reference page is generated from the argument definitions on every
build and is not committed, so it cannot go stale.

### Binary

- `gitctl --version` prints `gitctl <version>` and exits 0.
- `gitctl --help` prints usage and exits 0.
- `gitctl` with no arguments prints usage to stderr and exits 1.
- `-v`, `-vv`, `-vvv` raise log verbosity. Logs go to stderr.
- `gitctl man` prints the manual page of gitctl as roff and exits 0.
  `gitctl man <command>` prints the page of that command, such as `sync` or
  `auth login`. An unknown command exits 1.
- `gitctl completions <shell>` prints the completion script for bash, zsh,
  fish, elvish or PowerShell and exits 0. An unknown shell exits 1.

## Acceptance criteria

| ID | Given / When / Then |
|----|---------------------|
| BOOT-001 | Given a fresh clone with the dev tools installed, when `just check` runs, then it passes. |
| BOOT-002 | Given a change to the argument definitions, when the docs are built, then the CLI reference shows it. |
| BOOT-003 | Given `gitctl-core` gains a dependency on clap, when `just check` runs, then it fails. |
| BOOT-004 | Given a violation of any quality gate, when `just check` runs, then it fails at that gate. |
| BOOT-005 | Given a pull request that changes code, when CI runs, then the gates run on Linux, macOS and Windows and any failure fails the PR. A PR that only changes specs does not run CI. |
| BOOT-006 | Given a pushed version tag, when the release finishes, then every platform has an archive, checksum, attestation and SBOM, the install scripts work, and Homebrew installs the new version. |
| BOOT-007 | Given the workflow files, when they are inspected, then every third-party action is pinned to a commit and CI jobs are read-only, with only the release workflow able to write. |
| BOOT-008 | Given a clean `main` that matches the remote, when a release is started for a new version, then a PR is opened with one signed commit that sets the version and changelog. Given that PR is merged, when the release is tagged, then a signed tag on the release commit is pushed and the release workflow starts. |
| BOOT-009 | Given the pages of a release, when the site is built, then its docs show those pages, with the look and the version picker of `main`. |
| BOOT-010 | Given a pushed version tag, when the release finishes, then crates.io has that version of `gitctl` and `gitctl-core`, and `cargo install gitctl` installs it. Given a version that is already there, then the release skips it and does not fail. |
| BOOT-011 | Given a crate that cannot be packaged for crates.io, when `just check` runs, then it fails. |

BOOT-004 is checked once by hand per gate during implementation (introduce a
violation, run the gate, revert), not by permanent tests, and so is BOOT-011.
BOOT-006, BOOT-008, BOOT-009 and BOOT-010 are checked by the first release. That one
only shows that existing versions are skipped. The second shows that the workflow
can publish.

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
| `just` as task runner | Common in Rust projects, simple, cross-platform. | taskfile: less common in Rust projects. `cargo xtask` as the task runner: more code than needed. It is used only where a task needs the argument definitions, such as the CLI reference. |
| `dist` for releases | Rust-native: builds, installers, Homebrew, attestations and SBOMs from one config. | goreleaser: Go-native, needs extra tooling for Rust. |
| `cargo-deny` for supply chain | Advisories, licenses and sources in one tool. | `cargo-audit`: advisories only. |
| Attestations to verify releases | Built into dist, records which commit and workflow built each file. | cosign: similar trust, extra release steps. |
| Static Linux binaries | Run on any distribution, no glibc version errors. | glibc builds: tied to the build machine's glibc. |
| All three OSes from day one | Portability is cheap at the start and expensive to retrofit. | Linux and macOS first. |
| Minimum Rust version equals the pinned toolchain | Binaries are the distribution channel, so an older-compiler CI job adds little. | A separate MSRV CI job. |
| Grouped monthly dependency updates | Current dependencies without PR noise. | One PR per dependency: too noisy. No automation: dependencies age silently. |
| mdBook for user docs | Rust-native docs site with search and navigation. | Plain markdown only. |
| Docs of all versions built from their pages, with the look of `main` | A bug in the picker or the styling is fixed once, for every version. | Keeping the site each release built: its picker could never be fixed. Building each version from its tag: brings the old picker back, and has to compile every old version. |
| Actions pinned to commits, read-only CI | A tag can be moved to different code, a commit cannot. A compromised CI step cannot write to the repository. | Pinning to tags: trusts every future change to the action. Write access per release job: dist grants it to the whole release workflow and cannot be overridden without hand-editing the generated file. |
| Releases cut locally by the maintainer | Release commits and tags stay signed by the maintainer, and no token beyond the workflow's own is needed. | release-plz in CI: tags pushed with the workflow token do not start other workflows, so it needs an extra token, and its commits and tags are not signed by the maintainer. |
| Both crates on crates.io | `cargo install gitctl` is what Rust users expect, and crates.io only accepts `gitctl` if `gitctl-core` is there too. | Only `cargo install --git`: works, but few look for it. One crate: nothing would keep clap and printing out of the core. |
| One version for both crates, asked for exactly | They are released together, and any other combination is untested. | A version of its own for `gitctl-core`: promises a stable API that nobody needs. |
| A login for each run instead of a stored token | Nothing to leak or renew. | A crates.io token in the secrets of the repository: works until it leaks or expires. |
| Manual page and completions generated by the binary | Always match the installed version and need no install step per package manager. | Files shipped in the release archives: one more build step, and each installer must place them. |
| Completion scripts generated ahead of time | Stable clap API and the common pattern for CLIs. | Completion computed on each Tab: could offer repo names, but clap's API for it is still unstable. |
| Codecov for coverage | Free for public repos, accepts the format Rust coverage tools produce. | Coveralls: equivalent. |
| Dual MIT / Apache-2.0 license | Rust ecosystem convention. | A single license. |
