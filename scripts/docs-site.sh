#!/usr/bin/env bash
# Build the published docs site, which has one folder per version.
#
#   scripts/docs-site.sh pack             pack the pages of a release, to attach to it
#   scripts/docs-site.sh site [<tag>...]  build main and these releases
#
# A release only has the pages. How they look, and the version picker, always come
# from this checkout, so that a fix reaches every version.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

archive="gitctl-docs.tar.gz"
site="target/docs-site"
books="target/docs-books"

fail() {
  echo "error: $1" >&2
  exit 1
}

# Packs the pages of this checkout, with the CLI reference.
pack() {
  cargo xtask docs
  mkdir -p target
  tar -czf "target/$archive" -C docs/src .
  echo "Packed target/$archive"
}

# Builds the pages in books/$1/src as version $1 of the site.
build() {
  cp docs/book.toml docs/version-picker.* "$books/$1/"
  # The site URL makes the links of the 404 page work.
  MDBOOK_OUTPUT__HTML__SITE_URL="/gitctl/$1/" \
    mdbook build "$books/$1" --dest-dir "$PWD/$site/$1"
}

# Unpacks the pages on stdin as those of version $1.
unpack() {
  mkdir -p "$books/$1/src"
  tar -xz -C "$books/$1/src"
}

build_site() {
  rm -rf "$site"
  mkdir -p "$site"

  # Newest release first, then main.
  local versions=() version
  if [[ $# -gt 0 ]]; then
    while IFS= read -r version; do
      gh release download "$version" --pattern "$archive" --output - </dev/null | unpack "$version"
      versions+=("$version")
    done < <(printf '%s\n' "$@" | sort -rV)
  fi
  pack
  unpack main <"target/$archive"
  versions+=(main)
  for version in "${versions[@]}"; do
    build "$version"
  done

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

usage="usage: $0 pack | site [<tag>...]"
command="${1:-}"
[[ $# -eq 0 ]] || shift
rm -rf "$books"
case "$command" in
  pack) pack ;;
  site) build_site "$@" ;;
  *) fail "$usage" ;;
esac
