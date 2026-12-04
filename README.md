# retroTerm

A GPU-accelerated terminal emulator that looks like an old CRT. It's written in Rust.

* **Terminal core:** [`alacritty_terminal`](https://crates.io/crates/alacritty_terminal) handles VT parsing, scrollback and the PTY.
* **Rendering:** `wgpu` + `winit`, with glyphs rasterized by `ab_glyph` into an atlas.
* **CRT pipeline:** each frame goes cell grid → phosphor persistence → bloom blur → CRT composite. The composite pass adds:
  * barrel curvature, rounded tube corners and a bezel
  * scanlines and an aperture-grille mask
  * chromatic aberration
  * vignette, flicker, a rolling hum bar and static
  * a glass reflection
  * power-on/off beam animations

![green phosphor](docs/green.png)
![amber phosphor running htop](docs/amber-htop.png)

## Build & run

```sh
cargo run --release
cargo run --release -- --phosphor amber
cargo run --release -- -e htop
```

The default font is the IBM VGA 8x16 font from the Oldschool PC Font pack (`/usr/share/fonts/pc/Px_IBM_VGA8.ttf`). If that isn't installed, retroTerm falls back to DejaVu Sans Mono. See `config.example.toml` for all settings. The config lives at `~/.config/retroterm/config.toml`.

## Install as a .deb

```sh
./packaging/build-deb.sh
sudo apt install ./target/deb/retroterm_0.1.0_amd64.deb
```

This installs `/usr/bin/retroterm`, a desktop entry with an icon (search "retroTerm" in Activities), and the docs under `/usr/share/doc/retroterm`. Right-click the app icon to open amber, white or color windows.

The icon source is `packaging/retroterm.svg`. After editing it, regenerate the PNGs with `packaging/render-icons.py packaging/retroterm.svg packaging/icons 16 24 32 48 64 128 256 512`. That script needs python3-gi and librsvg.

## Hotkeys

| Keys | Action |
|---|---|
| Ctrl+Shift+C / V | Copy selection / paste (middle-click also pastes) |
| Ctrl+Shift+P | Cycle phosphor: green → amber → white → color |
| Ctrl+Shift+E | Toggle CRT effects |
| Ctrl+Shift+= / - / 0 | Font size up / down / reset |
| Shift+PgUp / PgDn / Home / End | Scrollback |
| F11 | Fullscreen |


## Screenshots for debugging

`RETROTERM_SCREENSHOT=out.png` writes one rendered frame to `out.png` and then exits. The capture happens after `RETROTERM_SCREENSHOT_DELAY` seconds (default 2.5). This is how the images above were made.

## Mouse

* **Selection:** drag to select. Double-click selects a word and triple-click selects a line. Selection follows the screen curvature, so you select what you see.
* **Mouse-aware apps** (htop, vim `mouse=a`, tmux, etc.) receive clicks, drags, motion and the wheel. retroTerm supports both SGR (1006) and legacy encodings. Hold **Shift** to select text instead.
* **Right-click menu:** copy, paste, select all, clear scrollback, phosphor choice, effects toggle, text size, fullscreen and quit. Use the mouse or the arrow keys, Enter and Esc. In mouse-aware apps, Shift+right-click opens it.
* **Focus reporting** (mode 1004) is supported.

## Limitations

* Bold and italic are synthesized from the regular face (pixel-smear and shear).
* No ligatures, and no Kitty keyboard protocol.
