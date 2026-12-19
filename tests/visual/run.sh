#!/bin/sh
# Run from the checkout root under xvfb-run. Pin Mesa software Vulkan.
set -eu
unset WAYLAND_DISPLAY
export VK_DRIVER_FILES="$(find /usr/share/vulkan/icd.d -name 'lvp*.json' | head -1)"
test -f "$VK_DRIVER_FILES"
export VK_ICD_FILENAMES="$VK_DRIVER_FILES"
dir=tests/visual
bin=${BIN:-target/debug/retroterm}
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
export XDG_RUNTIME_DIR="$out"
cp "$dir/config.toml" "$out/config.toml"
for mode in green amber white color; do
    if [ "${1:-}" = bench ]; then
        for scene in scene scroll; do
            echo "$mode $scene"
            RETROTERM_BENCH=${SECONDS_PER_RUN:-5} timeout 90 "$bin" -c "$out/config.toml" -p "$mode" -e sh "$dir/$scene.sh"
        done
        continue
    fi
    RETROTERM_SCREENSHOT="$out/$mode.png" RETROTERM_SCREENSHOT_DELAY=1 timeout 20 "$bin" -c "$out/config.toml" -p "$mode" -e sh "$dir/scene.sh"
    if [ "${1:-}" = record ]; then
        cp "$out/$mode.png" "$dir/$mode.png"
    else
        python3 "$dir/check.py" "$dir/$mode.png" "$out/$mode.png"
    fi
done
