#!/usr/bin/env bash
# Cuts a gitctl release from the maintainer's machine, so the release commit
# and tag are signed by them. See "Releases" in CONTRIBUTING.md.
#
#   scripts/release.sh pr <version>   open the release PR
#   scripts/release.sh tag            tag the merged release commit
set -euo pipefail

fail() {
  echo "error: $*" >&2
  exit 1
}

require_synced_main() {
  [[ "$(git branch --show-current)" == main ]] || fail "run from main"
  [[ -z "$(git status --porcelain)" ]] || fail "the working tree is not clean"
  git fetch --quiet --tags origin main
  [[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/main)" ]] ||
    fail "main does not match origin/main"
}

require_new_tag() {
  if git rev-parse --quiet --verify "refs/tags/$1" >/dev/null; then
    fail "tag $1 already exists"
  fi
}

workspace_version() {
  sed -nE '/^\[workspace\.package\]/,/^\[/ s/^version = "(.*)"/\1/p' Cargo.toml
}

open_pr() {
  local version="$1"
  local tag="v$version"
  local branch="release/$tag"

  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "version must look like 1.2.3"
  require_synced_main
  require_new_tag "$tag"

  git switch --quiet --create "$branch"
  sed -i.bak -E "/^\[workspace\.package\]/,/^\[/ s/^version = \".*\"/version = \"$version\"/" Cargo.toml
  # gitctl asks for exactly this version of gitctl-core.
  sed -i.bak -E "/^gitctl-core = /s/version = \"[^\"]*\"/version = \"=$version\"/" Cargo.toml
  rm Cargo.toml.bak
  cargo update --workspace --quiet
  git cliff --tag "$tag" --output CHANGELOG.md
  git add Cargo.toml Cargo.lock CHANGELOG.md
  git commit --quiet --gpg-sign --message "chore(release): $tag"
  git push --quiet --set-upstream origin "$branch"
  gh pr create --base main --head "$branch" --title "chore(release): $tag" \
    --body "Release $tag. Merge it like any other PR, then run \`just release-tag\` on \`main\`."
  git switch --quiet main
}

tag_release() {
  require_synced_main
  local tag
  tag="v$(workspace_version)"
  require_new_tag "$tag"

  local commit
  commit="$(git log --format='%H%x09%s' |
    awk -F '\t' -v subject="chore(release): $tag" '$2 == subject && !found { print $1; found = 1 }')"
  [[ -n "$commit" ]] || fail "main has no release commit for $tag, the version in Cargo.toml: merge the release PR first"

  git tag --sign "$tag" --message "$tag" "$commit"
  git push --quiet origin "$tag"
  git branch --quiet --delete "release/$tag" 2>/dev/null || true
  echo "Pushed $tag. The release workflow is starting on GitHub."
}

case "${1:-}" in
  pr)
    [[ $# -eq 2 ]] || fail "usage: $0 pr <version>"
    open_pr "$2"
    ;;
  tag)
    [[ $# -eq 1 ]] || fail "usage: $0 tag"
    tag_release
    ;;
  *) fail "usage: $0 pr <version> | tag" ;;
esac
