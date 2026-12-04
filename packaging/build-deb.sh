#!/usr/bin/env bash
# Build a .deb for retroTerm: target/deb/retroterm_<version>_<arch>.deb
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

name=retroterm
version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
arch="$(dpkg --print-architecture)"
maint_name="$(git config user.name || echo "retroTerm maintainer")"
maint_email="$(git config user.email || echo "nobody@localhost")"

echo ">> building $name $version ($arch)"
cargo build --release --locked

stage="$root/target/deb/${name}_${version}_${arch}"
rm -rf "$stage"
mkdir -p "$stage/DEBIAN"

install -Dm755 target/release/$name "$stage/usr/bin/$name"
strip --strip-unneeded "$stage/usr/bin/$name"

install -Dm644 packaging/$name.desktop "$stage/usr/share/applications/$name.desktop"
install -Dm644 packaging/$name.svg "$stage/usr/share/icons/hicolor/scalable/apps/$name.svg"
for png in packaging/icons/$name-*.png; do
    size="${png##*-}"; size="${size%.png}"
    install -Dm644 "$png" "$stage/usr/share/icons/hicolor/${size}x${size}/apps/$name.png"
done

doc="$stage/usr/share/doc/$name"
install -Dm644 README.md "$doc/README.md"
install -Dm644 config.example.toml "$doc/config.example.toml"
cat > "$doc/copyright" <<COPY
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: retroTerm

Files: *
Copyright: $(date +%Y) $maint_name
COPY

# Library dependencies of the binary itself (libc, libgcc)...
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/debian"
printf 'Source: %s\n\nPackage: %s\nArchitecture: any\n' "$name" "$name" > "$tmp/debian/control"
shlibs="$(cd "$tmp" && dpkg-shlibdeps -O "$stage/usr/bin/$name" 2>/dev/null | sed -n 's/^shlibs:Depends=//p')"
# ...plus libraries winit/wgpu load at runtime with dlopen, which
# dpkg-shlibdeps can't see.
depends="$shlibs, libvulkan1, libwayland-client0, libxkbcommon0"

cat > "$stage/DEBIAN/control" <<CTRL
Package: $name
Version: $version
Architecture: $arch
Maintainer: $maint_name <$maint_email>
Installed-Size: $(du -sk --exclude=DEBIAN "$stage" | cut -f1)
Depends: $depends
Recommends: mesa-vulkan-drivers, fonts-dejavu-core, libwayland-cursor0, libx11-xcb1, libxcursor1, libxi6, libxrandr2
Section: x11
Priority: optional
Description: terminal emulator that looks like an old CRT monitor
 retroTerm is a GPU-accelerated terminal emulator (alacritty_terminal +
 wgpu) that renders through a CRT simulation: curved glass, scanlines,
 aperture-grille mask, phosphor glow and afterglow, flicker, and
 power-on/off animations, with green, amber, white and color phosphors.
CTRL

out="$root/target/deb/${name}_${version}_${arch}.deb"
dpkg-deb --root-owner-group -Zxz --build "$stage" "$out" >/dev/null
echo ">> wrote $out"
