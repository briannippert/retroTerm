use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

/// Fonts tried, in order, when the config doesn't name one.
const DEFAULT_FONTS: &[&str] = &[
    "/usr/share/fonts/pc/Px_IBM_VGA8.ttf",
    "/usr/share/fonts/pc/Px_IBM_VGA9.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
];

/// Fallback fonts, tried in order, for characters the primary font lacks.
const DEFAULT_FALLBACKS: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/freefont/FreeMono.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansSymbols-Regular.ttf",
];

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
            .or_else(|| first_existing(DEFAULT_FONTS))
    }

    /// The configured fallback (if any) followed by the default chain.
    pub fn resolve_fallbacks(&self) -> Vec<PathBuf> {
        self.fallback
            .iter()
            .cloned()
            .chain(DEFAULT_FALLBACKS.iter().map(PathBuf::from))
            .filter(|p| p.exists())
            .collect()
    }
}

fn first_existing(list: &[&str]) -> Option<PathBuf> {
    list.iter().map(PathBuf::from).find(|p| p.exists())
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
    fn phosphor_cycle_returns() {
        let mut p = Phosphor::Green;
        for _ in 0..4 {
            p = p.next();
        }
        assert_eq!(p, Phosphor::Green);
    }
}
