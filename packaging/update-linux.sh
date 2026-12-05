#!/usr/bin/env bash
# Update retroTerm on Linux to the latest CI build from GitLab.
#
# Downloads the artifacts of the newest successful `linux` job on a branch or
# tag (default: main) and installs them: the .deb via apt on Debian/Ubuntu,
# otherwise the tarball's binary into ~/.local/bin.
#
#   packaging/update-linux.sh                 # latest main build
#   packaging/update-linux.sh --ref v0.2.0    # a tagged build
#   packaging/update-linux.sh --tarball       # skip apt, install to ~/.local
#
# Downloads go through glab, so log in once first:
#   glab auth login --hostname ubuntu-desktop.taile0c276.ts.net
# then run: packaging/update-linux.sh
set -euo pipefail

GITLAB_HOST="${RETROTERM_GITLAB_HOST:-ubuntu-desktop.taile0c276.ts.net}"
PROJECT="${RETROTERM_PROJECT:-brian/retroTerm}"
REF=main
MODE=auto
PREFIX="$HOME/.local"
FORCE=0

usage() {
    sed -n '2,/^set -euo/{/^set -euo/d;s/^# \{0,1\}//;p}' "$0"
    cat <<EOF
Options:
  --ref REF       branch or tag to take the build from (default: main)
  --deb           install the .deb with apt (needs sudo)
  --tarball       install the binary to PREFIX/bin, no root needed
  --prefix DIR    install prefix for --tarball (default: ~/.local)
  --force         reinstall even if this build is already installed
  -h, --help      show this help

Environment: RETROTERM_GITLAB_HOST, RETROTERM_PROJECT
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --ref) REF="${2:?--ref needs a value}"; shift 2 ;;
        --deb) MODE=deb; shift ;;
        --tarball) MODE=tarball; shift ;;
        --prefix) PREFIX="${2:?--prefix needs a value}"; shift 2 ;;
        --force) FORCE=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
done

die() { echo "error: $*" >&2; exit 1; }
need() { command -v "$1" >/dev/null || die "$1 is required"; }
need glab

case "$(uname -m)" in
    x86_64|amd64) ;;
    *) die "CI only builds x86_64 Linux packages (this machine is $(uname -m))" ;;
esac

if [ "$MODE" = auto ]; then
    if command -v apt-get >/dev/null && command -v dpkg >/dev/null; then MODE=deb; else MODE=tarball; fi
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo ">> downloading latest '$REF' linux build"
mkdir "$tmp/x"
if ! out="$(glab job artifact "$REF" linux -R "$GITLAB_HOST/$PROJECT" -p "$tmp/x" 2>&1)"; then
    echo "$out" >&2
    die "download failed: is there a successful linux build for '$REF', and are you logged in (glab auth status)?"
fi

# Older artifacts can hold several builds: take the highest version.
if [ "$MODE" = deb ]; then
    pkg="$(find "$tmp/x" -name 'retroterm_*_amd64.deb' | sort -V | tail -1)"
else
    pkg="$(find "$tmp/x" -name 'retroterm-*-linux-x86_64.tar.gz' | sort -V | tail -1)"
fi
[ -n "$pkg" ] || die "the build has no $MODE package"
echo ">> got $(basename "$pkg")"

# Skip reinstalling the exact same build.
state="${XDG_STATE_HOME:-$HOME/.local/state}/retroterm"
stamp="$state/installed-$MODE.sha256"
sum="$(sha256sum "$pkg" | cut -d' ' -f1)"
if [ "$FORCE" = 0 ] && [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$sum" ]; then
    echo ">> already up to date (use --force to reinstall)"
    exit 0
fi

if [ "$MODE" = deb ]; then
    sudo=()
    [ "$(id -u)" = 0 ] || { need sudo; sudo=(sudo); }
    # apt runs as _apt and can't read our private temp dir.
    chmod -R a+rX "$tmp"
    "${sudo[@]}" apt-get install -y --allow-downgrades "$pkg"
    installed="$(command -v retroterm || echo /usr/bin/retroterm)"
else
    tar -C "$tmp/x" -xzf "$pkg"
    dir="$(find "$tmp/x" -maxdepth 1 -type d -name 'retroterm-*-linux-x86_64' | head -1)"
    [ -x "$dir/retroterm" ] || die "binary missing from tarball"
    install -Dm755 "$dir/retroterm" "$PREFIX/bin/retroterm"
    install -Dm644 "$dir/config.example.toml" "$PREFIX/share/doc/retroterm/config.example.toml"
    install -Dm644 "$dir/README.md" "$PREFIX/share/doc/retroterm/README.md"
    installed="$PREFIX/bin/retroterm"
    case ":$PATH:" in
        *":$PREFIX/bin:"*) ;;
        *) echo ">> note: $PREFIX/bin is not on your PATH" ;;
    esac
fi

mkdir -p "$state"
printf '%s\n' "$sum" > "$stamp"
echo ">> installed $(basename "$pkg") to $installed"
if pgrep -x retroterm >/dev/null 2>&1; then
    echo ">> retroTerm is running: restart it to use the new version"
fi
