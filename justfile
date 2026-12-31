# Quality gates and project tasks. Run `just` to list them.

# PowerShell 7: its `>` writes UTF-8, Windows PowerShell 5 writes UTF-16.
set windows-shell := ["pwsh.exe", "-NoLogo", "-Command"]

# List available tasks.
default:
    @just --list

# Run every quality gate, stopping at the first failure.
check: fmt-check typos lint shear test deny docs package

# Format the code.
fmt:
    cargo fmt --all

# Fail if the code is not formatted.
fmt-check:
    cargo fmt --all --check

# Spell-check code, docs and specs.
typos:
    typos

# Clippy, with every warning as an error.
lint:
    cargo clippy --workspace --all-targets --all-features -- -D warnings

# Fail on dependencies that no code uses.
shear:
    cargo shear

# Run all tests with all features.
test:
    cargo test --workspace --all-features

# Check advisories, licenses and dependency sources.
deny:
    cargo deny check

# Fail if a crate cannot be packaged for crates.io.
package:
    cargo package --workspace --exclude xtask --allow-dirty --quiet

# HTML coverage report in target/llvm-cov/html.
coverage:
    # Tests stop some runs of gitctl half way, which can leave a report that is not whole.
    cargo llvm-cov --workspace --all-features --failure-mode all --html

# Generate the CLI reference and build the docs site into docs/book.
docs:
    cargo xtask docs
    mdbook build docs

# Build the published docs site, e.g. `just docs-site v0.1.0`: main and the given releases.
[unix]
docs-site *tags:
    scripts/docs-site.sh site {{tags}}

# Open a release PR with the version bump and changelog, e.g. `just release-pr 0.2.0`.
[unix]
release-pr version:
    scripts/release.sh pr {{version}}

# Once the release PR is merged: push a signed tag, which starts the release.
[unix]
release-tag:
    scripts/release.sh tag
