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

## Hotkeys

| Keys | Action |
|---|---|
| Ctrl+Shift+C / V | Copy selection / paste (middle-click also pastes) |
| Ctrl+Shift+P | Cycle phosphor: green → amber → white → colour |
| Ctrl+Shift+E | Toggle CRT effects |
| Ctrl+Shift+= / - / 0 | Font size up / down / reset |
| Shift+PgUp / PgDn / Home / End | Scrollback |
| F11 | Fullscreen |

Mouse selection follows the screen curvature, so you select what you see.

## Screenshots for debugging

`RETROTERM_SCREENSHOT=out.png` writes one rendered frame to `out.png` and then exits. The capture happens after `RETROTERM_SCREENSHOT_DELAY` seconds (default 2.5). This is how the images above were made.

## Limitations

* Mouse reporting to applications (e.g. clicking in `htop` or vim's `mouse=a`) isn't implemented yet. The wheel still scrolls in alt-screen apps by sending arrow keys.
* Italic text and ligatures aren't rendered. Bold is synthesized from the regular face.
