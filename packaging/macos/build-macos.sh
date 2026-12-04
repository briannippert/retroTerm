#!/usr/bin/env bash
# Build a universal (arm64 + x86_64) retroTerm.app and wrap it in a .dmg:
#   target/dmg/retroTerm-<version>-macos-universal.dmg
# Needs: rustup targets aarch64-apple-darwin and x86_64-apple-darwin.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"

version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
targets=(aarch64-apple-darwin x86_64-apple-darwin)

for t in "${targets[@]}"; do
    echo ">> building $t"
    cargo build --release --locked --target "$t"
done

out="$root/target/dmg"
app="$out/retroTerm.app"
rm -rf "$out"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

bins=()
for t in "${targets[@]}"; do bins+=("target/$t/release/retroterm"); done
lipo -create -output "$app/Contents/MacOS/retroterm" "${bins[@]}"
strip -x "$app/Contents/MacOS/retroterm"

sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

# .icns from the PNG set.
iconset="$(mktemp -d)/retroterm.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    cp "packaging/icons/retroterm-$size.png" "$iconset/icon_${size}x${size}.png"
    double=$((size * 2))
    if [ -f "packaging/icons/retroterm-$double.png" ]; then
        cp "packaging/icons/retroterm-$double.png" "$iconset/icon_${size}x${size}@2x.png"
    fi
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/retroterm.icns"

# Ad-hoc signature: required for arm64, not a Developer ID.
codesign --force --deep -s - "$app"

dmg="$out/retroTerm-$version-macos-universal.dmg"
stage="$(mktemp -d)"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
cp README.md config.example.toml "$stage/"
hdiutil create -volname "retroTerm $version" -srcfolder "$stage" -ov -format UDZO "$dmg"
echo ">> wrote $dmg"
