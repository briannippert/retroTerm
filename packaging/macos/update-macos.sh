#!/usr/bin/env bash
# Update retroTerm on macOS to the latest CI build from GitLab.
#
# Downloads the artifacts of the newest successful `macos` job on a branch or
# tag (default: main), mounts the universal .dmg and replaces
# /Applications/retroTerm.app.
#
#   packaging/macos/update-macos.sh                 # latest main build
#   packaging/macos/update-macos.sh --ref v0.2.0    # a tagged build
#   packaging/macos/update-macos.sh --dir ~/Applications
#
# Downloads go through glab, so log in once first:
#   glab auth login --hostname ubuntu-desktop.taile0c276.ts.net
# then run: packaging/macos/update-macos.sh
set -euo pipefail

GITLAB_HOST="${RETROTERM_GITLAB_HOST:-ubuntu-desktop.taile0c276.ts.net}"
PROJECT="${RETROTERM_PROJECT:-brian/retroTerm}"
REF=main
DEST=/Applications
FORCE=0

usage() {
    sed -n '2,/^set -euo/{/^set -euo/d;s/^# \{0,1\}//;p;}' "$0"
    cat <<EOF
Options:
  --ref REF       branch or tag to take the build from (default: main)
  --dir DIR       where to install retroTerm.app (default: /Applications)
  --force         reinstall even if this build is already installed
  -h, --help      show this help

Environment: RETROTERM_GITLAB_HOST, RETROTERM_PROJECT
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --ref) REF="${2:?--ref needs a value}"; shift 2 ;;
        --dir) DEST="${2:?--dir needs a value}"; shift 2 ;;
        --force) FORCE=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
done

die() { echo "error: $*" >&2; exit 1; }
[ "$(uname -s)" = Darwin ] || die "this script is for macOS"
command -v glab >/dev/null || die "glab is required (brew install glab)"

tmp="$(mktemp -d)"
mnt=""
cleanup() {
    [ -n "$mnt" ] && hdiutil detach -quiet "$mnt" 2>/dev/null || true
    rm -rf "$tmp"
}
trap cleanup EXIT

echo ">> downloading latest '$REF' macOS build"
mkdir "$tmp/x"
if ! out="$(glab job artifact "$REF" macos -R "$GITLAB_HOST/$PROJECT" -p "$tmp/x" 2>&1)"; then
    echo "$out" >&2
    die "download failed: is there a successful macos build for '$REF', and are you logged in (glab auth status)?"
fi
dmg="$(find "$tmp/x" -name 'retroTerm-*-macos-universal.dmg' | head -1)"
[ -n "$dmg" ] || die "the build has no .dmg"
echo ">> got $(basename "$dmg")"

# Skip reinstalling the exact same build.
state="$HOME/Library/Application Support/retroterm"
stamp="$state/installed-dmg.sha256"
sum="$(shasum -a 256 "$dmg" | cut -d' ' -f1)"
if [ "$FORCE" = 0 ] && [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$sum" ] \
    && [ -d "$DEST/retroTerm.app" ]; then
    echo ">> already up to date (use --force to reinstall)"
    exit 0
fi

mnt="$tmp/mnt"
mkdir "$mnt"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mnt" "$dmg"
[ -d "$mnt/retroTerm.app" ] || die "retroTerm.app missing from the .dmg"

if pgrep -x retroterm >/dev/null 2>&1; then
    echo ">> quitting running retroTerm"
    osascript -e 'quit app "retroTerm"' 2>/dev/null || true
    sleep 1
fi

sudo=()
mkdir -p "$DEST" 2>/dev/null || true
if [ ! -w "$DEST" ] || { [ -e "$DEST/retroTerm.app" ] && [ ! -w "$DEST/retroTerm.app" ]; }; then
    echo ">> $DEST needs admin rights"
    sudo=(sudo)
fi

app="$DEST/retroTerm.app"
${sudo[@]+"${sudo[@]}"} rm -rf "$app.new"
${sudo[@]+"${sudo[@]}"} ditto "$mnt/retroTerm.app" "$app.new"
${sudo[@]+"${sudo[@]}"} rm -rf "$app"
${sudo[@]+"${sudo[@]}"} mv "$app.new" "$app"
# The app is ad-hoc signed, not notarized: don't let Gatekeeper block it.
${sudo[@]+"${sudo[@]}"} xattr -dr com.apple.quarantine "$app" 2>/dev/null || true

mkdir -p "$state"
printf '%s\n' "$sum" > "$stamp"
version="$(defaults read "$app/Contents/Info" CFBundleShortVersionString 2>/dev/null || echo "?")"
echo ">> installed retroTerm $version to $app"
