# retroTerm

A GPU-accelerated terminal emulator that looks like an old CRT. It's written in Rust.

* **Terminal core:** [`alacritty_terminal`](https://crates.io/crates/alacritty_terminal) handles VT parsing, scrollback and the PTY.
* **Rendering:** `wgpu` + `winit`, with glyphs rasterized by `ab_glyph` into an atlas.
* **CRT pipeline:** each frame goes cell grid → phosphor persistence → bloom and halation → CRT composite, all in linear light, with sRGB applied at the end. The composite pass adds:
  * barrel curvature (spherical, or cylindrical like a Trinitron), rounded tube corners and a bezel
  * scanlines drawn as beam profiles: dim lines are thin, bright lines swell and fill the gaps
  * a phosphor mask on color tubes only (aperture grille, slot mask or shadow mask); monochrome tubes had a continuous phosphor
  * convergence error on color tubes (red and blue land slightly off, more toward the corners) and edge defocus on mono tubes
  * phosphor afterglow with a fade tuned by eye for each phosphor (amber has a long tail; on a color tube blue fades first and red lingers)
  * a tight glow plus wide halation from light scattering in the glass
  * vignette, flicker, horizontal sync jitter, a hum bar that rolls at the mains beat (about one pass every 16 s) and a glass reflection
  * high-voltage sag: a bright picture grows and dims slightly
  * power-on/off beam animations
  * optional beam simulation on 120 Hz+ displays (see [CRT extras](#crt-extras))

![green phosphor](docs/green.png)
![amber phosphor running htop](docs/amber-htop.png)

## Build & run

```sh
cargo run --release
cargo run --release -- --phosphor amber
cargo run --release -- -e htop
```

On Linux, building needs the ALSA headers for sound and libclang for the webcam bindings: `sudo apt install libasound2-dev pkg-config libclang-dev` (Debian/Ubuntu).

The default font is the IBM VGA 8x16 font from the Oldschool PC Font pack (`/usr/share/fonts/pc/Px_IBM_VGA8.ttf`). If that isn't installed, retroTerm falls back to DejaVu Sans Mono. See `config.example.toml` for all settings. The config lives at `~/.config/retroterm/config.toml` on Linux (see [Platforms](#platforms) for macOS and Windows).

## Platforms

retroTerm builds on Linux, macOS and Windows. Every push and merge request runs `.gitlab-ci.yml`, which builds and packages all three. Download the packages from each job's artifacts. Pushing a `vX.Y.Z` tag also uploads them to the package registry and creates a GitLab Release.

The Linux and Windows jobs run in Docker. The Windows `.exe` is cross-compiled with mingw-w64 (`x86_64-pc-windows-gnu`). The macOS job runs on a runner tagged `macos`, and it installs rustup if the runner doesn't have it.

| Platform | Package | Default font (if the VGA font isn't installed) | Config file |
|---|---|---|---|
| Linux | `.deb` and `.tar.gz` | DejaVu Sans Mono | `~/.config/retroterm/config.toml` |
| macOS | universal `.dmg` (Apple Silicon + Intel) | Menlo | `~/Library/Application Support/retroterm/config.toml` |
| Windows | `.zip` with `retroterm.exe` | Consolas | `%APPDATA%\retroterm\config.toml` |

retroTerm uses `Px_IBM_VGA8.ttf` whenever it's installed: on macOS in `~/Library/Fonts` or `/Library/Fonts`, and on Windows in the system or per-user font folder.

**macOS:** the app is ad-hoc signed but not notarized. The first time you open it, right-click `retroTerm.app` and choose **Open**, or run `xattr -dr com.apple.quarantine /Applications/retroTerm.app`. To build locally, run `packaging/macos/build-macos.sh` (needs `rustup target add aarch64-apple-darwin x86_64-apple-darwin`).

**Windows:** the release build has no console window, so `--help` output isn't visible there. To build on a Windows machine, run `packaging\windows\build-zip.ps1`. After changing the icon PNGs, regenerate `packaging/icons/retroterm.ico` with `packaging/make-ico.py packaging/icons/retroterm.ico packaging/icons/retroterm-{16,24,32,48,64,256}.png`.

## Updating to the latest build

retroTerm checks GitHub for a new release when it starts (at most once a day) and shows a notice if there is one. The menu then offers **Update to vX.Y.Z**: it downloads the package for your platform and installs it over the running copy (the .deb asks for your password through `pkexec`), and **Restart to update** starts the new version. **Check for updates** in the menu checks right away. Turn the startup check off with `check = false` under `[update]`.

From a checkout, these scripts download the newest successful CI build of `main` from GitLab and install it:

```sh
packaging/update-linux.sh          # .deb via apt, or --tarball for ~/.local/bin
packaging/macos/update-macos.sh    # replaces /Applications/retroTerm.app
```

They download through [glab](https://gitlab.com/gitlab-org/cli), so log in once first with `glab auth login --hostname ubuntu-desktop.taile0c276.ts.net`. Pass `--ref vX.Y.Z` to install a tagged build instead of `main`. If the same build is already installed, the script does nothing unless you pass `--force`. Run either script with `--help` to see all options.

### Update verification

The in-app updater checks each package against its GitHub release asset SHA-256 digest before extraction or installation. A missing or mismatched digest stops the installation. Choose **Cancel download** in the menu to stop a transfer. Cancellation takes effect at the next read and ends when installation starts. Windows and macOS attempt to restore the previous executable or app bundle if the final rename fails. On Linux, tarball updates use a same-directory rename and Debian updates use apt.

Release maintainers can additionally enable Ed25519 verification. Set `RETROTERM_UPDATE_KEY` at build time to the 32-byte raw public key encoded as 64 lowercase hex digits. Set the same variable for the GitLab GitHub release job and supply `RETROTERM_SIGNING_KEY` as a protected GitLab **file** variable containing the matching Ed25519 PEM private key. The job publishes a detached `.sig` for each asset, signing the tag, filename and prefixed SHA-256 digest separated by single spaces. Builds with a pinned key require the signature. Builds without a key rely on GitHub for the expected checksum.

## Install as a .deb

```sh
./packaging/build-deb.sh
sudo apt install ./target/deb/retroterm_0.1.0_amd64.deb
```

This installs `/usr/bin/retroterm`, a desktop entry with an icon (search "retroTerm" in Activities), and the docs under `/usr/share/doc/retroterm`. Right-click the app icon to open amber, white or color windows.

The icon source is `packaging/retroterm.svg`. After editing it, regenerate the PNGs with `packaging/render-icons.py packaging/retroterm.svg packaging/icons 16 24 32 48 64 128 256 512`. That script needs python3-gi and librsvg.

## Hotkeys

On macOS, use **Cmd** in place of **Ctrl+Shift** (Cmd+C / Cmd+V to copy and paste, Cmd+T for a new tab, and so on) and **Cmd+click** to open links. Cmd+Shift+[ / ] also switch tabs there.

| Keys | Action |
|---|---|
| Right-click, Ctrl+Shift+M, Menu key | Open the menu |
| Ctrl+Shift+K | Open the command palette |
| Ctrl+Shift+L | Split into two side-by-side panes |
| Ctrl+Shift+C / V | Copy selection / paste (middle-click also pastes) |
| Ctrl+Shift+P | Cycle phosphor: green → mint → amber → white → blue-white → custom → color |
| Ctrl+Shift+E | Toggle CRT effects |
| Ctrl+Shift+= / - / 0 | Font size up / down / reset |
| Shift+PgUp / PgDn / Home / End | Scrollback |
| Ctrl+Shift+F | Find in scrollback |
| Ctrl+Shift+D | Degauss |
| Ctrl+click | Open link (Ctrl+Shift+click in mouse-aware apps) |
| F11 | Fullscreen |
| Ctrl+Shift+T / W | New tab / close tab |
| Ctrl+PgDn / PgUp, Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+Shift+1 … 9 | Go to tab 1–9 |

## Commands and live configuration

Press **Ctrl+Shift+K** (**Cmd+K** on macOS) and type part of a command or monitor name. Use ↑ and ↓ to select, Enter to run, and Esc to dismiss.

Custom shortcuts go in `[bindings]`. Use a command name from the palette or `Palette` itself. Shortcuts match physical keys, take precedence over the defaults and ignore auto-repeat. Write modifiers in the order `ctrl`, `alt`, `shift`, `super` (Command on macOS), followed by a letter or a winit key code such as `F6`, `Digit1` or `ArrowRight`.

```toml
[bindings]
"ctrl+alt+s" = "Split panes"
"ctrl+alt+f" = "Focus other pane"
"ctrl+alt+u" = "Unsplit panes"
"F6" = "Palette"
```

Editing the config updates shortcuts, the performance profile, CRT settings, saved looks, font size, sound and the screen saver while the window is open. Other options apply on the next launch. Invalid TOML leaves the running settings intact. Saves use a sibling lock file and atomic replacement, keeping the previous valid contents in `config.toml.bak`.

## Tabs and panes

When more than one tab is open, the top row becomes a tab bar. Click a tab to switch to it, middle-click a tab to close it, or click `[+]` to open a new one. New tab and Close tab are also in the command palette. A tab's label is the title its shell sets, and a ♪ marks a tab whose bell rang in the background. On Linux, a new tab starts in the current tab's directory. `-e PROGRAM` runs only in the first tab; later tabs open your shell. Closing the last tab, or exiting its shell, closes the window.

If a program is still running in any tab, closing the window asks first and lists what would be ended. Background jobs (`command &`) don't count on Linux and macOS.


**Split panes** opens a fresh shell to the right of the current tab. Click a pane or run **Focus other pane**. Selecting another tab replaces the right pane. **Unsplit panes** keeps both shells open as tabs. Closing either visible tab also ends the split.

Set `restore_session = true` above the first TOML section to restore the last window closed using this config. retroTerm reads `config.session.toml` next to the default config and opens fresh shells with the saved tab count, focus and split. Linux also restores working directories that still exist. The file holds directory paths in plain text. Running programs and scrollback are discarded. Launching with `-e`, screenshot capture or benchmarking bypasses workspace restoration and saving.

## Rendering profiles

Choose a **Profile** command for this window or set `performance` above the first TOML section for future launches.

| Profile | Behavior |
|---|---|
| `battery` | Skips bloom and beam simulation, stops continuous flicker and noise, and lets the display rest after effects settle. |
| `balanced` | Uses configured animation during activity. After two seconds of inactivity, reduces idle animation to about eight frames per second. |
| `authentic` | Default. Follows the configured animation and beam simulation settings. |
| `maximum` | Enables continuous animation and requests beam simulation when the display supports it. |

Use **Copy preset** to put the current visual settings on the clipboard as TOML. Run **Paste preset** in another window to apply the look. This leaves webcam, power, animation, beam simulation and burn-in preferences alone. **Cold start** replays power-on and enables tube warm-up. **Degauss** runs the coil effect.

## CRT extras

* **Degauss** (Ctrl+Shift+D, or Settings → Tube → Degauss): the picture shakes and rainbow blotches swirl and fade over about two seconds, the way a monitor's degaussing coil did, with the matching "bwong".
* **Custom phosphor:** pick any hue and saturation from **Settings → Phosphor**. It works like the other mono phosphors.
* **Saved looks:** save your tuned settings as named looks in the Presets menu. **Save current look...** asks for a name in a bar at the bottom of the screen (Enter saves, Esc cancels), and **Rename this look...** renames the selected one. They're stored as `[[look]]` tables in the config.
* **Monitors** (Presets → Monitors): looks modeled on real monitors: Apple Monitor II and III, Commodore 1702, 1084 and PET 2001, DEC VT100 and VT220 (amber), IBM 5151, 5153 and 5154, and Sony Trinitron. They're tuned by eye, not measured. Besides the phosphor and sliders, they set the tube shape, the **Text mode** of the machine they came with and, on color monitors, the mask and composite signal. The other presets leave those as they are, so to get smooth text back, pick **Native resolution** in Settings → Text.
* **Tube** (Settings → Tube): choose the color mask (aperture grille, slot mask or shadow mask) and the glass shape (spherical, or flat-vertical like a Trinitron).
* **Beam simulation** (Settings → Tube, 120 Hz+ displays only): each 60 Hz frame is split across your display's refreshes, and only the band the electron beam just swept lights up. A bright pixel spills into the following refreshes, so each frame still averages to the right brightness. This brings back a real CRT's motion clarity and 60 Hz flicker. It needs a steady frame rate, and it's off for screenshots.
* **Warm-up** (Settings → Tube → Warm-up drift, on by default): for the first 15 seconds or so after power-on, the picture is dimmer, a little small, soft and misconverged, and settles as the tube warms.
* **Mode switches** (Settings → Tube → Mode-switch clunk, on by default): changing the text size or text mode, going fullscreen, or finishing a window resize clicks a relay the way a monitor did when the video mode changed. The picture blanks for a moment, then rolls and tears before it locks on.
* **Cursor glow** (Settings → Tube → Cursor glow, on by default): turn it off to save power. The blinking cursor then appears and disappears without glow or afterglow, so a still screen at a prompt doesn't rerun those passes on every blink. Text keeps its glow. The config key is `cursor_glow` under `[crt]`.
* **Monitor controls** (Settings → Monitor): tilt, pincushion and trapezoid, like the adjustment knobs on a real monitor, with **Reset geometry**. Mouse selection follows them. Presets don't change them.
* **Signal** (Settings → Monitor): **Ghosting** adds a faint, soft echo to the right, like a long or mismatched cable, and **Smear** makes bright strokes trail to the right, like a video amplifier running out of bandwidth. On the color phosphor, **Composite color** blurs color sideways and adds the crawling dots seen along color edges.
* **Room & glass** (Settings → Monitor): **Room light** brings the room into the picture: blacks turn the gray-green of the phosphor coating, the curved glass reflects the room faintly (more toward the edges), and the bezel picks up the light. **Dust & smudges** puts specks and smudges on the glass, lit by the picture behind them and the room in front. With **Room from webcam** on, the reflection and the light's color come from your webcam instead of a stand-in room. Each frame is shrunk to a mirrored 64x36 image straight away, a couple of times a second; nothing else is kept, and nothing is saved or sent. Your camera's light stays on while it's in use. On macOS, the app asks for camera access the first time.
* **Text mode** (Settings → Text): **VGA** (16 lines per character), **EGA** (14) or **CGA** (8) draw each character with that many rows of hard-edged pixels, scaled up, the way a character ROM did. **Apple II**, **Commodore 64**, **Commodore PET** (8) and **DEC terminal** (10) use those machines' lettering. CGA and these four use built-in pixel fonts instead of yours, and show bold as brighter rather than thicker; characters they don't have come from your font. The DEC lettering comes from [Glass TTY VT220](https://github.com/svofski/glasstty) (public domain), and the CGA set from [font8x8](https://crates.io/crates/font8x8) (MIT). The scanlines then line up one per pixel row.
* **Burn-in** (Effects slider, off by default): text that stays in one place for minutes slowly burns into the phosphor. It shows as a faint ghost after the screen changes, and heals over about half an hour. It builds while the window is idle, too. Turning the slider up makes ghosts more visible. Saved looks and presets don't change it.

## Screen saver

After a stretch with no keyboard or mouse input (10 minutes by default), retroTerm shows a text-mode screen saver inside the CRT. Any key, click, scroll or real mouse movement brings the terminal back, and that input isn't passed to the terminal. Pick the saver and the delay in Settings → Screen:

* **Starfield:** stars rush toward you.
* **Character rain:** columns of falling characters.
* **Bouncing logo:** a retroTerm badge that bounces off the edges and flashes when it hits one.
* **Blank screen:** just the dark tube.
* **Off.**

The delay can be 1, 5, 10, 30 or 60 minutes, and **Preview** starts the saver right away. Your choice is saved under `[screensaver]`.

## Sound

retroTerm makes the noises an old monitor made. All of them are synthesized in code, so no audio files ship:

* **Power on:** a relay thunk, static crackle, mains hum and a faint flyback whine. It plays with the power-on animation.
* **Power off:** a falling zap as the picture collapses.
* **Bell:** a PC-speaker square-wave beep. A burst of bells beeps once.
* **Key clicks** (off by default): a short mechanical click for each key you type.
* **CRT hum** (off by default): the steady high-pitched whine of a running set, from the flyback transformer at the 15.7 kHz line rate, plus a faint mains buzz. It fades in and out, and follows the volume setting. Like a real flyback, it works harder on a bright picture: a white screen makes it louder and a touch lower, and a sudden jump in brightness gives a little static tick from the glass.
* **Mode switch:** a relay clacks twice as the picture re-syncs (see [CRT extras](#crt-extras)).

**Settings → Sound** turns sound effects, key clicks and the CRT hum on or off, sets the volume (Quiet, Medium or Loud) and has a **Test sound** button that plays a degauss "bwong". These choices are saved with your other settings, under `[sound]`. retroTerm opens the audio device only when the first sound plays, and pauses it when nothing is playing (the hum keeps it open while it's on). If there's no audio device, it stays silent.

## Find and links

Press **Ctrl+Shift+F**, or choose **Find** in the command palette, to search the scrollback. A find bar opens on the bottom row; it moves to the top if the current match is on the bottom row. Results update as you type, starting from the newest output. **Enter** (or ↑) goes to the next older match, and **Shift+Enter** (or ↓) to the next newer one. Searches wrap around at both ends. The bar shows which match you're on and how many there are. Every match on screen is highlighted, and the current one is highlighted brighter. The query is a regular expression. It ignores case unless you type a capital letter. Ctrl+Shift+V pastes into the query. **Esc** closes the bar, jumps back to the live screen and leaves the last match selected, so Ctrl+Shift+C copies it.

Hold **Ctrl** over a URL to underline it, then **Ctrl+click** to open it in your default browser. In mouse-aware apps, use **Ctrl+Shift+click**. retroTerm recognizes `http(s)://`, `ftp://`, `file://` and `mailto:` links, including links that wrap onto the next line, and leaves trailing punctuation out of the link. It also recognizes links that programs mark with OSC 8 (`ls --hyperlink`, `gcc` diagnostics and similar), even when the visible text isn't a URL. Right-click a link to get **Open link** and **Copy link address** in the menu.

## Screenshots and benchmarks for debugging

`RETROTERM_SCREENSHOT=out.png` writes one rendered frame to `out.png` and then exits. The capture happens after `RETROTERM_SCREENSHOT_DELAY` seconds (default 2.5). This is how the images above were made.

`RETROTERM_BENCH=8` turns vsync off, times every frame for 8 seconds (after a 2-second warm-up), prints the mean, p50, p95 and p99 frame times to stderr, and exits. Compare runs on the same machine, and let it cool between them: laptops throttle.

### Repeatable Linux checks

The Linux CI job installs Xvfb, xdotool, Mesa software Vulkan, DejaVu Sans Mono, Pillow and the X11 libraries. Run these from the checkout root with those dependencies installed.

```sh
cargo build --locked
xvfb-run -a tests/visual/run.sh
timeout 45 xvfb-run -a tests/visual/workspace.sh
cargo test --locked benchmark_search -- --ignored --nocapture
BIN=target/debug/retroterm xvfb-run -a tests/visual/run.sh bench
```

The visual test compares green, amber, white and color captures against the PNGs in `tests/visual`. To deliberately replace them after a rendering change, run `xvfb-run -a tests/visual/run.sh record` and review the image diffs. The workspace test exercises real shells, a custom keybinding, live reload, pane focus and a restart. The search benchmark uses 100,000 lines. The render benchmark runs a still and a scrolling scene, and prints CPU time per frame plus GPU time per pass where the driver supports timestamps. For performance comparisons use the same binary profile and driver on every run.

## Mouse

* **Selection:** drag to select. Double-click selects a word and triple-click selects a line. Selection follows the screen curvature, so you select what you see.
* **Mouse-aware apps** (htop, vim `mouse=a`, tmux, etc.) receive clicks, drags, motion and the wheel. retroTerm supports both SGR (1006) and legacy encodings. Hold **Shift** to select text instead.
* **Menu:** right-click (Shift+right-click in mouse-aware apps), or press Ctrl+Shift+M or the Menu key to open it at the text cursor. It has **Presets**, **Settings...**, updates and **Help**. On a link it also offers to open or copy it. Everything else, such as tabs, panes and copying, has a keyboard shortcut and is in the command palette.
  * **Presets:** Green monochrome, Amber terminal, Paper white, Color TV, Crisp and Heavy retro, a **Monitors** submenu of real monitors, then your own saved looks. A dot marks the one your settings match. **Save current look...** saves your current settings under a name you type (up to 9 looks). **Rename this look...** and **Delete this look** work on the selected one.
* **Settings panel:** a large window in the middle of the screen, with a row of tabs. It stays open while you use the terminal. Click the terminal to type there and click the panel to go back to it; a double frame means the panel has the keyboard. Switch tabs by clicking them, scrolling over them, or with Tab and Shift+Tab. Close it with `[x]`, **Close** or Esc.
  * **Phosphor:** green, mint green, amber, white, blue-white, custom or color, with color swatches, and CRT effects on/off. Hue and saturation sliders set the custom phosphor; moving either one switches to it.
  * **Effects:** live sliders for curvature, scanlines, mask, glow, afterglow, convergence, vignette, flicker, noise, hum bar, glass, brightness and burn-in, and a reset. Drag or click a bar, scroll over it, or use ←/→.
  * **Tube:** the mask, tube shape and beam simulation, then **Degauss** and the animation, power on/off, warm-up, mode-switch and cursor-glow toggles.
  * **Monitor:** the monitor controls, signal and room & glass settings.
  * **Text:** text size and text mode.
  * **Screen:** fullscreen and the screen saver. In fullscreen there's no bezel and the picture fills the whole screen.
  * **Sound:** sound effects, key clicks, CRT hum, volume and a test sound.
  * **Save settings** writes the current look, text size and window size to your config file, keeping your comments. You rarely need it: when you quit, retroTerm writes back anything you changed, so the next launch starts where you left off. Settings you didn't touch, including one-off flags like `--phosphor`, aren't saved.

  Keys, in both: ↑/↓ move, → opens a submenu (in the menu), ← closes it, Tab and Shift+Tab switch tabs (in Settings), Enter or Space activates, Esc closes, and the underlined letter jumps straight to an item.
* **Focus reporting** (mode 1004) is supported.

## Limitations

* Bold and italic are synthesized from the regular face (pixel-smear and shear).
* No ligatures, and no Kitty keyboard protocol.

### Prioritized compatibility and accessibility follow-ups

1. Evaluate screen reader and assistive technology integration, keyboard-only
   operation, and readable high-contrast settings with users who rely on them.
2. Add Kitty keyboard protocol support and test interactive applications that
   rely on extended key reporting.
3. Investigate ligature support and proper bold and italic font faces while
   preserving terminal cell alignment and fallback behavior.
