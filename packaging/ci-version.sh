#!/bin/sh
# Stamp the build version into Cargo.toml and Cargo.lock (CI only).
#
#   tag pipeline vX.Y.Z   ->  X.Y.Z
#   any other pipeline    ->  MAJOR.MINOR.<CI_PIPELINE_IID>
#
# MAJOR.MINOR come from Cargo.toml; bump them there by hand. CI_PIPELINE_IID
# is GitLab's per-project pipeline counter, so every build gets a higher
# version than the last. Everything else (deb, dmg, Info.plist, the About
# menu item) reads the version from Cargo.toml, so stamping it here is enough.
# Portable sh: also runs on the macOS shell runner (BSD sed, no sed -i).
set -eu

cd "$(dirname "$0")/.."

current="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"

case "${CI_COMMIT_TAG:-}" in
  v[0-9]*.[0-9]*.[0-9]*)
    version="${CI_COMMIT_TAG#v}"
    ;;
  *)
    : "${CI_PIPELINE_IID:?CI_PIPELINE_IID is not set (not running in GitLab CI?)}"
    major_minor="$(echo "$current" | cut -d. -f1,2)"
    version="$major_minor.$CI_PIPELINE_IID"
    ;;
esac

tmp="$(mktemp)"

# First `version = ...` line in Cargo.toml is the [package] one.
awk -v v="$version" '
  !done && /^version *= *"/ { print "version = \"" v "\""; done = 1; next }
  { print }
' Cargo.toml > "$tmp" && cat "$tmp" > Cargo.toml

# The version line straight after our own [[package]] name in Cargo.lock.
awk -v v="$version" '
  /^name = "retroterm"$/ { print; mine = 1; next }
  mine && /^version = "/ { print "version = \"" v "\""; mine = 0; next }
  { mine = 0; print }
' Cargo.lock > "$tmp" && cat "$tmp" > Cargo.lock

rm -f "$tmp"
echo ">> version $current -> $version"
