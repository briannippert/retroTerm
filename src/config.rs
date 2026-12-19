use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

/// Fonts tried, in order, when the config doesn't name one.
#[cfg(not(any(target_os = "macos", windows)))]
fn default_fonts() -> Vec<PathBuf> {
    paths(&[
        "/usr/share/fonts/pc/Px_IBM_VGA8.ttf",
        "/usr/share/fonts/pc/Px_IBM_VGA9.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
    ])
}

/// Fallback fonts, tried in order, for characters the primary font lacks.
#[cfg(not(any(target_os = "macos", windows)))]
fn default_fallbacks() -> Vec<PathBuf> {
    paths(&[
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/freefont/FreeMono.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansSymbols-Regular.ttf",
    ])
}

#[cfg(target_os = "macos")]
fn default_fonts() -> Vec<PathBuf> {
    // A user-installed VGA font wins, then the system monospace fonts.
    let mut dirs: Vec<PathBuf> = dirs::home_dir()
        .map(|h| h.join("Library/Fonts"))
        .into_iter()
        .collect();
    dirs.push("/Library/Fonts".into());
    let mut out: Vec<PathBuf> = ["Px_IBM_VGA8.ttf", "Px_IBM_VGA9.ttf"]
        .iter()
        .flat_map(|f| dirs.iter().map(move |d| d.join(f)))
        .collect();
    out.extend(paths(&[
        "/System/Library/Fonts/Menlo.ttc",
        "/System/Library/Fonts/Monaco.ttf",
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Supplemental/Courier New.ttf",
    ]));
    out
}

#[cfg(target_os = "macos")]
fn default_fallbacks() -> Vec<PathBuf> {
    paths(&[
        "/System/Library/Fonts/Menlo.ttc",
        "/System/Library/Fonts/Apple Symbols.ttf",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    ])
}

/// The system font directory and the per-user one.
#[cfg(windows)]
fn windows_font_dirs() -> [PathBuf; 2] {
    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
    let user = dirs::data_local_dir()
        .unwrap_or_default()
        .join(r"Microsoft\Windows\Fonts");
    [PathBuf::from(windir).join("Fonts"), user]
}

#[cfg(windows)]
fn default_fonts() -> Vec<PathBuf> {
    let [system, user] = windows_font_dirs();
    let mut out: Vec<PathBuf> = ["Px_IBM_VGA8.ttf", "Px_IBM_VGA9.ttf"]
        .iter()
        .flat_map(|f| [user.join(f), system.join(f)])
        .collect();
    out.extend(
        ["consola.ttf", "lucon.ttf", "cour.ttf"]
            .iter()
            .map(|f| system.join(f)),
    );
    out
}

#[cfg(windows)]
fn default_fallbacks() -> Vec<PathBuf> {
    let [system, _] = windows_font_dirs();
    ["consola.ttf", "seguisym.ttf", "segoeui.ttf", "arial.ttf"]
        .iter()
        .map(|f| system.join(f))
        .collect()
}

