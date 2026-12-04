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

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Config {
    pub font: FontConfig,
    pub window: WindowConfig,
    pub shell: ShellConfig,
    pub crt: CrtConfig,
    pub scrollback: Scrollback,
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
    Amber,
    White,
    Color,
}

impl Phosphor {
    pub fn rgb(self) -> [f32; 3] {
        match self {
            Phosphor::Green => [0.25, 1.0, 0.40],
            Phosphor::Amber => [1.0, 0.70, 0.10],
            Phosphor::White => [0.88, 0.93, 1.0],
            Phosphor::Color => [1.0, 1.0, 1.0],
        }
    }

    pub fn next(self) -> Self {
        match self {
            Phosphor::Green => Phosphor::Amber,
            Phosphor::Amber => Phosphor::White,
            Phosphor::White => Phosphor::Color,
            Phosphor::Color => Phosphor::Green,
        }
    }

    pub fn is_mono(self) -> bool {
        self != Phosphor::Color
    }

    /// Config-file / CLI name.
    pub fn name(self) -> &'static str {
        match self {
            Phosphor::Green => "green",
            Phosphor::Amber => "amber",
            Phosphor::White => "white",
            Phosphor::Color => "color",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Phosphor::Green => "Green",
            Phosphor::Amber => "Amber",
            Phosphor::White => "White",
            Phosphor::Color => "Color",
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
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
}

impl Param {
    pub const ALL: [Param; 12] = [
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
    ];

    /// (label, min, max, step)
    pub fn spec(self) -> (&'static str, f32, f32, f32) {
        match self {
            Param::Curvature => ("Curvature", 0.0, 0.15, 0.005),
            Param::Scanlines => ("Scanlines", 0.0, 1.0, 0.05),
            Param::Mask => ("Mask", 0.0, 0.6, 0.05),
            Param::Glow => ("Glow", 0.0, 1.5, 0.05),
            Param::Afterglow => ("Afterglow", 0.0, 0.3, 0.01),
            Param::Fringe => ("Color fringe", 0.0, 4.0, 0.2),
            Param::Vignette => ("Vignette", 0.0, 1.0, 0.05),
            Param::Flicker => ("Flicker", 0.0, 0.1, 0.005),
            Param::Noise => ("Noise", 0.0, 0.15, 0.005),
            Param::HumBar => ("Hum bar", 0.0, 0.2, 0.01),
            Param::Glass => ("Glass", 0.0, 0.2, 0.01),
            Param::Brightness => ("Brightness", 0.6, 1.8, 0.05),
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
}

impl Preset {
    pub const ALL: [Preset; 6] = [
        Preset::GreenMono,
        Preset::AmberTerminal,
        Preset::PaperWhite,
        Preset::ColorTv,
        Preset::Crisp,
        Preset::HeavyRetro,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Preset::GreenMono => "Green monochrome",
            Preset::AmberTerminal => "Amber terminal",
            Preset::PaperWhite => "Paper white",
            Preset::ColorTv => "Color TV",
            Preset::Crisp => "Crisp",
            Preset::HeavyRetro => "Heavy retro",
        }
    }

    /// The preset's look, keeping the user's non-visual switches.
    pub fn apply(self, base: &CrtConfig) -> CrtConfig {
        let d = CrtConfig::default();
        let mut c = CrtConfig {
            enabled: true,
            animate: base.animate,
            power_on: base.power_on,
            scanline_period: base.scanline_period,
            bloom_spread: base.bloom_spread,
            tube_curvature: base.tube_curvature,
            ..d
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
                c.persistence = 0.04;
                c.mask = 0.10;
            }
            Preset::ColorTv => {
                c.phosphor = Phosphor::Color;
                c.curvature = 0.06;
                c.mask = 0.35;
                c.chromatic = 1.8;
                c.bloom = 0.45;
                c.vignette = 0.45;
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
            }
        }
        c.phosphor = if self == Preset::Crisp {
            base.phosphor
        } else {
            c.phosphor
        };
        c
    }

