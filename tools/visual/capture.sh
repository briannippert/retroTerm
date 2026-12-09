#!/usr/bin/env bash
# Run on a graphical desktop with a working wgpu adapter.
set -euo pipefail
if [ "$#" -ne 2 ]; then
    echo "usage: $0 OUTPUT_DIR SCALE" >&2
    exit 2
fi
out="$(mkdir -p "$1" && cd "$1" && pwd)"
scale="$2"
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
cargo build --locked
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
for look in green amber color; do
    cat > "$work/config.toml" <<CONFIG
[window]
columns = 80
rows = 24
[font]
size = 24
[sound]
enabled = false
[update]
check = false
[screensaver]
kind = "off"
[crt]
phosphor = "$look"
animate = false
power_on = false
warm_up = false
webcam = false
burn_in = 0
CONFIG
    # X11: winit uses this override to exercise both normal and HiDPI scaling.
    WINIT_X11_SCALE_FACTOR="$scale" RETROTERM_SCREENSHOT="$out/$look-$scale.png" \
        RETROTERM_SCREENSHOT_DELAY=3 target/debug/retroterm -c "$work/config.toml" \
        -e /bin/sh -c "printf '\033[2J\033[HretroTerm visual fixture\n\nNormal  \033[1mBold\033[0m  \033[4mUnderline\033[0m\nUnicode: café  λ  界\n\033[31mRed\033[32m Green\033[34m Blue\033[0m\n'; sleep 10"
done
