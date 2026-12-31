#!/usr/bin/env bash
# Publishes the version of this checkout to crates.io. Run by the release workflow.
# A crate that already has this version is skipped, so a failed run can be repeated.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

version="$(cargo pkgid --package gitctl | sed 's/.*[#@]//')"

# gitctl-core first: gitctl needs it to be there.
for crate in gitctl-core gitctl; do
  if cargo info --quiet --registry crates-io "$crate@$version" >/dev/null 2>&1; then
    echo "$crate $version is already on crates.io"
  else
    cargo publish --locked --package "$crate"
  fi
done