    /// Whether `c` currently looks exactly like this preset.
    pub fn matches(self, c: &CrtConfig) -> bool {
        let p = self.apply(c);
        p.phosphor == c.phosphor
            && c.enabled
            && Param::ALL
                .iter()
                .all(|k| (k.get(&p) - k.get(c)).abs() < 1e-4)
    }
}

/// Rewrite config text with the current look, keeping comments and every
/// other setting the user wrote.
pub fn update_config_text(existing: &str, crt: &CrtConfig, font_size: f32) -> Result<String> {
    use toml_edit::{DocumentMut, Item, Table, Value};
    let mut doc: DocumentMut = existing.parse().context("config is not valid TOML")?;

    /// Set `table.key`, leaving lines whose value is unchanged untouched and
    /// keeping any comment on lines that do change.
    fn put(table: &mut Item, key: &str, new: Value) {
        let same = |old: &Value| match (old, &new) {
            (Value::Float(a), Value::Float(b)) => (a.value() - b.value()).abs() < 1e-6,
            (Value::Integer(a), Value::Float(b)) => (*a.value() as f64 - b.value()).abs() < 1e-6,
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
    let num = |v: f32| Value::from(((v as f64) * 10_000.0).round() / 10_000.0);

    for name in ["font", "crt"] {
        if !doc.contains_table(name) {
            doc[name] = Item::Table(Table::new());
        }
    }
    put(&mut doc["font"], "size", num(font_size));

    let t = &mut doc["crt"];
    put(t, "phosphor", Value::from(crt.phosphor.name()));
    put(t, "enabled", Value::from(crt.enabled));
    put(t, "animate", Value::from(crt.animate));
    put(t, "power_on", Value::from(crt.power_on));
    for (key, v) in [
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
    ] {
        put(t, key, num(v));
    }
    Ok(doc.to_string())
}

/// Save the current look to `path`, creating it if needed.
pub fn save(path: &Path, crt: &CrtConfig, font_size: f32) -> Result<()> {
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let text = update_config_text(&existing, crt, font_size)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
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
        Ok(toml::from_str(text)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_is_default() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.crt.phosphor, Phosphor::Green);
        assert_eq!(c.scrollback.0, 10_000);
        assert_eq!(c.window.columns, 100);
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
    fn save_keeps_comments_and_other_keys() {
        let before = "# my config\nscrollback = 500\n\n[shell]\nprogram = \"/bin/zsh\"\n\n[crt]\nscanlines = 0.9   # I like lines\nphosphor = \"green\"\n";
        let crt = CrtConfig {
            scanlines: 0.3,
            phosphor: Phosphor::Amber,
            ..CrtConfig::default()
        };
        let after = update_config_text(before, &crt, 24.0).unwrap();
        assert!(after.contains("# my config"));
        assert!(after.contains("# I like lines"));
        assert!(after.contains("program = \"/bin/zsh\""));
        let parsed = Config::parse(&after).unwrap();
        assert_eq!(parsed.scrollback.0, 500);
        assert_eq!(parsed.crt.scanlines, 0.3);
        assert_eq!(parsed.crt.phosphor, Phosphor::Amber);
        assert_eq!(parsed.font.size, 24.0);
        // An unchanged integer value is left exactly as written.
        let kept = update_config_text("[font]\nsize = 22 # keep me\n", &crt, 22.0).unwrap();
        assert!(kept.contains("size = 22 # keep me"), "{kept}");
        // Saving into an empty file works too.
        let fresh = Config::parse(&update_config_text("", &crt, 32.0).unwrap()).unwrap();
        assert_eq!(fresh.crt.bloom, crt.bloom);
    }

    #[test]
    fn phosphor_cycle_returns() {
        let mut p = Phosphor::Green;
        for _ in 0..4 {
            p = p.next();
        }
        assert_eq!(p, Phosphor::Green);
    }
}
