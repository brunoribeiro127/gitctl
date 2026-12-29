#!/usr/bin/env bash
# Build the published docs site, which has one folder per version.
#
#   scripts/docs-site.sh pack <tag>       pack the docs of a release, to attach to it
#   scripts/docs-site.sh site [<tag>...]  build main, and add the docs of releases
#
# The docs of a release never change, so they are built once, by the release.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

archive="gitctl-docs.tar.gz"
site="target/docs-site"

fail() {
  echo "error: $1" >&2
  exit 1
}

# Builds the docs of this checkout into docs/book, as version $1 of the site.
build() {
  # The site URL makes the links of the 404 page work.
  MDBOOK_OUTPUT__HTML__SITE_URL="/gitctl/$1/" just docs
}

pack() {
  build "$1"
  mkdir -p target
  tar -czf "target/$archive" -C docs/book .
  echo "Packed target/$archive"
}

build_site() {
  rm -rf "$site"
  mkdir -p "$site"

  # Newest release first, then main.
  local versions=() tag
  if [[ $# -gt 0 ]]; then
    while IFS= read -r tag; do
      mkdir "$site/$tag"
      gh release download "$tag" --pattern "$archive" --output - </dev/null | tar -xz -C "$site/$tag"
      versions+=("$tag")
    done < <(printf '%s\n' "$@" | sort -rV)
  fi
  build main
  cp -R docs/book "$site/main"
  versions+=(main)

  # The address of the site opens the latest release, or main before the first.
  local latest="${versions[0]}"
  cp "$site/$latest/404.html" "$site/404.html"
  cat >"$site/index.html" <<HTML
<!DOCTYPE html>
<html lang="en">
<meta charset="utf-8">
<title>gitctl</title>
<meta http-equiv="refresh" content="0; url=$latest/">
<a href="$latest/">gitctl documentation</a>
</html>
HTML
  local list
  list="$(printf '"%s",' "${versions[@]}")"
  echo "[${list%,}]" >"$site/versions.json"
  echo "Built $site: ${versions[*]}"
}

usage="usage: $0 pack <tag> | site [<tag>...]"
case "${1:-}" in
  pack)
    [[ $# -eq 2 ]] || fail "$usage"
    pack "$2"
    ;;
  site)
    shift
    build_site "$@"
    ;;
  *) fail "$usage" ;;
esac
