#!/bin/sh
# Exercise actual shells in a private Xvfb display, with no user config.
set -eu
unset WAYLAND_DISPLAY
export VK_DRIVER_FILES="$(find /usr/share/vulkan/icd.d -name 'lvp*.json' | head -1)"
export VK_ICD_FILENAMES="$VK_DRIVER_FILES"
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
export HOME="$d" XDG_RUNTIME_DIR="$d" SHELL=/bin/sh
{
    echo 'restore_session=true'
    cat tests/visual/config.toml
    echo '[shell]'
    echo 'program="/bin/sh"'
    echo '[bindings]'
    echo '"ctrl+alt+s"="Split panes"'
} > "$d/config.toml"
start() {
    "${BIN:-target/debug/retroterm}" -c "$d/config.toml" &
    pid=$!
    win=$(xdotool search --sync --onlyvisible --pid "$pid" | head -1)
    xdotool windowfocus "$win"
    sleep 1
}
command_palette() {
    xdotool key ctrl+shift+k
    xdotool type "$1"
    xdotool key Return
    sleep 0.3
}
start
xdotool key ctrl+alt+s
sleep 0.5
xdotool type 'cd /tmp'
xdotool key Return
sleep 0.3
command_palette focus
xdotool type 'cd /'
xdotool key Return
sed -i '/^\[crt\]/a phosphor="amber"' "$d/config.toml"
sleep 2
command_palette 'copy preset'
command_palette 'paper white'
command_palette 'paste preset'
command_palette 'save settings'
command_palette quit
wait "$pid"
grep -q 'phosphor = "amber"\|phosphor="amber"' "$d/config.toml"
grep -Fq 'directories = ["/", "/tmp"]' "$d/config.session.toml"
grep -Fq 'panes = [0, 1]' "$d/config.session.toml"
grep -Fq 'active = 0' "$d/config.session.toml"
cp "$d/config.session.toml" "$d/initial"
start
command_palette quit
wait "$pid"
cmp "$d/initial" "$d/config.session.toml"