#[allow(dead_code)]
fn paths(list: &[&str]) -> Vec<PathBuf> {
    list.iter().map(PathBuf::from).collect()
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Performance {
    Battery,
    Balanced,
    #[default]
    Authentic,
    Maximum,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Config {
    pub restore_session: bool,
    pub bindings: std::collections::BTreeMap<String, String>,
    pub performance: Performance,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub shell: ShellConfig,
    pub crt: CrtConfig,
    pub sound: SoundConfig,
    pub screensaver: ScreensaverConfig,
    /// Looks the user saved from the Presets menu.
    #[serde(rename = "look")]
    pub looks: Vec<Look>,
    pub scrollback: Scrollback,
    pub update: UpdateConfig,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct UpdateConfig {
    /// Look for a new release on GitHub at startup, at most once a day.
    pub check: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self { check: true }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SaverKind {
    Off,
    Starfield,
    Rain,
    Bounce,
    Blank,
}

impl SaverKind {
    pub const ALL: [SaverKind; 5] = [
        SaverKind::Off,
        SaverKind::Starfield,
        SaverKind::Rain,
        SaverKind::Bounce,
        SaverKind::Blank,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SaverKind::Off => "off",
            SaverKind::Starfield => "starfield",
            SaverKind::Rain => "rain",
            SaverKind::Bounce => "bounce",
            SaverKind::Blank => "blank",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SaverKind::Off => "Off",
            SaverKind::Starfield => "Starfield",
            SaverKind::Rain => "Character rain",
            SaverKind::Bounce => "Bouncing logo",
            SaverKind::Blank => "Blank screen",
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ScreensaverConfig {
    pub kind: SaverKind,
    /// Minutes without keyboard or mouse input before it starts.
    pub minutes: u32,
}

impl Default for ScreensaverConfig {
    fn default() -> Self {
        Self {
            kind: SaverKind::Starfield,
            minutes: 10,
        }
    }
}

/// A look saved by the user: a name plus the CRT settings.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Look {
    pub name: String,
    #[serde(flatten)]
    pub crt: CrtConfig,
}

impl Look {
    /// The look applied on top of `base`, keeping its non-visual switches.
    pub fn apply(&self, base: &CrtConfig) -> CrtConfig {
        CrtConfig {
            enabled: true,
            ..keep_switches(self.crt.clone(), base)
        }
    }

    pub fn matches(&self, c: &CrtConfig) -> bool {
        same_look(&self.apply(c), c)
    }
}

/// `look` with `base`'s settings that aren't part of a look.
fn keep_switches(look: CrtConfig, base: &CrtConfig) -> CrtConfig {
    CrtConfig {
        animate: base.animate,
        power_on: base.power_on,
        scanline_period: base.scanline_period,
        bloom_spread: base.bloom_spread,
        tube_curvature: base.tube_curvature,
        burn_in: base.burn_in,
        mask_type: base.mask_type,
        tube_shape: base.tube_shape,
        beam_sim: base.beam_sim,
        room_light: base.room_light,
        tilt: base.tilt,
        pincushion: base.pincushion,
        trapezoid: base.trapezoid,
        composite: base.composite,
        warm_up: base.warm_up,
        mode_switch: base.mode_switch,
        cursor_glow: base.cursor_glow,
        webcam: base.webcam,
        text_mode: base.text_mode,
        ..look
    }
}

/// Same phosphor (and custom color) and every slider value.
fn same_look(a: &CrtConfig, b: &CrtConfig) -> bool {
    let close = |k: &Param| (k.get(a) - k.get(b)).abs() < 1e-4;
    a.phosphor == b.phosphor
        && b.enabled
        && Param::ALL.iter().all(close)
        && (a.phosphor != Phosphor::Custom || Param::COLOR.iter().all(close))
}

/// HSV (hue in degrees, saturation and value 0..1) to linear-ish RGB.
pub fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct SoundConfig {
    /// Power on/off, bell and degauss sounds.
    pub enabled: bool,
    /// 0..1
    pub volume: f32,
    /// A click for every key typed.
    pub key_clicks: bool,
    /// The steady high-pitched whine of a running CRT.
    pub hum: bool,
}

impl Default for SoundConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: 0.5,
            key_clicks: false,
            hum: false,
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(transparent)]
pub struct Scrollback(pub usize);

impl Default for Scrollback {
    fn default() -> Self {
        Scrollback(10_000)
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FontConfig {
    pub path: Option<PathBuf>,
    pub fallback: Option<PathBuf>,
    /// Pixel size before HiDPI scaling. 32 = 2x for 8x16 VGA fonts.
    pub size: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            path: None,
            fallback: None,
            size: 32.0,
        }
    }
}

impl FontConfig {
    pub fn resolve_path(&self) -> Option<PathBuf> {
        self.path
            .clone()
            .filter(|p| p.exists())
            .or_else(|| default_fonts().into_iter().find(|p| p.exists()))
    }

    /// The configured fallback (if any) followed by the default chain.
    pub fn resolve_fallbacks(&self) -> Vec<PathBuf> {
        self.fallback
            .iter()
            .cloned()
            .chain(default_fallbacks())
            .filter(|p| p.exists())
            .collect()
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct WindowConfig {
    pub columns: u16,
    pub rows: u16,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            columns: 100,
            rows: 30,
        }
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ShellConfig {
    pub program: Option<String>,
    pub args: Vec<String>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Phosphor {
    Green,
    /// The bluer green of Apple's and Commodore's monitors.
    Mint,
    Amber,
    White,
    /// The cold tint of early built-in and TV-derived screens.
    #[serde(rename = "blue-white")]
    BlueWhite,
    /// Any hue, from `custom_hue` / `custom_saturation`.
    Custom,
    Color,
}

impl Phosphor {
    pub const ALL: [Phosphor; 7] = [
        Phosphor::Green,
        Phosphor::Mint,
        Phosphor::Amber,
        Phosphor::White,
        Phosphor::BlueWhite,
        Phosphor::Custom,
        Phosphor::Color,
    ];

    /// The fixed phosphors' tint; Custom's comes from `CrtConfig::tint`.
    pub fn rgb(self) -> [f32; 3] {
        match self {
            Phosphor::Green => [0.25, 1.0, 0.40],
            Phosphor::Mint => [0.30, 1.0, 0.68],
            Phosphor::Amber => [1.0, 0.70, 0.10],
            Phosphor::White => [0.88, 0.93, 1.0],
            Phosphor::BlueWhite => [0.68, 0.84, 1.0],
            Phosphor::Custom | Phosphor::Color => [1.0, 1.0, 1.0],
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    pub fn is_mono(self) -> bool {
        self != Phosphor::Color
    }

    /// Config-file / CLI name.
    pub fn name(self) -> &'static str {
        match self {
            Phosphor::Green => "green",
            Phosphor::Mint => "mint",
            Phosphor::Amber => "amber",
            Phosphor::White => "white",
            Phosphor::BlueWhite => "blue-white",
            Phosphor::Custom => "custom",
            Phosphor::Color => "color",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Phosphor::Green => "Green",
            Phosphor::Mint => "Mint green",
            Phosphor::Amber => "Amber",
            Phosphor::White => "White",
            Phosphor::BlueWhite => "Blue-white",
            Phosphor::Custom => "Custom",
            Phosphor::Color => "Color",
        }
    }
}

/// The color tube's phosphor mask. Monochrome tubes have none: their
/// phosphor is one continuous coating.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MaskType {
    /// Vertical stripes (Trinitron, Diamondtron).
    #[default]
    Grille,
    /// Stripes broken into staggered slots (most TVs).
    Slot,
    /// Round dot triads in a delta pattern (most PC monitors).
    Shadow,
}

impl MaskType {
    pub const ALL: [MaskType; 3] = [MaskType::Grille, MaskType::Slot, MaskType::Shadow];

    pub fn name(self) -> &'static str {
        match self {
            MaskType::Grille => "grille",
            MaskType::Slot => "slot",
            MaskType::Shadow => "shadow",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MaskType::Grille => "Aperture grille",
            MaskType::Slot => "Slot mask",
            MaskType::Shadow => "Shadow mask",
        }
    }
}

/// The shape of the glass.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum TubeShape {
    /// Curved both ways, like most tubes.
    #[default]
    Spherical,
    /// Curved left to right only, flat top to bottom (Trinitron).
    Cylindrical,
}

impl TubeShape {
    pub const ALL: [TubeShape; 2] = [TubeShape::Spherical, TubeShape::Cylindrical];

    pub fn name(self) -> &'static str {
        match self {
            TubeShape::Spherical => "spherical",
            TubeShape::Cylindrical => "cylindrical",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TubeShape::Spherical => "Spherical tube",
            TubeShape::Cylindrical => "Flat-vertical tube",
        }
    }
}

/// How finely text is drawn. The old modes draw each glyph with a fixed
/// number of pixel rows, scaled up blocky, so every scanline is one row of
/// the character, as on a real text-mode display.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "lowercase")]
pub enum TextMode {
    /// Smooth text at the window's full resolution.
    #[default]
    Native,
    /// 16 rows per character (VGA, 720x400).
    Vga,
    /// 14 rows per character (EGA and MDA).
    Ega,
    /// 8 rows per character (CGA).
    Cga,
    /// The Apple IIe's characters, 8 rows.
    Apple2,
    /// The Commodore 64's characters, 8 rows.
    C64,
    /// The Commodore PET's characters, 8 rows.
    Pet,
    /// The DEC VT220's characters, 10 rows.
    Dec,
}

impl TextMode {
    pub const ALL: [TextMode; 8] = [
        TextMode::Native,
        TextMode::Vga,
        TextMode::Ega,
        TextMode::Cga,
        TextMode::Apple2,
        TextMode::C64,
        TextMode::Pet,
        TextMode::Dec,
    ];

    pub fn name(self) -> &'static str {
        match self {
            TextMode::Native => "native",
            TextMode::Vga => "vga",
            TextMode::Ega => "ega",
            TextMode::Cga => "cga",
            TextMode::Apple2 => "apple2",
            TextMode::C64 => "c64",
            TextMode::Pet => "pet",
            TextMode::Dec => "dec",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TextMode::Native => "Native resolution",
            TextMode::Vga => "VGA text (16 lines)",
            TextMode::Ega => "EGA text (14 lines)",
            TextMode::Cga => "CGA text (8 lines)",
            TextMode::Apple2 => "Apple II (8 lines)",
            TextMode::C64 => "Commodore 64 (8 lines)",
            TextMode::Pet => "Commodore PET (8 lines)",
            TextMode::Dec => "DEC terminal (10 lines)",
        }
    }

    /// Pixel rows per character, or None for native.
    pub fn rows(self) -> Option<u32> {
        match self {
            TextMode::Native => None,
            TextMode::Vga => Some(16),
            TextMode::Ega => Some(14),
            TextMode::Cga | TextMode::Apple2 | TextMode::C64 | TextMode::Pet => Some(8),
            TextMode::Dec => Some(10),
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct CrtConfig {
    pub phosphor: Phosphor,
    /// Master switch for all CRT effects.
    pub enabled: bool,
    /// Keep redrawing continuously for flicker/noise; false saves power.
    pub animate: bool,
    pub power_on: bool,
    /// Barrel distortion of the picture (text).
    pub curvature: f32,
    /// Curvature of the glass outline / bezel.
    pub tube_curvature: f32,
    pub scanlines: f32,
    /// Scanline period in physical pixels; 0 = derive from cell height.
    pub scanline_period: f32,
    pub mask: f32,
    pub bloom: f32,
    pub bloom_spread: f32,
    /// Phosphor persistence time constant in seconds.
    pub persistence: f32,
    /// Chromatic aberration in pixels at the screen edge.
    pub chromatic: f32,
    pub vignette: f32,
    pub flicker: f32,
    pub noise: f32,
    pub hum_bar: f32,
    pub glass: f32,
    pub brightness: f32,
    /// Custom phosphor hue, degrees.
    pub custom_hue: f32,
    pub custom_saturation: f32,
    /// How visibly long-static text burns into the screen (0 = off).
    pub burn_in: f32,
    /// The color phosphor's mask pattern.
    pub mask_type: MaskType,
    pub tube_shape: TubeShape,
    /// On 120 Hz+ displays, draw the picture as a rolling 60 Hz beam scan.
    pub beam_sim: bool,
    /// Faint echo of the picture to the right, from a mismatched cable.
    pub ghosting: f32,
    /// Bright strokes trail to the right: the video amplifier's bandwidth.
    pub smear: f32,
    /// Dust specks and smudges on the glass.
    pub dust: f32,
    /// How much room light falls on the glass (0 = a dark room).
    pub room_light: f32,
    /// Monitor controls: rotation, pincushion and trapezoid, each -1..1.
    pub tilt: f32,
    pub pincushion: f32,
    pub trapezoid: f32,
    /// Color tube fed a composite signal: color bleed and dot crawl.
    pub composite: bool,
    /// After power-on, the picture brightens, sharpens and settles.
    pub warm_up: bool,
    /// Text size changes, fullscreen and window resizes click a relay and
    /// make the picture re-sync, like a monitor changing video mode.
    pub mode_switch: bool,
    /// The blinking cursor glows and fades like the rest of the picture.
    /// Off saves power: its blink no longer reruns the glow passes.
    pub cursor_glow: bool,
    /// Take the room's light and reflection from the webcam.
    pub webcam: bool,
    pub text_mode: TextMode,
}

impl CrtConfig {
    /// The phosphor's tint, including a custom color.
    pub fn tint(&self) -> [f32; 3] {
        match self.phosphor {
            Phosphor::Custom => hsv(self.custom_hue, self.custom_saturation, 1.0),
            p => p.rgb(),
        }
    }
}

impl Default for CrtConfig {
    fn default() -> Self {
        Self {
            phosphor: Phosphor::Green,
            enabled: true,
            animate: true,
            power_on: true,
            curvature: 0.035,
            tube_curvature: 0.12,
            scanlines: 0.45,
            scanline_period: 0.0,
            mask: 0.20,
            bloom: 0.55,
            bloom_spread: 1.6,
            persistence: 0.07,
            chromatic: 1.2,
            vignette: 0.35,
            flicker: 0.025,
            noise: 0.035,
            hum_bar: 0.05,
            glass: 0.05,
            brightness: 1.2,
            custom_hue: 190.0,
            custom_saturation: 0.75,
            burn_in: 0.0,
            mask_type: MaskType::Grille,
            tube_shape: TubeShape::Spherical,
            beam_sim: false,
            ghosting: 0.0,
            smear: 0.0,
            dust: 0.0,
            room_light: 0.0,
            tilt: 0.0,
            pincushion: 0.0,
            trapezoid: 0.0,
            composite: false,
            warm_up: true,
            mode_switch: true,
            cursor_glow: true,
            webcam: false,
            text_mode: TextMode::Native,
        }
    }
}

/// A CRT parameter that can be tuned live from the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    Curvature,
    Scanlines,
    Mask,
    Glow,
    Afterglow,
    Fringe,
    Vignette,
    Flicker,
    Noise,
    HumBar,
    Glass,
    Brightness,
    BurnIn,
    Hue,
    Saturation,
    Ghosting,
    Smear,
    Dust,
    RoomLight,
    Tilt,
    Pincushion,
    Trapezoid,
}

impl Param {
    /// The custom phosphor color's sliders (in the Phosphor menu).
    pub const COLOR: [Param; 2] = [Param::Hue, Param::Saturation];

    /// Monitor controls (adjustments to the set, kept by presets).
    pub const MONITOR: [Param; 3] = [Param::Tilt, Param::Pincushion, Param::Trapezoid];

    /// The Signal menu's sliders.
    pub const SIGNAL: [Param; 2] = [Param::Ghosting, Param::Smear];

    /// The look's sliders, which presets set: the Effects menu's (all but
    /// burn-in), the Signal menu's and dust.
    pub const ALL: [Param; 15] = [
        Param::Curvature,
        Param::Scanlines,
        Param::Mask,
        Param::Glow,
        Param::Afterglow,
        Param::Fringe,
        Param::Vignette,
        Param::Flicker,
        Param::Noise,
        Param::HumBar,
        Param::Glass,
        Param::Brightness,
        Param::Ghosting,
        Param::Smear,
        Param::Dust,
    ];

    /// (label, min, max, step)
    pub fn spec(self) -> (&'static str, f32, f32, f32) {
        match self {
            Param::Curvature => ("Curvature", 0.0, 0.15, 0.005),
            Param::Scanlines => ("Scanlines", 0.0, 1.0, 0.05),
            Param::Mask => ("Mask", 0.0, 0.6, 0.05),
            Param::Glow => ("Glow", 0.0, 1.5, 0.05),
            Param::Afterglow => ("Afterglow", 0.0, 0.3, 0.01),
            Param::Fringe => ("Convergence", 0.0, 4.0, 0.2),
            Param::Vignette => ("Vignette", 0.0, 1.0, 0.05),
            Param::Flicker => ("Flicker", 0.0, 0.1, 0.005),
            Param::Noise => ("Noise", 0.0, 0.15, 0.005),
            Param::HumBar => ("Hum bar", 0.0, 0.2, 0.01),
            Param::Glass => ("Glass", 0.0, 0.2, 0.01),
            Param::Brightness => ("Brightness", 0.6, 1.8, 0.05),
            Param::BurnIn => ("Burn-in", 0.0, 1.0, 0.05),
            Param::Hue => ("Hue", 0.0, 355.0, 5.0),
            Param::Saturation => ("Saturation", 0.0, 1.0, 0.05),
            Param::Ghosting => ("Ghosting", 0.0, 1.0, 0.05),
            Param::Smear => ("Smear", 0.0, 1.0, 0.05),
            Param::Dust => ("Dust & smudges", 0.0, 1.0, 0.05),
            Param::RoomLight => ("Room light", 0.0, 1.0, 0.05),
            Param::Tilt => ("Tilt", -1.0, 1.0, 0.05),
            Param::Pincushion => ("Pincushion", -1.0, 1.0, 0.05),
            Param::Trapezoid => ("Trapezoid", -1.0, 1.0, 0.05),
        }
    }

    pub fn get(self, c: &CrtConfig) -> f32 {
        match self {
            Param::Curvature => c.curvature,
            Param::Scanlines => c.scanlines,
            Param::Mask => c.mask,
            Param::Glow => c.bloom,
            Param::Afterglow => c.persistence,
            Param::Fringe => c.chromatic,
            Param::Vignette => c.vignette,
            Param::Flicker => c.flicker,
            Param::Noise => c.noise,
            Param::HumBar => c.hum_bar,
            Param::Glass => c.glass,
            Param::Brightness => c.brightness,
            Param::BurnIn => c.burn_in,
            Param::Hue => c.custom_hue,
            Param::Saturation => c.custom_saturation,
            Param::Ghosting => c.ghosting,
            Param::Smear => c.smear,
            Param::Dust => c.dust,
            Param::RoomLight => c.room_light,
            Param::Tilt => c.tilt,
            Param::Pincushion => c.pincushion,
            Param::Trapezoid => c.trapezoid,
        }
    }

    fn slot(self, c: &mut CrtConfig) -> &mut f32 {
        match self {
            Param::Curvature => &mut c.curvature,
            Param::Scanlines => &mut c.scanlines,
            Param::Mask => &mut c.mask,
            Param::Glow => &mut c.bloom,
            Param::Afterglow => &mut c.persistence,
            Param::Fringe => &mut c.chromatic,
            Param::Vignette => &mut c.vignette,
            Param::Flicker => &mut c.flicker,
            Param::Noise => &mut c.noise,
            Param::HumBar => &mut c.hum_bar,
            Param::Glass => &mut c.glass,
            Param::Brightness => &mut c.brightness,
            Param::BurnIn => &mut c.burn_in,
            Param::Hue => &mut c.custom_hue,
            Param::Saturation => &mut c.custom_saturation,
            Param::Ghosting => &mut c.ghosting,
            Param::Smear => &mut c.smear,
            Param::Dust => &mut c.dust,
            Param::RoomLight => &mut c.room_light,
            Param::Tilt => &mut c.tilt,
            Param::Pincushion => &mut c.pincushion,
            Param::Trapezoid => &mut c.trapezoid,
        }
    }

    /// Clamp to the range and snap to the step.
    pub fn quantize(self, v: f32) -> f32 {
        let (_, min, max, step) = self.spec();
        let snapped = min + ((v - min) / step).round() * step;
        // Trim float noise (0.35000002 → 0.35) so saved configs stay tidy.
        ((snapped.clamp(min, max)) * 10_000.0).round() / 10_000.0
    }

    pub fn set(self, c: &mut CrtConfig, v: f32) {
        *self.slot(c) = self.quantize(v);
    }
}

/// One-click looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    GreenMono,
    AmberTerminal,
    PaperWhite,
    ColorTv,
    Crisp,
    HeavyRetro,
    // Named monitors.
    AppleMonitorII,
    AppleMonitorIII,
    Commodore1702,
    CommodorePet,
    DecVt100,
    DecVt220,
    Ibm5151,
    Ibm5154,
    Commodore1084,
    Ibm5153,
    SonyTrinitron,
}

impl Preset {
    /// The generic looks; they keep the tube hardware and text mode.
    pub const ALL: [Preset; 6] = [
        Preset::GreenMono,
        Preset::AmberTerminal,
        Preset::PaperWhite,
        Preset::ColorTv,
        Preset::Crisp,
        Preset::HeavyRetro,
    ];

    /// Looks of real monitors. These also set the tube's shape, the text
    /// mode of the machine they came with and, on color tubes, the mask type
    /// and composite signal.
    pub const MONITORS: [Preset; 11] = [
        Preset::AppleMonitorII,
        Preset::AppleMonitorIII,
        Preset::Commodore1702,
        Preset::CommodorePet,
        Preset::DecVt100,
        Preset::DecVt220,
        Preset::Ibm5151,
        Preset::Ibm5153,
        Preset::Ibm5154,
        Preset::Commodore1084,
        Preset::SonyTrinitron,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Preset::GreenMono => "Green monochrome",
            Preset::AmberTerminal => "Amber terminal",
            Preset::PaperWhite => "Paper white",
            Preset::ColorTv => "Color TV",
            Preset::Crisp => "Crisp",
            Preset::HeavyRetro => "Heavy retro",
            Preset::AppleMonitorII => "Apple Monitor II",
            Preset::AppleMonitorIII => "Apple Monitor III",
            Preset::Commodore1702 => "Commodore 1702",
            Preset::CommodorePet => "Commodore PET 2001",
            Preset::DecVt100 => "DEC VT100",
            Preset::DecVt220 => "DEC VT220 (amber)",
            Preset::Ibm5154 => "IBM 5154",
            Preset::Commodore1084 => "Commodore 1084",
            Preset::Ibm5151 => "IBM 5151",
            Preset::Ibm5153 => "IBM 5153",
            Preset::SonyTrinitron => "Sony Trinitron",
        }
    }

    /// The preset's look, keeping the user's non-visual switches.
    pub fn apply(self, base: &CrtConfig) -> CrtConfig {
        let mut c = CrtConfig {
            enabled: true,
            custom_hue: base.custom_hue,
            custom_saturation: base.custom_saturation,
            ..keep_switches(CrtConfig::default(), base)
        };
        match self {
            Preset::GreenMono => {}
            Preset::AmberTerminal => {
                c.phosphor = Phosphor::Amber;
                c.persistence = 0.10;
                c.bloom = 0.65;
            }
            Preset::PaperWhite => {
                c.phosphor = Phosphor::White;
                c.scanlines = 0.30;
                c.bloom = 0.40;
                c.persistence = 0.01;
                c.mask = 0.10;
            }
            Preset::ColorTv => {
                c.phosphor = Phosphor::Color;
                c.curvature = 0.06;
                c.mask = 0.35;
                c.chromatic = 1.8;
                c.bloom = 0.45;
                c.vignette = 0.45;
                c.smear = 0.25;
                c.ghosting = 0.15;
            }
            Preset::Crisp => {
                c.curvature = 0.0;
                c.scanlines = 0.15;
                c.mask = 0.0;
                c.bloom = 0.25;
                c.persistence = 0.0;
                c.chromatic = 0.0;
                c.vignette = 0.15;
                c.flicker = 0.0;
                c.noise = 0.0;
                c.hum_bar = 0.0;
                c.glass = 0.0;
                c.brightness = 1.1;
            }
            Preset::HeavyRetro => {
                c.curvature = 0.09;
                c.scanlines = 0.7;
                c.mask = 0.35;
                c.bloom = 0.9;
                c.persistence = 0.15;
                c.chromatic = 2.4;
                c.vignette = 0.6;
                c.flicker = 0.05;
                c.noise = 0.07;
                c.hum_bar = 0.10;
                c.glass = 0.08;
                c.ghosting = 0.3;
                c.smear = 0.35;
                c.dust = 0.4;
            }
            // 12" green screen on a composite cable: a little soft.
            Preset::AppleMonitorII => {
                c.phosphor = Phosphor::Mint;
                c.text_mode = TextMode::Apple2;
                c.tube_shape = TubeShape::Spherical;
                c.curvature = 0.045;
                c.scanlines = 0.65;
                c.bloom = 0.6;
                c.persistence = 0.08;
                c.chromatic = 1.6;
                c.smear = 0.3;
                c.noise = 0.03;
            }
            // Known for a phosphor so slow that moving text left trails.
            Preset::AppleMonitorIII => {
                c.phosphor = Phosphor::Mint;
                c.text_mode = TextMode::Apple2;
                c.tube_shape = TubeShape::Spherical;
                c.curvature = 0.05;
                c.scanlines = 0.5;
                c.bloom = 0.75;
                c.persistence = 0.25;
                c.chromatic = 2.2;
                c.vignette = 0.45;
                c.flicker = 0.01;
                c.smear = 0.45;
                c.glass = 0.02;
                c.brightness = 1.05;
            }
            // Coarse slot mask, fed through the front composite jack.
            Preset::Commodore1702 => {
                c.phosphor = Phosphor::Color;
                c.text_mode = TextMode::C64;
                c.tube_shape = TubeShape::Spherical;
                c.mask_type = MaskType::Slot;
                c.composite = true;
                c.curvature = 0.055;
                c.scanlines = 0.6;
                c.mask = 0.4;
                c.bloom = 0.5;
                c.persistence = 0.04;
                c.chromatic = 1.6;
                c.smear = 0.2;
                c.brightness = 1.3;
            }
            // The first PET's small built-in blue-white screen.
            Preset::CommodorePet => {
                c.phosphor = Phosphor::BlueWhite;
                c.text_mode = TextMode::Pet;
                c.tube_shape = TubeShape::Spherical;
                c.curvature = 0.07;
                c.scanlines = 0.6;
                c.bloom = 0.7;
                c.persistence = 0.01;
                c.chromatic = 1.8;
                c.vignette = 0.45;
                c.flicker = 0.03;
                c.smear = 0.1;
            }
            // White P4 phosphor: at most 7% of its light is left after 33 ms.
            Preset::DecVt100 => {
                c.phosphor = Phosphor::White;
                c.text_mode = TextMode::Dec;
                c.tube_shape = TubeShape::Spherical;
                c.curvature = 0.05;
                c.scanlines = 0.5;
                c.bloom = 0.5;
                c.persistence = 0.01;
                c.chromatic = 1.4;
                c.smear = 0.1;
                c.noise = 0.02;
                c.hum_bar = 0.03;
            }
            // The VR201 monitor with the amber tube: sharper and flatter.
            Preset::DecVt220 => {
                c.phosphor = Phosphor::Amber;
                c.text_mode = TextMode::Dec;
                c.tube_shape = TubeShape::Spherical;
                c.curvature = 0.025;
                c.scanlines = 0.35;
                c.bloom = 0.45;
                c.persistence = 0.08;
                c.chromatic = 0.8;
                c.vignette = 0.25;
                c.flicker = 0.015;
                c.noise = 0.015;
                c.hum_bar = 0.02;
                c.glass = 0.03;
            }
            // Long-persistence P39 phosphor hides the 50 Hz refresh; direct
            // digital drive keeps text sharp.
            Preset::Ibm5151 => {
                c.phosphor = Phosphor::Green;
                c.text_mode = TextMode::Ega;
                c.tube_shape = TubeShape::Spherical;
                c.curvature = 0.035;
                c.scanlines = 0.3;
                c.bloom = 0.4;
                c.persistence = 0.2;
                c.chromatic = 0.6;
                c.vignette = 0.25;
                c.flicker = 0.005;
                c.noise = 0.01;
                c.hum_bar = 0.02;
                c.glass = 0.02;
            }
            // CGA's digital RGB on a fine shadow mask: no composite artifacts.
            Preset::Ibm5154 => {
                c = Preset::Ibm5153.apply(base);
                c.text_mode = TextMode::Ega;
                c.scanlines = 0.35;
                c.chromatic = 0.6;
                c.bloom = 0.3;
                c.mask = 0.25;
            }
            Preset::Commodore1084 => {
                c = Preset::Commodore1702.apply(base);
                c.composite = false;
                c.text_mode = TextMode::C64;
                c.scanlines = 0.45;
                c.mask = 0.35;
                c.chromatic = 0.8;
                c.curvature = 0.04;
            }
            Preset::Ibm5153 => {
                c.phosphor = Phosphor::Color;
                c.text_mode = TextMode::Cga;
                c.tube_shape = TubeShape::Spherical;
                c.mask_type = MaskType::Shadow;
                c.composite = false;
                c.curvature = 0.045;
                c.scanlines = 0.55;
                c.mask = 0.3;
                c.bloom = 0.4;
                c.persistence = 0.03;
                c.chromatic = 1.0;
                c.vignette = 0.3;
                c.noise = 0.015;
                c.hum_bar = 0.02;
                c.brightness = 1.25;
            }
            // Aperture grille on glass that's flat from top to bottom.
            Preset::SonyTrinitron => {
                c.phosphor = Phosphor::Color;
                c.text_mode = TextMode::Vga;
                c.tube_shape = TubeShape::Cylindrical;
                c.mask_type = MaskType::Grille;
                c.composite = false;
                c.curvature = 0.02;
                c.scanlines = 0.4;
                c.mask = 0.3;
                c.bloom = 0.35;
                c.persistence = 0.02;
                c.chromatic = 0.4;
                c.vignette = 0.15;
                c.flicker = 0.01;
                c.noise = 0.01;
                c.hum_bar = 0.0;
                c.glass = 0.06;
                c.brightness = 1.35;
            }
        }
        c.phosphor = if self == Preset::Crisp {
            base.phosphor
        } else {
            c.phosphor
        };
        c
    }

    /// Whether `c` currently looks exactly like this preset, on the same
    /// tube hardware and text mode if the preset sets them.
    pub fn matches(self, c: &CrtConfig) -> bool {
        let want = self.apply(c);
        same_look(&want, c)
            && want.mask_type == c.mask_type
            && want.tube_shape == c.tube_shape
            && want.composite == c.composite
            && want.text_mode == c.text_mode
    }
}

/// Everything retroTerm writes back to the config file.
#[derive(Clone, Debug, PartialEq)]
pub struct Persisted {
    pub crt: CrtConfig,
    pub sound: SoundConfig,
    pub screensaver: ScreensaverConfig,
    pub looks: Vec<Look>,
    pub font_size: f32,
    /// Text area in cells; `None` leaves the saved size alone.
    pub window: Option<(u16, u16)>,
}

impl Persisted {
    pub fn from_config(c: &Config) -> Self {
        Persisted {
            crt: c.crt.clone(),
            sound: c.sound.clone(),
            screensaver: c.screensaver.clone(),
            looks: c.looks.clone(),
            font_size: c.font.size,
            window: Some((c.window.columns, c.window.rows)),
        }
    }
}

/// Config keys of the CRT look's numeric settings.
fn look_numbers(crt: &CrtConfig) -> [(&'static str, f32); 22] {
    [
        ("curvature", crt.curvature),
        ("scanlines", crt.scanlines),
        ("mask", crt.mask),
        ("bloom", crt.bloom),
        ("persistence", crt.persistence),
        ("chromatic", crt.chromatic),
        ("vignette", crt.vignette),
        ("flicker", crt.flicker),
        ("noise", crt.noise),
        ("hum_bar", crt.hum_bar),
        ("glass", crt.glass),
        ("brightness", crt.brightness),
        ("custom_hue", crt.custom_hue),
        ("custom_saturation", crt.custom_saturation),
        ("burn_in", crt.burn_in),
        ("ghosting", crt.ghosting),
        ("smear", crt.smear),
        ("dust", crt.dust),
        ("room_light", crt.room_light),
        ("tilt", crt.tilt),
        ("pincushion", crt.pincushion),
        ("trapezoid", crt.trapezoid),
    ]
}

/// Numbers saved in the config but not in looks: the room and the set.
const NOT_IN_LOOKS: [&str; 5] = ["burn_in", "room_light", "tilt", "pincushion", "trapezoid"];

fn num(v: f32) -> toml_edit::Value {
    toml_edit::Value::from(((v as f64) * 10_000.0).round() / 10_000.0)
}

/// Rewrite config text with the current settings, keeping comments and
/// every other setting the user wrote. With `base` (what this process last
/// loaded or saved), only settings that differ from it are written, so a
/// second window doesn't clobber changes it never made.
pub fn update_config_text(
    existing: &str,
    p: &Persisted,
    base: Option<&Persisted>,
) -> Result<String> {
    use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, Value};
    let mut doc: DocumentMut = existing.parse().context("config is not valid TOML")?;

    /// Set `table.key`, leaving lines whose value is unchanged untouched and
    /// keeping any comment on lines that do change.
    fn put(table: &mut Item, key: &str, new: Value) {
        let same = |old: &Value| match (old, &new) {
            (Value::Float(a), Value::Float(b)) => (a.value() - b.value()).abs() < 1e-6,
            (Value::Integer(a), Value::Float(b)) => (*a.value() as f64 - b.value()).abs() < 1e-6,
            (Value::Integer(a), Value::Integer(b)) => a.value() == b.value(),
            (Value::Boolean(a), Value::Boolean(b)) => a.value() == b.value(),
            (Value::String(a), Value::String(b)) => a.value() == b.value(),
            _ => false,
        };
        match table.get_mut(key).and_then(|i| i.as_value_mut()) {
            Some(old) if same(old) => {}
            Some(old) => {
                let decor = old.decor().clone();
                *old = new;
                *old.decor_mut() = decor;
            }
            None => table[key] = Item::Value(new),
        }
    }

    for name in ["font", "crt", "sound", "screensaver"] {
        if !doc.contains_table(name) {
            doc[name] = Item::Table(Table::new());
        }
    }
    if base.is_none_or(|b| b.font_size != p.font_size) {
        put(&mut doc["font"], "size", num(p.font_size));
    }
    if let Some((columns, rows)) = p.window
        && base.is_none_or(|b| b.window != p.window)
    {
        if !doc.contains_table("window") {
            doc["window"] = Item::Table(Table::new());
        }
        put(&mut doc["window"], "columns", Value::from(columns as i64));
        put(&mut doc["window"], "rows", Value::from(rows as i64));
    }

    // Write `key` only if it changed since `base`.
    fn put_if<T: PartialEq>(table: &mut Item, key: &str, now: T, then: Option<T>, v: Value) {
        if then.is_none_or(|t| t != now) {
            put(table, key, v);
        }
    }

    let (s, bs) = (&p.sound, base.map(|b| &b.sound));
    let t = &mut doc["sound"];
    put_if(
        t,
        "enabled",
        s.enabled,
        bs.map(|b| b.enabled),
        Value::from(s.enabled),
    );
    put_if(t, "volume", s.volume, bs.map(|b| b.volume), num(s.volume));
    put_if(
        t,
        "key_clicks",
        s.key_clicks,
        bs.map(|b| b.key_clicks),
        Value::from(s.key_clicks),
    );
    put_if(t, "hum", s.hum, bs.map(|b| b.hum), Value::from(s.hum));

    let (s, bs) = (&p.screensaver, base.map(|b| &b.screensaver));
    let t = &mut doc["screensaver"];
    put_if(
        t,
        "kind",
        s.kind,
        bs.map(|b| b.kind),
        Value::from(s.kind.name()),
    );
    put_if(
        t,
        "minutes",
        s.minutes,
        bs.map(|b| b.minutes),
        Value::from(s.minutes as i64),
    );

    let (crt, bc) = (&p.crt, base.map(|b| &b.crt));
    let t = &mut doc["crt"];
    put_if(
        t,
        "phosphor",
        crt.phosphor,
        bc.map(|b| b.phosphor),
        Value::from(crt.phosphor.name()),
    );
    put_if(
        t,
        "enabled",
        crt.enabled,
        bc.map(|b| b.enabled),
        Value::from(crt.enabled),
    );
    put_if(
        t,
        "animate",
        crt.animate,
        bc.map(|b| b.animate),
        Value::from(crt.animate),
    );
    put_if(
        t,
        "power_on",
        crt.power_on,
        bc.map(|b| b.power_on),
        Value::from(crt.power_on),
    );
    put_if(
        t,
        "mask_type",
        crt.mask_type,
        bc.map(|b| b.mask_type),
        Value::from(crt.mask_type.name()),
    );
    put_if(
        t,
        "tube_shape",
        crt.tube_shape,
        bc.map(|b| b.tube_shape),
        Value::from(crt.tube_shape.name()),
    );
    put_if(
        t,
        "beam_sim",
        crt.beam_sim,
        bc.map(|b| b.beam_sim),
        Value::from(crt.beam_sim),
    );
    for (key, now, then) in [
        ("composite", crt.composite, bc.map(|b| b.composite)),
        ("warm_up", crt.warm_up, bc.map(|b| b.warm_up)),
        ("mode_switch", crt.mode_switch, bc.map(|b| b.mode_switch)),
        ("cursor_glow", crt.cursor_glow, bc.map(|b| b.cursor_glow)),
        ("webcam", crt.webcam, bc.map(|b| b.webcam)),
    ] {
        put_if(t, key, now, then, Value::from(now));
    }
    put_if(
        t,
        "text_mode",
        crt.text_mode,
        bc.map(|b| b.text_mode),
        Value::from(crt.text_mode.name()),
    );
    for (key, now, then) in [
        (
            "scanline_period",
            crt.scanline_period,
            bc.map(|b| b.scanline_period),
        ),
        (
            "tube_curvature",
            crt.tube_curvature,
            bc.map(|b| b.tube_curvature),
        ),
        ("bloom_spread", crt.bloom_spread, bc.map(|b| b.bloom_spread)),
    ] {
        put_if(t, key, now, then, num(now));
    }
    let then = bc.map(look_numbers);
    for (i, (key, v)) in look_numbers(crt).into_iter().enumerate() {
        put_if(t, key, v, then.map(|n| n[i].1), num(v));
    }

    // Saved looks: rewritten wholesale, since they're only edited here.
    if base.is_some_and(|b| b.looks == p.looks) {
        // Unchanged here: keep whatever the file has.
    } else if p.looks.is_empty() {
        doc.remove("look");
    } else {
        let mut arr = ArrayOfTables::new();
        for look in &p.looks {
            let mut t = Table::new();
            t["name"] = toml_edit::value(look.name.as_str());
            t["phosphor"] = toml_edit::value(look.crt.phosphor.name());
            for (key, v) in look_numbers(&look.crt) {
                if !NOT_IN_LOOKS.contains(&key) {
                    t[key] = Item::Value(num(v));
                }
            }
            arr.push(t);
        }
        doc["look"] = Item::ArrayOfTables(arr);
    }
    Ok(doc.to_string())
}

/// Exchange only visual settings. Never import shell, device or startup preferences.
pub fn export_preset(p: &Persisted) -> Result<String> {
    let mut doc = update_config_text("", p, None)?.parse::<toml_edit::DocumentMut>()?;
    let mut crt = doc.remove("crt").context("missing CRT settings")?;
    let table = crt.as_table_mut().context("invalid CRT settings")?;
    for name in [
        "webcam",
        "animate",
        "power_on",
        "warm_up",
        "mode_switch",
        "cursor_glow",
        "beam_sim",
        "burn_in",
        "enabled",
    ] {
        table.remove(name);
    }
    let mut out = toml_edit::DocumentMut::new();
    out["crt"] = crt;
    Ok(out.to_string())
}

pub fn import_preset(text: &str, base: &CrtConfig) -> Result<CrtConfig> {
    anyhow::ensure!(text.len() <= 16384, "preset too large");
    let doc = text.parse::<toml_edit::DocumentMut>()?;
    anyhow::ensure!(
        doc.get("crt").and_then(|t| t.get("phosphor")).is_some(),
        "expected [crt] with phosphor"
    );
    let c = Config::parse(text)?.crt;
    for param in Param::ALL
        .into_iter()
        .chain(Param::MONITOR)
        .chain([Param::RoomLight, Param::Saturation])
    {
        let (name, min, max, _) = param.spec();
        anyhow::ensure!((min..=max).contains(&param.get(&c)), "invalid {name}");
    }
    anyhow::ensure!(
        (0.0..=360.0).contains(&c.custom_hue)
            && (0.0..=100.0).contains(&c.scanline_period)
            && (0.0..=1.0).contains(&c.tube_curvature)
            && (0.0..=100.0).contains(&c.bloom_spread),
        "invalid tube settings"
    );
    Ok(CrtConfig {
        enabled: true,
        webcam: base.webcam,
        animate: base.animate,
        power_on: base.power_on,
        warm_up: base.warm_up,
        mode_switch: base.mode_switch,
        cursor_glow: base.cursor_glow,
        beam_sim: base.beam_sim,
        burn_in: base.burn_in,
        ..c
    })
}

/// Save `p` to `path`, creating it if needed. See `update_config_text` for
/// `base`.
pub fn save(path: &Path, p: &Persisted, base: Option<&Persisted>) -> Result<()> {
    let target = if path.is_symlink() {
        path.canonicalize()?
    } else {
        path.to_owned()
    };
    let path = target.as_path();
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    // Lock a stable sibling: replacing the config changes its inode.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(sibling(path, ".lock"))?;
    lock.try_lock()
        .context("another window is saving settings")?;
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => {
            Config::parse(&t)?;
            t
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let text = update_config_text(&existing, p, base)?;
    Config::parse(&text)?;
    if !existing.is_empty() && existing != text {
        atomic_write(&sibling(path, ".bak"), &existing)?;
    }
    atomic_write(path, &text).with_context(|| format!("writing {}", path.display()))
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

pub fn atomic_write(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    if let Ok(meta) = path.metadata() {
        tmp.as_file().set_permissions(meta.permissions())?;
    }
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

impl Config {
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("retroterm").join("config.toml"))
    }

    /// Load from `path` (must exist) or the default location (optional).
    pub fn load(path: Option<&Path>) -> Result<Config> {
        let (path, required) = match path {
            Some(p) => (Some(p.to_path_buf()), true),
            None => (Self::default_path(), false),
        };
        let Some(path) = path else {
            return Ok(Config::default());
        };
        if !path.exists() {
            if required {
                anyhow::bail!("config file {} does not exist", path.display());
            }
            return Ok(Config::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config> {
        let mut cfg: Self = toml::from_str(text)?;
        cfg.bindings = cfg
            .bindings
            .into_iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v))
            .collect();
        for v in cfg.bindings.values() {
            anyhow::ensure!(crate::commands::action(v).is_some(), "unknown command: {v}");
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_save_preserves_backup_and_invalid_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let snapshot = Persisted::from_config(&Config::default());
        std::fs::write(&path, "# previous").unwrap();
        save(&path, &snapshot, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(sibling(&path, ".bak")).unwrap(),
            "# previous"
        );
        Config::load(Some(&path)).unwrap();
        std::fs::write(&path, "[broken").unwrap();
        assert!(save(&path, &snapshot, None).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "[broken");
    }

    #[test]
    fn locked_save_keeps_the_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "# original").unwrap();
        let lock = std::fs::File::create(sibling(&path, ".lock")).unwrap();
        lock.lock().unwrap();
        let snapshot = Persisted::from_config(&Config::default());
        assert!(save(&path, &snapshot, None).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# original");
        drop(lock);
        save(&path, &snapshot, None).unwrap();
    }

    #[test]
    fn empty_config_is_default() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.crt.phosphor, Phosphor::Green);
        assert_eq!(c.scrollback.0, 10_000);
        assert_eq!(c.window.columns, 100);
        assert!(c.sound.enabled && !c.sound.key_clicks);
    }

    #[test]
    fn partial_config_overrides() {
        let c = Config::parse(
            "scrollback = 500\n[crt]\nphosphor = \"amber\"\ncurvature = 0.0\n[font]\nsize = 16\n",
        )
        .unwrap();
        assert_eq!(c.scrollback.0, 500);
        assert_eq!(c.crt.phosphor, Phosphor::Amber);
        assert_eq!(c.crt.curvature, 0.0);
        assert_eq!(c.crt.scanlines, CrtConfig::default().scanlines);
        assert_eq!(c.font.size, 16.0);
    }

    #[test]
    fn bad_phosphor_is_error() {
        assert!(Config::parse("[crt]\nphosphor = \"purple\"\n").is_err());
    }

    #[test]
    fn param_quantize_clamps_and_snaps() {
        assert_eq!(Param::Scanlines.quantize(0.4312), 0.45);
        assert_eq!(Param::Scanlines.quantize(5.0), 1.0);
        assert_eq!(Param::Brightness.quantize(0.0), 0.6);
        let mut c = CrtConfig::default();
        Param::Glow.set(&mut c, 0.73);
        assert_eq!(c.bloom, 0.75);
    }

    #[test]
    fn presets_apply_and_match() {
        let base = CrtConfig {
            animate: false,
            ..CrtConfig::default()
        };
        for p in Preset::ALL {
            let c = p.apply(&base);
            assert!(p.matches(&c), "{p:?}");
            assert!(!c.animate, "preset must keep the animate switch");
        }
        assert!(Preset::GreenMono.matches(&CrtConfig::default()));
        assert_eq!(Preset::AmberTerminal.apply(&base).phosphor, Phosphor::Amber);
        // Every preset value is reachable by the sliders.
        for p in Preset::ALL {
            let c = p.apply(&base);
            for k in Param::ALL {
                assert_eq!(k.quantize(k.get(&c)), k.get(&c), "{p:?} {k:?}");
            }
        }
    }

    #[test]
    fn clipboard_presets_are_visual_only() {
        let mut p = Persisted::from_config(&Config::default());
        p.crt = Preset::Ibm5154.apply(&p.crt);
        p.crt.webcam = true;
        let text = export_preset(&p).unwrap();
        assert!(!text.contains("webcam"));
        let restored = import_preset(&text, &CrtConfig::default()).unwrap();
        assert!(!restored.webcam);
        assert!(Preset::Ibm5154.matches(&restored));
        assert!(import_preset("garbage", &restored).is_err());
        for preset in Preset::ALL.into_iter().chain(Preset::MONITORS) {
            p.crt = preset.apply(&CrtConfig::default());
            let restored =
                import_preset(&export_preset(&p).unwrap(), &CrtConfig::default()).unwrap();
            assert!(preset.matches(&restored));
        }
    }

    #[test]
    fn monitors_set_the_tube_and_keep_the_rest() {
        let base = CrtConfig {
            animate: false,
            custom_hue: 33.0,
            custom_saturation: 0.4,
            room_light: 0.3,
            tilt: 0.2,
            // Every monitor must replace what an earlier one left behind.
            tube_shape: TubeShape::Cylindrical,
            composite: true,
            ..CrtConfig::default()
        };
        for p in Preset::MONITORS {
            let c = p.apply(&base);
            let matching: Vec<Preset> = Preset::ALL
                .into_iter()
                .chain(Preset::MONITORS)
                .filter(|q| q.matches(&c))
                .collect();
            assert_eq!(matching, [p]);
            for k in Param::ALL {
                assert_eq!(k.quantize(k.get(&c)), k.get(&c), "{p:?} {k:?}");
            }
            assert_ne!(c.phosphor, Phosphor::Custom, "{p:?}");
            assert_ne!(c.text_mode, TextMode::Native, "{p:?}");
            let native = CrtConfig {
                text_mode: TextMode::Native,
                ..c.clone()
            };
            assert!(!p.matches(&native), "{p:?}");
            assert_eq!((c.animate, c.room_light, c.tilt), (false, 0.3, 0.2));
            assert_eq!((c.custom_hue, c.custom_saturation), (33.0, 0.4));
            let flat = p == Preset::SonyTrinitron;
            assert_eq!(c.tube_shape == TubeShape::Cylindrical, flat, "{p:?}");
        }
        let mut c = Preset::Commodore1702.apply(&base);
        assert_eq!((c.mask_type, c.composite), (MaskType::Slot, true));
        c.mask_type = MaskType::Shadow;
        assert!(!Preset::Commodore1702.matches(&c));
        let mut c = Preset::SonyTrinitron.apply(&base);
        assert!(!c.composite);
        c.tube_shape = TubeShape::Spherical;
        assert!(!Preset::SonyTrinitron.matches(&c));
    }

    #[test]
    fn phosphor_and_text_mode_names_round_trip() {
        let c = Config::parse("[crt]\nphosphor = \"blue-white\"\n").unwrap();
        assert_eq!(c.crt.phosphor, Phosphor::BlueWhite);
        let text = update_config_text("", &Persisted::from_config(&c), None).unwrap();
        assert_eq!(Config::parse(&text).unwrap().crt, c.crt);
        for p in Phosphor::ALL {
            assert_eq!(Phosphor::from_name(p.name()), Some(p));
            let c = Config::parse(&format!("[crt]\nphosphor = \"{}\"\n", p.name())).unwrap();
            assert_eq!(c.crt.phosphor, p);
        }
        for m in TextMode::ALL {
            let c = Config::parse(&format!("[crt]\ntext_mode = \"{}\"\n", m.name())).unwrap();
            assert_eq!(c.crt.text_mode, m);
        }
    }

    #[test]
    fn save_keeps_comments_and_other_keys() {
        let before = "# my config\nscrollback = 500\n\n[shell]\nprogram = \"/bin/zsh\"\n\n[crt]\nscanlines = 0.9   # I like lines\nphosphor = \"green\"\n";
        let crt = CrtConfig {
            scanlines: 0.3,
            phosphor: Phosphor::Amber,
            ..CrtConfig::default()
        };
        let snd = SoundConfig {
            volume: 0.25,
            key_clicks: true,
            hum: true,
            ..SoundConfig::default()
        };
        let saved = Persisted {
            crt: crt.clone(),
            sound: snd.clone(),
            screensaver: ScreensaverConfig {
                kind: SaverKind::Rain,
                minutes: 5,
            },
            looks: Vec::new(),
            font_size: 24.0,
            window: Some((120, 40)),
        };
        let after = update_config_text(before, &saved, None).unwrap();
        assert!(after.contains("# my config"));
        assert!(after.contains("# I like lines"));
        assert!(after.contains("program = \"/bin/zsh\""));
        let parsed = Config::parse(&after).unwrap();
        assert_eq!(parsed.scrollback.0, 500);
        assert_eq!(parsed.crt.scanlines, 0.3);
        assert_eq!(parsed.crt.phosphor, Phosphor::Amber);
        assert_eq!(parsed.font.size, 24.0);
        assert_eq!((parsed.window.columns, parsed.window.rows), (120, 40));
        assert_eq!(parsed.sound, snd);
        assert_eq!(parsed.screensaver, saved.screensaver);
        assert!(!after.contains("[[look]]"));
        // An unchanged integer value is left exactly as written.
        let small = Persisted {
            font_size: 22.0,
            window: None,
            ..saved.clone()
        };
        let kept = update_config_text("[font]\nsize = 22 # keep me\n", &small, None).unwrap();
        assert!(kept.contains("size = 22 # keep me"), "{kept}");
        // Saving into an empty file works too.
        let fresh = Config::parse(&update_config_text("", &saved, None).unwrap()).unwrap();
        assert_eq!(fresh.crt.bloom, crt.bloom);
    }

    #[test]
    fn tube_settings_parse_and_round_trip() {
        let c = Config::parse(
            "[crt]\nmask_type = \"shadow\"\ntube_shape = \"cylindrical\"\nbeam_sim = true\n",
        )
        .unwrap();
        assert_eq!(c.crt.mask_type, MaskType::Shadow);
        assert_eq!(c.crt.tube_shape, TubeShape::Cylindrical);
        assert!(c.crt.beam_sim);
        let defaults = Config::parse("").unwrap();
        assert_eq!(defaults.crt.mask_type, MaskType::Grille);
        assert_eq!(defaults.crt.tube_shape, TubeShape::Spherical);
        assert!(!defaults.crt.beam_sim);
        let text = update_config_text("", &Persisted::from_config(&c), None).unwrap();
        assert_eq!(Config::parse(&text).unwrap().crt, c.crt);
        // Presets and looks keep the tube hardware.
        let after = Preset::HeavyRetro.apply(&c.crt);
        assert_eq!(
            (after.mask_type, after.tube_shape, after.beam_sim),
            (MaskType::Shadow, TubeShape::Cylindrical, true)
        );
    }

    #[test]
    fn save_with_base_writes_only_changes() {
        // Another window set scanlines to 0.9 after this one started; this
        // window only changed burn-in, so scanlines must survive.
        let base = Persisted::from_config(&Config::default());
        let mine = Persisted {
            crt: CrtConfig {
                burn_in: 0.7,
                ..base.crt.clone()
            },
            ..base.clone()
        };
        let file = "[crt]\nscanlines = 0.9\n";
        let out = update_config_text(file, &mine, Some(&base)).unwrap();
        let parsed = Config::parse(&out).unwrap();
        assert_eq!(parsed.crt.scanlines, 0.9);
        assert_eq!(parsed.crt.burn_in, 0.7);
        assert!(!out.contains("[sound]\nenabled"), "{out}");
    }

    #[test]
    fn looks_round_trip_and_match() {
        let base = CrtConfig::default();
        let mine = CrtConfig {
            phosphor: Phosphor::Custom,
            custom_hue: 300.0,
            scanlines: 0.8,
            ..base.clone()
        };
        let looks = vec![Look {
            name: "My look 1".into(),
            crt: mine.clone(),
        }];
        let saved = Persisted {
            looks: looks.clone(),
            ..Persisted::from_config(&Config::default())
        };
        let text = update_config_text("", &saved, None).unwrap();
        let parsed = Config::parse(&text).unwrap();
        assert_eq!(parsed.looks.len(), 1);
        assert_eq!(parsed.looks[0].name, "My look 1");
        let look = &parsed.looks[0];
        let applied = look.apply(&base);
        assert!(look.matches(&applied));
        assert_eq!(applied.custom_hue, 300.0);
        assert!(!look.matches(&base));
        // A different custom hue is a different look.
        let other = CrtConfig {
            custom_hue: 120.0,
            ..applied.clone()
        };
        assert!(!look.matches(&other));
        // Removing every look removes the tables.
        let cleared = Persisted {
            looks: Vec::new(),
            ..saved
        };
        assert!(
            !update_config_text(&text, &cleared, None)
                .unwrap()
                .contains("look")
        );
    }

    #[test]
    fn custom_phosphor_and_hsv() {
        assert_eq!(hsv(0.0, 1.0, 1.0), [1.0, 0.0, 0.0]);
        assert_eq!(hsv(120.0, 1.0, 1.0), [0.0, 1.0, 0.0]);
        assert_eq!(hsv(240.0, 0.0, 1.0), [1.0, 1.0, 1.0]);
        let c = CrtConfig {
            phosphor: Phosphor::Custom,
            custom_hue: 240.0,
            custom_saturation: 1.0,
            ..CrtConfig::default()
        };
        assert_eq!(c.tint(), [0.0, 0.0, 1.0]);
        let parsed = Config::parse("[crt]\nphosphor = \"custom\"\ncustom_hue = 30\n").unwrap();
        assert_eq!(parsed.crt.phosphor, Phosphor::Custom);
        assert_eq!(parsed.crt.custom_hue, 30.0);
        assert_eq!(Phosphor::from_name("custom"), Some(Phosphor::Custom));
        // Presets keep the custom color and burn-in.
        let tuned = CrtConfig {
            custom_hue: 33.0,
            burn_in: 0.5,
            ..c
        };
        let p = Preset::Crisp.apply(&tuned);
        assert_eq!((p.custom_hue, p.burn_in), (33.0, 0.5));
        assert!(Preset::Crisp.matches(&p));
    }

    #[test]
    fn example_config_parses_to_defaults() {
        let c = Config::parse(include_str!("../config.example.toml")).unwrap();
        assert_eq!(c.crt, CrtConfig::default());
        assert_eq!(c.sound, SoundConfig::default());
        assert_eq!(c.screensaver, ScreensaverConfig::default());
        assert!(c.looks.is_empty());
    }

    #[test]
    fn screensaver_parses() {
        let c = Config::parse("[screensaver]\nkind = \"bounce\"\nminutes = 3\n").unwrap();
        assert_eq!(c.screensaver.kind, SaverKind::Bounce);
        assert_eq!(c.screensaver.minutes, 3);
        assert_eq!(Config::default().screensaver.kind, SaverKind::Starfield);
        assert!(Config::parse("[screensaver]\nkind = \"toasters\"\n").is_err());
    }

    #[test]
    fn phosphor_cycle_returns() {
        let mut p = Phosphor::Green;
        for _ in 0..Phosphor::ALL.len() {
            p = p.next();
        }
        assert_eq!(p, Phosphor::Green);
    }
}
