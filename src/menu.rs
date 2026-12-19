//! Right-click menu: cascading text-mode panels drawn inside the CRT.
//!
//! Everything here is plain logic in "menu cells" and texture pixels, so it
//! can be unit-tested; `render::grid::draw_overlay` turns [`DrawCmd`]s into
//! GPU instances.

use std::time::{Duration, Instant};

use crate::input::{self, hk};

use crate::config::{
    CrtConfig, Look, MaskType, Param, Phosphor, Preset, SaverKind, ScreensaverConfig, SoundConfig,
    TextMode, TubeShape,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Palette,
    Profile(crate::config::Performance),
    Split,
    Unsplit,
    FocusPane,
    ColdStart,
    ExportLook,
    ImportLook,
    Copy,
    Paste,
    SelectAll,
    ClearScrollback,
    Phosphor(Phosphor),
    ToggleEffects,
    ToggleAnimate,
    TogglePowerOn,
    MaskType(MaskType),
    TubeShape(TubeShape),
    ToggleBeamSim,
    ToggleWarmUp,
    ToggleModeSwitch,
    ToggleCursorGlow,
    ToggleComposite,
    ToggleWebcam,
    TextMode(TextMode),
    ResetGeometry,
    ResetEffects,
    SetParam(Param, f32),
    Preset(Preset),
    FontLarger,
    FontSmaller,
    FontReset,
    ToggleFullscreen,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    SelectTab(usize),
    NewWindow,
    SaveSettings,
    /// Open the Settings panel, which stays open until it is closed.
    Settings,
    Help,
    CloseMenu,
    Quit,
    Find,
    OpenLink,
    CopyLink,
    ToggleSound,
    ToggleKeyClicks,
    ToggleHum,
    SetVolume(f32),
    TestSound,
    Degauss,
    /// Apply saved look N.
    Look(usize),
    SaveLook,
    RenameLook,
    DeleteLook,
    Saver(SaverKind),
    SaverMinutes(u32),
    SaverPreview,
    CheckUpdate,
    /// Install the available update (or open its page, if it has no
    /// package for this platform).
    InstallUpdate,
    RestartForUpdate,
}

/// Where the updater is, for its menu item.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    /// A newer release: its tag, and whether it has a package to install.
    Available(String, bool),
    Downloading,
    Installing,
    /// Installed; a restart runs the new version.
    Installed,
}

/// Idle times offered in the Screen saver menu, minutes.
pub const SAVER_MINUTES: [u32; 5] = [1, 5, 10, 30, 60];

/// The most looks the Presets menu keeps.
pub const MAX_LOOKS: usize = 9;

/// Volume steps offered in the Sound menu.
pub const VOLUMES: [(&str, f32); 3] = [("Quiet", 0.25), ("Medium", 0.5), ("Loud", 1.0)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelId {
    Root,
    Settings,
    Phosphor,
    Effects,
    Tube,
    Monitor,
    Signal,
    Room,
    TextMode,
    Presets,
    Monitors,
    View,
    Sound,
    Saver,
    Help,
    Toast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    Check(bool),
    Radio(bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Swatch {
    Solid([f32; 3]),
    Rainbow,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Action {
        label: String,
        hint: &'static str,
        action: Action,
        mark: Mark,
        enabled: bool,
        swatch: Option<Swatch>,
    },
    Submenu {
        label: &'static str,
        id: PanelId,
    },
    Slider {
        param: Param,
        value: f32,
    },
    Text(String),
    Separator,
}

impl Item {
    fn selectable(&self) -> bool {
        match self {
            Item::Action { enabled, .. } => *enabled,
            Item::Submenu { .. } | Item::Slider { .. } => true,
            Item::Text(_) | Item::Separator => false,
        }
    }

    fn label(&self) -> Option<&str> {
        match self {
            Item::Action { label, .. } => Some(label),
            Item::Submenu { label, .. } => Some(label),
            Item::Slider { param, .. } => Some(param.spec().0),
            _ => None,
        }
    }
}

/// Live state the menu reflects (checks, radios, slider values).
#[derive(Clone)]
pub struct MenuContext {
    pub fullscreen: bool,
    pub crt: CrtConfig,
    /// The menu was opened on a link: offer Open / Copy link.
    pub link: Option<String>,
    pub sound: SoundConfig,
    pub screensaver: ScreensaverConfig,
    pub looks: Vec<Look>,
    /// The display refreshes fast enough (100 Hz+) for beam simulation.
    pub fast_display: bool,
    pub update: UpdateStatus,
}

fn update_item(s: &UpdateStatus) -> Item {
    match s {
        UpdateStatus::Idle => action("Check for updates", "", Action::CheckUpdate),
        UpdateStatus::Checking => with_enabled(
            action("Checking for updates...", "", Action::CheckUpdate),
            false,
        ),
        UpdateStatus::Available(tag, true) => {
            action(&format!("Update to {tag}"), "", Action::InstallUpdate)
        }
        UpdateStatus::Available(tag, false) => {
            action(&format!("Download {tag}..."), "", Action::InstallUpdate)
        }
        UpdateStatus::Downloading => action("Cancel download", "", Action::InstallUpdate),
        UpdateStatus::Installing => {
            with_enabled(action("Updating...", "", Action::InstallUpdate), false)
        }
        UpdateStatus::Installed => action("Restart to update", "", Action::RestartForUpdate),
    }
}

fn action(label: &str, hint: &'static str, action: Action) -> Item {
    Item::Action {
        label: label.to_string(),
        hint,
        action,
        mark: Mark::None,
        enabled: true,
        swatch: None,
    }
}

fn marked(label: &str, hint: &'static str, act: Action, mark: Mark) -> Item {
    Item::Action {
        label: label.to_string(),
        hint,
        action: act,
        mark,
        enabled: true,
        swatch: None,
    }
}

fn with_enabled(item: Item, on: bool) -> Item {
    match item {
        Item::Action {
            label,
            hint,
            action,
            mark,
            swatch,
            ..
        } => Item::Action {
            label,
            hint,
            action,
            mark,
            enabled: on,
            swatch,
        },
        other => other,
    }
}

fn with_swatch(item: Item, s: Swatch) -> Item {
    match item {
        Item::Action {
            label,
            hint,
            action,
            mark,
            enabled,
            ..
        } => Item::Action {
            label,
            hint,
            action,
            mark,
            enabled,
            swatch: Some(s),
        },
        other => other,
    }
}

/// A line of the Help panel's key list.
fn keys(keys: &str, what: &str) -> Item {
    Item::Text(format!("{keys:<22}{what}"))
}

/// Title and items for a panel.
pub fn build(id: PanelId, ctx: &MenuContext) -> (String, Vec<Item>) {
    let crt = &ctx.crt;
    match id {
        PanelId::Root => (
            "retroTerm".into(),
            ctx.link
                .iter()
                .flat_map(|_| {
                    [
                        action("Open link", input::LINK_CLICK, Action::OpenLink),
                        action("Copy link address", "", Action::CopyLink),
                        Item::Separator,
                    ]
                })
                .chain([
                    Item::Submenu {
                        label: "Presets",
                        id: PanelId::Presets,
                    },
                    action("Settings...", "", Action::Settings),
                    Item::Separator,
                    update_item(&ctx.update),
                    action("Help", "", Action::Help),
                ])
                .collect(),
        ),
        PanelId::Settings => (
            "Settings".into(),
            vec![
                Item::Submenu {
                    label: "Phosphor",
                    id: PanelId::Phosphor,
                },
                Item::Submenu {
                    label: "Effects",
                    id: PanelId::Effects,
                },
                Item::Submenu {
                    label: "View",
                    id: PanelId::View,
                },
                Item::Submenu {
                    label: "Sound",
                    id: PanelId::Sound,
                },
                Item::Separator,
                action("Save settings", "", Action::SaveSettings),
                action("Close", "", Action::CloseMenu),
            ],
        ),
        PanelId::Phosphor => {
            let mut items: Vec<Item> = Phosphor::ALL
                .into_iter()
                .map(|p| {
                    let s = match p {
                        Phosphor::Color => Swatch::Rainbow,
                        Phosphor::Custom => Swatch::Solid(
                            CrtConfig {
                                phosphor: p,
                                ..crt.clone()
                            }
                            .tint(),
                        ),
                        _ => Swatch::Solid(p.rgb()),
                    };
                    with_swatch(
                        marked(
                            p.label(),
                            "",
                            Action::Phosphor(p),
                            Mark::Radio(crt.phosphor == p),
                        ),
                        s,
                    )
                })
                .collect();
            // Custom color sliders; moving one selects Custom.
            items.extend(Param::COLOR.iter().map(|&p| Item::Slider {
                param: p,
                value: p.get(crt),
            }));
            items.push(Item::Separator);
            items.push(marked(
                "CRT effects",
                hk!("E"),
                Action::ToggleEffects,
                Mark::Check(crt.enabled),
            ));
            ("Phosphor".into(), items)
        }
        PanelId::Effects => {
            // Signal sliders and dust have their own submenus.
            let mut items: Vec<Item> = Param::ALL
                .iter()
                .filter(|p| !Param::SIGNAL.contains(p) && **p != Param::Dust)
                .chain([&Param::BurnIn])
                .map(|&p| Item::Slider {
                    param: p,
                    value: p.get(crt),
                })
                .collect();
            items.push(Item::Separator);
            for (label, id) in [
                ("Tube", PanelId::Tube),
                ("Monitor controls", PanelId::Monitor),
                ("Signal", PanelId::Signal),
                ("Room & glass", PanelId::Room),
                ("Text mode", PanelId::TextMode),
            ] {
                items.push(Item::Submenu { label, id });
            }
            items.push(action("Degauss", hk!("D"), Action::Degauss));
            items.push(marked(
                "Animate flicker & noise",
                "",
                Action::ToggleAnimate,
                Mark::Check(crt.animate),
            ));
            items.push(marked(
                "Power on/off animation",
                "",
                Action::TogglePowerOn,
                Mark::Check(crt.power_on),
            ));
            items.push(marked(
                "Warm-up drift",
                "",
                Action::ToggleWarmUp,
                Mark::Check(crt.warm_up),
            ));
            items.push(marked(
                "Mode-switch clunk",
                "",
                Action::ToggleModeSwitch,
                Mark::Check(crt.mode_switch),
            ));
            items.push(marked(
                "Cursor glow",
                "",
                Action::ToggleCursorGlow,
                Mark::Check(crt.cursor_glow),
            ));
            items.push(action("Reset to defaults", "", Action::ResetEffects));
            ("Effects".into(), items)
        }
        PanelId::Tube => {
            // The mask only exists on color tubes.
            let color = !crt.phosphor.is_mono();
            let mut items: Vec<Item> = MaskType::ALL
                .iter()
                .map(|&m| {
                    with_enabled(
                        marked(
                            m.label(),
                            "",
                            Action::MaskType(m),
                            Mark::Radio(crt.mask_type == m),
                        ),
                        color,
                    )
                })
                .collect();
            items.push(Item::Separator);
            items.extend(TubeShape::ALL.iter().map(|&t| {
                marked(
                    t.label(),
                    "",
                    Action::TubeShape(t),
                    Mark::Radio(crt.tube_shape == t),
                )
            }));
            items.push(Item::Separator);
            items.push(with_enabled(
                marked(
                    "Beam simulation (120 Hz+)",
                    "",
                    Action::ToggleBeamSim,
                    Mark::Check(crt.beam_sim),
                ),
                ctx.fast_display,
            ));
            ("Tube".into(), items)
        }
        PanelId::Monitor => {
            let mut items: Vec<Item> = Param::MONITOR
                .iter()
                .map(|&p| Item::Slider {
                    param: p,
                    value: p.get(crt),
                })
                .collect();
            items.push(Item::Separator);
            items.push(action("Reset geometry", "", Action::ResetGeometry));
            ("Monitor controls".into(), items)
        }
        PanelId::Signal => {
            let mut items: Vec<Item> = Param::SIGNAL
                .iter()
                .map(|&p| Item::Slider {
                    param: p,
                    value: p.get(crt),
                })
                .collect();
            items.push(Item::Separator);
            items.push(with_enabled(
                marked(
                    "Composite color",
                    "",
                    Action::ToggleComposite,
                    Mark::Check(crt.composite),
                ),
                !crt.phosphor.is_mono(),
            ));
            ("Signal".into(), items)
        }
        PanelId::Room => {
            let items = vec![
                Item::Slider {
                    param: Param::RoomLight,
                    value: crt.room_light,
                },
                Item::Slider {
                    param: Param::Dust,
                    value: crt.dust,
                },
                Item::Separator,
                marked(
                    "Room from webcam",
                    "",
                    Action::ToggleWebcam,
                    Mark::Check(crt.webcam),
                ),
            ];
            ("Room & glass".into(), items)
        }
        PanelId::TextMode => (
            "Text mode".into(),
            TextMode::ALL
                .iter()
                .map(|&m| {
                    marked(
                        m.label(),
                        "",
                        Action::TextMode(m),
                        Mark::Radio(crt.text_mode == m),
                    )
                })
                .collect(),
        ),
        PanelId::Presets => {
            let mut items: Vec<Item> = Preset::ALL
                .iter()
                .map(|&p| {
                    marked(
                        p.label(),
                        "",
                        Action::Preset(p),
                        Mark::Radio(p.matches(crt)),
                    )
                })
                .collect();
            items.push(Item::Submenu {
                label: "Monitors",
                id: PanelId::Monitors,
            });
            items.push(Item::Separator);
            items.extend(
                ctx.looks.iter().enumerate().map(|(i, l)| {
                    marked(&l.name, "", Action::Look(i), Mark::Radio(l.matches(crt)))
                }),
            );
            items.push(with_enabled(
                action("Save current look...", "", Action::SaveLook),
                ctx.looks.len() < MAX_LOOKS && !ctx.looks.iter().any(|l| l.matches(crt)),
            ));
            let current = ctx.looks.iter().any(|l| l.matches(crt));
            items.push(with_enabled(
                action("Rename this look...", "", Action::RenameLook),
                current,
            ));
            items.push(with_enabled(
                action("Delete this look", "", Action::DeleteLook),
                current,
            ));
            ("Presets".into(), items)
        }
        PanelId::Monitors => (
            "Monitors".into(),
            Preset::MONITORS
                .iter()
                .map(|&p| {
                    marked(
                        p.label(),
                        "",
                        Action::Preset(p),
                        Mark::Radio(p.matches(crt)),
                    )
                })
                .collect(),
        ),
        PanelId::Saver => {
            let sv = &ctx.screensaver;
            let mut items: Vec<Item> = SaverKind::ALL
                .iter()
                .map(|&k| marked(k.label(), "", Action::Saver(k), Mark::Radio(sv.kind == k)))
                .collect();
            items.push(Item::Separator);
            let on = sv.kind != SaverKind::Off;
            items.extend(SAVER_MINUTES.iter().map(|&m| {
                let label = if m == 1 {
                    "After 1 minute".to_string()
                } else {
                    format!("After {m} minutes")
                };
                with_enabled(
                    marked(
                        &label,
                        "",
                        Action::SaverMinutes(m),
                        Mark::Radio(sv.minutes == m),
                    ),
                    on,
                )
            }));
            items.push(Item::Separator);
            items.push(with_enabled(
                action("Preview", "", Action::SaverPreview),
                on,
            ));
            ("Screen saver".into(), items)
        }
        PanelId::Sound => {
            let snd = &ctx.sound;
            let mut items = vec![
                marked(
                    "Sound effects",
                    "",
                    Action::ToggleSound,
                    Mark::Check(snd.enabled),
                ),
                with_enabled(
                    marked(
                        "Key clicks",
                        "",
                        Action::ToggleKeyClicks,
                        Mark::Check(snd.key_clicks),
                    ),
                    snd.enabled,
                ),
                with_enabled(
                    marked("CRT hum", "", Action::ToggleHum, Mark::Check(snd.hum)),
                    snd.enabled,
                ),
                Item::Separator,
            ];
            items.extend(VOLUMES.iter().map(|&(label, v)| {
                with_enabled(
                    marked(
                        label,
                        "",
                        Action::SetVolume(v),
                        Mark::Radio((snd.volume - v).abs() < 0.01),
                    ),
                    snd.enabled,
                )
            }));
            items.push(Item::Separator);
            items.push(with_enabled(
                action("Test sound", "", Action::TestSound),
                snd.enabled,
            ));
            ("Sound".into(), items)
        }
        PanelId::View => (
            "View".into(),
            vec![
                action("Larger text", hk!("="), Action::FontLarger),
                action("Smaller text", hk!("-"), Action::FontSmaller),
                action("Reset text size", hk!("0"), Action::FontReset),
                Item::Separator,
                marked(
                    "Fullscreen",
                    "F11",
                    Action::ToggleFullscreen,
                    Mark::Check(ctx.fullscreen),
                ),
                Item::Submenu {
                    label: "Screen saver",
                    id: PanelId::Saver,
                },
            ],
        ),
        PanelId::Help => (
            "Help".into(),
            vec![
                Item::Text(format!("retroTerm {}", env!("CARGO_PKG_VERSION"))),
                Item::Text("A terminal emulator in a CRT.".into()),
                Item::Separator,
                Item::Text(format!("Right-click, {:<12}Menu", hk!("M"))),
                keys(hk!("K"), "All commands"),
                keys(hk!("C / V"), "Copy / paste"),
                keys(hk!("T / W"), "New / close tab"),
                keys(hk!("L"), "Split panes"),
                keys(hk!("P"), "Next phosphor"),
                keys(hk!("E"), "Effects on/off"),
                keys(hk!("= - 0"), "Text size"),
                keys("Shift+PgUp / PgDn", "Scrollback"),
                keys("Shift+drag", "Select in apps"),
                keys(hk!("F"), "Find"),
                keys(hk!("D"), "Degauss"),
                keys("F11", "Fullscreen"),
                Item::Separator,
                action("OK", "", Action::CloseMenu),
            ],
        ),
        PanelId::Toast => (String::new(), Vec::new()),
    }
}

// ---------------------------------------------------------------- layout

const MARK_W: usize = 2;
const GAP: usize = 3;
pub const BAR_W: usize = 10;
const VALUE_W: usize = 6;
/// At the right end of the Settings panel's title row.
const CLOSE_BOX: &str = "[x]";

/// Width of the slider label column (longest slider label).
fn slider_label_w() -> usize {
    Param::ALL
        .iter()
        .map(|p| p.spec().0.chars().count())
        .max()
        .unwrap_or(0)
}

/// Value text shown after a slider bar.
pub fn format_value(param: Param, v: f32) -> String {
    match param {
        Param::Afterglow => format!("{:.0}ms", v * 1000.0),
        Param::Fringe => format!("{v:.1}px"),
        Param::Brightness => format!("{:.0}%", v * 100.0),
        _ => {
            let (_, min, max, _) = param.spec();
            format!("{:.0}%", (v - min) / (max - min) * 100.0)
        }
    }
}

/// Screen-space parameters for placing panels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub cell_w: f32,
    pub cell_h: f32,
    /// Allowed area in texture pixels: x0, y0, x1, y1.
    pub bounds: [f32; 4],
}

pub struct Panel {
    pub id: PanelId,
    pub title: String,
    pub items: Vec<Item>,
    /// Width in menu cells, including the frame.
    pub width: usize,
    /// Top-left in texture pixels.
    pub x: f32,
    pub y: f32,
    pub hover: Option<usize>,
    /// Accelerator per item: index of the underlined char in the label.
    pub accel: Vec<Option<(usize, char)>>,
    pub opened_at: Instant,
    /// Has the keyboard: drawn with a double frame, otherwise a single one.
    pub active: bool,
}

const REVEAL: Duration = Duration::from_millis(90);

impl Panel {
    pub fn new(id: PanelId, title: String, items: Vec<Item>, now: Instant) -> Self {
        let accel = assign_accelerators(&items);
        let mut p = Panel {
            id,
            title,
            items,
            width: 0,
            x: 0.0,
            y: 0.0,
            hover: None,
            accel,
            opened_at: now,
            active: true,
        };
        p.width = p.compute_width();
        p
    }

    pub fn height(&self) -> usize {
        self.items.len() + 2
    }

    fn compute_width(&self) -> usize {
        let content = self
            .items
            .iter()
            .map(|it| match it {
                Item::Action {
                    label,
                    hint,
                    swatch,
                    ..
                } => {
                    let right = hint
                        .chars()
                        .count()
                        .max(if swatch.is_some() { 3 } else { 0 });
                    MARK_W + label.chars().count() + if right > 0 { GAP + right } else { 0 }
                }
                Item::Submenu { label, .. } => MARK_W + label.chars().count() + GAP + 1,
                Item::Slider { .. } => MARK_W + slider_label_w() + 1 + BAR_W + 2 + 1 + VALUE_W,
                Item::Text(t) => t.chars().count(),
                Item::Separator => 0,
            })
            .max()
            .unwrap_or(0);
        let title = if self.title.is_empty() {
            0
        } else {
            self.title.chars().count() + 4
        };
        content.max(title) + 4
    }

    pub fn size_px(&self, m: &Metrics) -> (f32, f32) {
        (
            self.width as f32 * m.cell_w,
            self.height() as f32 * m.cell_h,
        )
    }

    pub fn contains(&self, x: f32, y: f32, m: &Metrics) -> bool {
        let (w, h) = self.size_px(m);
        x >= self.x && x < self.x + w && y >= self.y && y < self.y + h
    }

    /// Item row under a texture pixel (selectable or not).
    fn row_at(&self, x: f32, y: f32, m: &Metrics) -> Option<usize> {
        if !self.contains(x, y, m) {
            return None;
        }
        let col = ((x - self.x) / m.cell_w) as usize;
        if col == 0 || col + 1 >= self.width {
            return None;
        }
        let row = ((y - self.y) / m.cell_h) as usize;
        row.checked_sub(1).filter(|&i| i < self.items.len())
    }

    pub fn item_at(&self, x: f32, y: f32, m: &Metrics) -> Option<usize> {
        self.row_at(x, y, m).filter(|&i| self.items[i].selectable())
    }

    /// Column range (start, len) of the slider bar's interior.
    pub fn slider_bar(&self) -> (usize, usize) {
        (2 + MARK_W + slider_label_w() + 1 + 1, BAR_W)
    }

    /// Slider value for a click at texture-x `x`, if it lands on the bar.
    fn slider_value_at(&self, idx: usize, x: f32, m: &Metrics) -> Option<Action> {
        let Item::Slider { param, .. } = self.items[idx] else {
            return None;
        };
        let (start, len) = self.slider_bar();
        let col = (x - self.x) / m.cell_w;
        // Accept clicks on the brackets too, to reach 0 and 100%.
        if col < start as f32 - 1.0 || col > (start + len + 1) as f32 {
            return None;
        }
        let frac = ((col - start as f32) / len as f32).clamp(0.0, 1.0);
        let (_, min, max, _) = param.spec();
        Some(Action::SetParam(
            param,
            param.quantize(min + frac * (max - min)),
        ))
    }

    fn step_slider(&self, idx: usize, steps: i32) -> Option<Action> {
        let Item::Slider { param, value } = self.items[idx] else {
            return None;
        };
        let (_, _, _, step) = param.spec();
        Some(Action::SetParam(
            param,
            param.quantize(value + steps as f32 * step),
        ))
    }

    fn move_hover(&mut self, delta: i32) {
        let n = self.items.len() as i32;
        if !self.items.iter().any(Item::selectable) {
            return;
        }
        let mut i = match self.hover {
            Some(h) => h as i32,
            None if delta > 0 => -1,
            None => n,
        };
        loop {
            i = (i + delta).rem_euclid(n);
            if self.items[i as usize].selectable() {
                self.hover = Some(i as usize);
                return;
            }
        }
    }

    /// 0..=1 progress of the pop-in animation.
    pub fn reveal(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.opened_at).as_secs_f32() / REVEAL.as_secs_f32())
            .clamp(0.0, 1.0)
    }

    /// Drawing commands in panel-local menu cells.
    pub fn draw(&self) -> Vec<DrawCmd> {
        let w = self.width;
        let inner = w - 2;
        let mut out = Vec::new();
        // Like Turbo Vision's windows: double frame when active, else single.
        let [tl, tr, bl, br, side, line, left, right] = if self.active {
            ["╔", "╗", "╚", "╝", "║", "═", "╟", "╢"]
        } else {
            ["┌", "┐", "└", "┘", "│", "─", "├", "┤"]
        };
        let close = if self.id == PanelId::Settings {
            CLOSE_BOX
        } else {
            ""
        };
        let title = if self.title.is_empty() {
            String::new()
        } else {
            format!("{line} {} ", self.title)
        };
        let rest = inner.saturating_sub(title.chars().count() + close.len());
        out.push(DrawCmd::Text {
            col: 0,
            row: 0,
            text: format!("{tl}{title}{}{close}{tr}", line.repeat(rest)),
            ink: Ink::Frame,
        });

        for (i, item) in self.items.iter().enumerate() {
            let row = i + 1;
            if let Item::Separator = item {
                out.push(DrawCmd::Text {
                    col: 0,
                    row,
                    text: format!("{left}{}{right}", "─".repeat(inner)),
                    ink: Ink::Frame,
                });
                continue;
            }
            out.push(DrawCmd::Text {
                col: 0,
                row,
                text: side.into(),
                ink: Ink::Frame,
            });
            out.push(DrawCmd::Text {
                col: w - 1,
                row,
                text: side.into(),
                ink: Ink::Frame,
            });
            let hovered = self.hover == Some(i);
            if hovered {
                out.push(DrawCmd::Highlight {
                    col: 1,
                    row,
                    w: inner,
                });
            }
            let ink = match (hovered, item.selectable(), item) {
                (true, _, _) => Ink::Hover,
                (false, true, _) | (false, false, Item::Text(_)) => Ink::Normal,
                _ => Ink::Disabled,
            };
            let x0 = 2;
            let right_edge = w - 2; // one past the last content column
            match item {
                Item::Action {
                    label,
                    hint,
                    mark,
                    swatch,
                    ..
                } => {
                    let m = match mark {
                        Mark::Check(true) => "√",
                        Mark::Radio(true) => "•",
                        _ => "",
                    };
                    if !m.is_empty() {
                        out.push(DrawCmd::Text {
                            col: x0,
                            row,
                            text: m.into(),
                            ink,
                        });
                    }
                    out.push(DrawCmd::Text {
                        col: x0 + MARK_W,
                        row,
                        text: label.clone(),
                        ink,
                    });
                    if !hint.is_empty() {
                        let col = right_edge - hint.chars().count();
                        out.push(DrawCmd::Text {
                            col,
                            row,
                            text: (*hint).into(),
                            ink,
                        });
                    }
                    if let Some(s) = swatch {
                        out.push(DrawCmd::Swatch {
                            col: right_edge - 3,
                            row,
                            w: 3,
                            swatch: *s,
                        });
                    }
                }
                Item::Submenu { label, .. } => {
                    out.push(DrawCmd::Text {
                        col: x0 + MARK_W,
                        row,
                        text: (*label).into(),
                        ink,
                    });
                    out.push(DrawCmd::Text {
                        col: right_edge - 1,
                        row,
                        text: "►".into(),
                        ink,
                    });
                }
                Item::Slider { param, value } => {
                    out.push(DrawCmd::Text {
                        col: x0 + MARK_W,
                        row,
                        text: param.spec().0.into(),
                        ink,
                    });
                    let (start, len) = self.slider_bar();
                    let (_, min, max, _) = param.spec();
                    let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
                    out.push(DrawCmd::Bar {
                        col: start,
                        row,
                        w: len,
                        frac,
                        ink,
                    });
                    let v = format_value(*param, *value);
                    let col = right_edge - v.chars().count();
                    out.push(DrawCmd::Text {
                        col,
                        row,
                        text: v,
                        ink,
                    });
                }
                Item::Text(t) => out.push(DrawCmd::Text {
                    col: x0,
                    row,
                    text: t.clone(),
                    ink,
                }),
                Item::Separator => {}
            }
            if let Some((ci, _)) = self.accel[i] {
                out.push(DrawCmd::Underline {
                    col: x0 + MARK_W + ci,
                    row,
                    ink,
                });
            }
        }
        let h = self.height();
        out.push(DrawCmd::Text {
            col: 0,
            row: h - 1,
            text: format!("{bl}{}{br}", line.repeat(inner)),
            ink: Ink::Frame,
        });
        out
    }
}

/// Pick a unique letter per item, preferring word starts.
fn assign_accelerators(items: &[Item]) -> Vec<Option<(usize, char)>> {
    let mut used: Vec<char> = Vec::new();
    items
        .iter()
        .map(|it| {
            let label = it.label()?;
            let chars: Vec<char> = label.chars().collect();
            let candidates = (0..chars.len())
                .filter(|&i| i == 0 || chars[i - 1] == ' ')
                .chain(0..chars.len());
            for i in candidates {
                let c = chars[i].to_ascii_lowercase();
                if c.is_ascii_alphanumeric() && !used.contains(&c) {
                    used.push(c);
                    return Some((i, c));
                }
            }
            None
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Frame,
    Normal,
    Hover,
    Disabled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    Text {
        col: usize,
        row: usize,
        text: String,
        ink: Ink,
    },
    Highlight {
        col: usize,
        row: usize,
        w: usize,
    },
    Underline {
        col: usize,
        row: usize,
        ink: Ink,
    },
    Swatch {
        col: usize,
        row: usize,
        w: usize,
        swatch: Swatch,
    },
    /// Slider bar: a thin track with the filled fraction drawn solid.
    Bar {
        col: usize,
        row: usize,
        w: usize,
        frac: f32,
        ink: Ink,
    },
}

// ---------------------------------------------------------------- the stack

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Escape,
    Char(char),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Click {
    Action(Action),
    /// Inside the menu but nothing to do (frame, disabled item, ...).
    Consumed,
    Outside,
}

/// The open menu: the root panel plus the chain of open submenus.
pub struct Menu {
    pub panels: Vec<Panel>,
    /// The Settings panel: stays put while the mouse is elsewhere, so
    /// submenus open on a click and only highlights follow the mouse.
    pinned: bool,
    ctx: MenuContext,
}

impl Menu {
    pub fn open(ctx: MenuContext, at: (f32, f32), m: &Metrics, now: Instant) -> Self {
        let (title, items) = build(PanelId::Root, &ctx);
        let mut root = Panel::new(PanelId::Root, title, items, now);
        place(&mut root, at.0, at.1, m);
        Menu {
            panels: vec![root],
            pinned: false,
            ctx,
        }
    }

    /// A lone Help box centered in the bounds.
    pub fn help(ctx: MenuContext, m: &Metrics, now: Instant) -> Self {
        let (title, items) = build(PanelId::Help, &ctx);
        let mut p = Panel::new(PanelId::Help, title, items, now);
        let (w, h) = p.size_px(m);
        let [x0, y0, x1, y1] = m.bounds;
        place(&mut p, (x0 + x1 - w) / 2.0, (y0 + y1 - h) / 2.0, m);
        p.move_hover(1);
        Menu {
            panels: vec![p],
            pinned: false,
            ctx,
        }
    }

    /// The Settings panel, in the top-right corner.
    pub fn settings(ctx: MenuContext, m: &Metrics, now: Instant) -> Self {
        let (title, items) = build(PanelId::Settings, &ctx);
        let mut p = Panel::new(PanelId::Settings, title, items, now);
        place(&mut p, m.bounds[2], m.bounds[1], m);
        p.move_hover(1);
        Menu {
            panels: vec![p],
            pinned: true,
            ctx,
        }
    }

    /// Whether the panels have the keyboard.
    pub fn active(&self) -> bool {
        self.top().active
    }

    pub fn set_active(&mut self, on: bool) {
        for p in &mut self.panels {
            p.active = on;
            if !on {
                p.hover = None;
            }
        }
    }

    /// The panels from back to front. One that opened to the left goes behind
    /// its parent, so its shadow doesn't darken the parent's text.
    pub fn draw_order(&self, m: &Metrics) -> Vec<&Panel> {
        let mut order: Vec<usize> = Vec::new();
        for (i, p) in self.panels.iter().enumerate() {
            let beside = i > 0 && p.x + p.size_px(m).0 <= self.panels[i - 1].x + m.cell_w;
            let at = order.iter().position(|&k| beside && k + 1 == i);
            order.insert(at.unwrap_or(order.len()), i);
        }
        order.into_iter().map(|i| &self.panels[i]).collect()
    }

    pub fn contains(&self, x: f32, y: f32, m: &Metrics) -> bool {
        self.panel_at(x, y, m).is_some()
    }

    pub fn top(&self) -> &Panel {
        self.panels.last().expect("menu has a root panel")
    }

    fn top_mut(&mut self) -> &mut Panel {
        self.panels.last_mut().expect("menu has a root panel")
    }

    /// Re-read live state (after an action) without moving anything.
    pub fn refresh(&mut self, ctx: MenuContext, m: &Metrics) {
        for p in &mut self.panels {
            let (title, items) = build(p.id, &ctx);
            p.title = title;
            p.items = items;
            p.accel = assign_accelerators(&p.items);
            p.width = p.compute_width();
            let (x, y) = (p.x, p.y);
            place(p, x, y, m);
        }
        self.ctx = ctx;
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.panels.iter().any(|p| p.reveal(now) < 1.0)
    }

    fn open_child(
        &mut self,
        parent: usize,
        item: usize,
        m: &Metrics,
        now: Instant,
        hover_first: bool,
    ) {
        let Item::Submenu { id, .. } = self.panels[parent].items[item] else {
            return;
        };
        self.panels.truncate(parent + 1);
        let (title, items) = build(id, &self.ctx);
        let mut child = Panel::new(id, title, items, now);
        let p = &self.panels[parent];
        let (pw, _) = p.size_px(m);
        let (cw, _) = child.size_px(m);
        let (right, left) = (p.x + pw - m.cell_w, p.x - cw + m.cell_w);
        // Once a submenu has gone left, keep going, so it doesn't cover
        // the panel it came from.
        let leftward = parent > 0 && p.x < self.panels[parent - 1].x && left >= m.bounds[0];
        let x = if leftward || right + cw > m.bounds[2] {
            left
        } else {
            right
        };
        let y = p.y + item as f32 * m.cell_h;
        place(&mut child, x, y, m);
        if hover_first {
            child.move_hover(1);
        }
        self.panels.push(child);
    }

    fn panel_at(&self, x: f32, y: f32, m: &Metrics) -> Option<usize> {
        (0..self.panels.len())
            .rev()
            .find(|&i| self.panels[i].contains(x, y, m))
    }

    /// Mouse moved: update highlight, open/close submenus. Returns true if
    /// anything visible changed.
    pub fn hover(&mut self, x: f32, y: f32, m: &Metrics, now: Instant) -> bool {
        let Some(k) = self.panel_at(x, y, m) else {
            return false;
        };
        let item = self.panels[k].item_at(x, y, m);
        let mut changed = self.panels[k].hover != item;
        self.panels[k].hover = item;
        if self.pinned {
            return changed;
        }
        let child_open_for = self.panels.get(k + 1).map(|c| c.id);
        match item.map(|i| self.panels[k].items[i].clone()) {
            // Still on the item that owns the open child: keep it.
            Some(Item::Submenu { id, .. }) if Some(id) == child_open_for => {}
            Some(Item::Submenu { .. }) => {
                self.open_child(k, item.unwrap(), m, now, false);
                changed = true;
            }
            // Anywhere else in a parent panel closes deeper panels.
            _ if self.panels.len() > k + 1 => {
                self.panels.truncate(k + 1);
                changed = true;
            }
            _ => {}
        }
        changed
    }

    pub fn click(&mut self, x: f32, y: f32, m: &Metrics, now: Instant) -> Click {
        let Some(k) = self.panel_at(x, y, m) else {
            return Click::Outside;
        };
        let p = &self.panels[k];
        let close_x = p.x + (p.width - 1 - CLOSE_BOX.len()) as f32 * m.cell_w;
        if p.id == PanelId::Settings && y < p.y + m.cell_h && x >= close_x {
            return Click::Action(Action::CloseMenu);
        }
        let Some(i) = self.panels[k].item_at(x, y, m) else {
            return Click::Consumed;
        };
        self.panels[k].hover = Some(i);
        match &self.panels[k].items[i] {
            Item::Action { action, .. } => Click::Action(*action),
            Item::Submenu { id, .. } => {
                if self.panels.get(k + 1).map(|c| c.id) != Some(*id) {
                    self.open_child(k, i, m, now, false);
                }
                Click::Consumed
            }
            Item::Slider { .. } => {
                self.panels.truncate(k + 1);
                self.panels[k]
                    .slider_value_at(i, x, m)
                    .map_or(Click::Consumed, Click::Action)
            }
            _ => Click::Consumed,
        }
    }

    /// Dragging with the button held: only sliders respond.
    pub fn drag(&mut self, x: f32, y: f32, m: &Metrics) -> Option<Action> {
        let k = self.panel_at(x, y, m)?;
        let i = self.panels[k].item_at(x, y, m)?;
        if !matches!(self.panels[k].items[i], Item::Slider { .. }) {
            return None;
        }
        self.panels[k].hover = Some(i);
        self.panels[k].slider_value_at(i, x, m)
    }

    /// Wheel over a slider nudges it.
    pub fn wheel(&mut self, x: f32, y: f32, steps: i32, m: &Metrics) -> Option<Action> {
        let k = self.panel_at(x, y, m)?;
        let i = self.panels[k].item_at(x, y, m)?;
        self.panels[k].hover = Some(i);
        self.panels[k].step_slider(i, steps)
    }

    pub fn key(&mut self, key: Key, m: &Metrics, now: Instant) -> Option<Action> {
        let depth = self.panels.len() - 1;
        let hovered = self.top().hover;
        let item = hovered.map(|i| self.top().items[i].clone());
        match key {
            Key::Up => self.top_mut().move_hover(-1),
            Key::Down => self.top_mut().move_hover(1),
            Key::Right => match item {
                Some(Item::Submenu { .. }) => self.open_child(depth, hovered?, m, now, true),
                Some(Item::Slider { .. }) => return self.top().step_slider(hovered?, 1),
                _ => {}
            },
            Key::Left => match item {
                Some(Item::Slider { .. }) => return self.top().step_slider(hovered?, -1),
                _ if depth > 0 => {
                    self.panels.pop();
                }
                _ => {}
            },
            Key::Enter => match item {
                Some(Item::Submenu { .. }) => self.open_child(depth, hovered?, m, now, true),
                Some(Item::Action {
                    action,
                    enabled: true,
                    ..
                }) => return Some(action),
                _ => {}
            },
            Key::Escape => {
                if depth == 0 {
                    return Some(Action::CloseMenu);
                }
                self.panels.pop();
            }
            Key::Char(c) => {
                let c = c.to_ascii_lowercase();
                let top = self.top();
                let idx = (0..top.items.len()).find(|&i| {
                    top.items[i].selectable() && top.accel[i].is_some_and(|(_, a)| a == c)
                });
                if let Some(i) = idx {
                    self.top_mut().hover = Some(i);
                    return self.key(Key::Enter, m, now);
                }
            }
        }
        None
    }
}

/// Position a panel at (x, y), shifted to stay inside the bounds.
fn place(p: &mut Panel, x: f32, y: f32, m: &Metrics) {
    let (w, h) = p.size_px(m);
    let [x0, y0, x1, y1] = m.bounds;
    p.x = x.min(x1 - w).max(x0).round();
    p.y = y.min(y1 - h).max(y0).round();
}

/// Brief notice in the top-right corner.
pub struct Toast {
    pub panel: Panel,
    pub until: Instant,
}

impl Toast {
    pub fn new(text: String, m: &Metrics, now: Instant) -> Self {
        let mut panel = Panel::new(PanelId::Toast, String::new(), vec![Item::Text(text)], now);
        let (w, _) = panel.size_px(m);
        place(&mut panel, m.bounds[2] - w, m.bounds[1], m);
        Toast {
            panel,
            until: now + Duration::from_millis(2500),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_short_and_offers_link_items_only_on_links() {
        let labels = |ctx: &MenuContext| -> Vec<String> {
            let (_, items) = build(PanelId::Root, ctx);
            items
                .iter()
                .filter_map(|i| i.label().map(String::from))
                .collect()
        };
        let plain = ["Presets", "Settings...", "Check for updates", "Help"];
        assert_eq!(labels(&ctx()), plain);
        let on_link = MenuContext {
            link: Some("https://example.com".into()),
            ..ctx()
        };
        let items = labels(&on_link);
        assert_eq!(items[..2], ["Open link", "Copy link address"]);
        assert_eq!(items[2..], plain);
    }

    fn ctx() -> MenuContext {
        MenuContext {
            fullscreen: false,
            fast_display: true,
            update: UpdateStatus::Idle,
            link: None,
            sound: SoundConfig::default(),
            screensaver: ScreensaverConfig::default(),
            looks: vec![Look {
                name: "My look 1".into(),
                crt: Preset::Crisp.apply(&CrtConfig::default()),
            }],
            crt: CrtConfig {
                phosphor: Phosphor::Amber,
                ..CrtConfig::default()
            },
        }
    }

    const M: Metrics = Metrics {
        cell_w: 8.0,
        cell_h: 16.0,
        bounds: [0.0, 0.0, 1600.0, 900.0],
    };

    /// Texture-px point inside item `i` of panel `p`.
    fn at(p: &Panel, i: usize) -> (f32, f32) {
        (p.x + 4.0 * M.cell_w, p.y + (i as f32 + 1.5) * M.cell_h)
    }

    fn row_text(p: &Panel, row: usize) -> String {
        let mut line = vec![' '; p.width];
        for cmd in p.draw() {
            if let DrawCmd::Text {
                col, row: r, text, ..
            } = cmd
                && r == row
            {
                for (k, ch) in text.chars().enumerate() {
                    line[col + k] = ch;
                }
            }
        }
        line.into_iter().collect()
    }

    const PANELS: [PanelId; 11] = [
        PanelId::Root,
        PanelId::Settings,
        PanelId::Phosphor,
        PanelId::Effects,
        PanelId::Presets,
        PanelId::Monitors,
        PanelId::View,
        PanelId::Sound,
        PanelId::Saver,
        PanelId::Tube,
        PanelId::Help,
    ];

    #[test]
    fn tube_menu_masks_only_for_color_and_beam_sim_needs_fast_display() {
        let enabled = |items: &[Item], want: Action| {
            items.iter().find_map(|i| match i {
                Item::Action {
                    action, enabled, ..
                } if *action == want => Some(*enabled),
                _ => None,
            })
        };
        let mono = ctx(); // amber
        let (_, items) = build(PanelId::Tube, &mono);
        assert_eq!(
            enabled(&items, Action::MaskType(MaskType::Slot)),
            Some(false)
        );
        assert_eq!(
            enabled(&items, Action::TubeShape(TubeShape::Cylindrical)),
            Some(true)
        );
        assert_eq!(enabled(&items, Action::ToggleBeamSim), Some(true));
        let color = MenuContext {
            crt: CrtConfig {
                phosphor: Phosphor::Color,
                ..CrtConfig::default()
            },
            fast_display: false,
            ..ctx()
        };
        let (_, items) = build(PanelId::Tube, &color);
        assert_eq!(
            enabled(&items, Action::MaskType(MaskType::Slot)),
            Some(true)
        );
        assert_eq!(enabled(&items, Action::ToggleBeamSim), Some(false));
    }

    #[test]
    fn swatches_fit_the_shader() {
        for id in PANELS {
            let (title, items) = build(id, &ctx());
            let n = Panel::new(id, title, items, Instant::now())
                .draw()
                .iter()
                .filter(|c| matches!(c, DrawCmd::Swatch { .. }))
                .count();
            assert!(n <= crate::render::crt::MAX_SWATCHES, "{id:?}: {n}");
        }
    }

    #[test]
    fn every_panel_draws_within_its_width() {
        let now = Instant::now();
        for id in PANELS {
            let (title, items) = build(id, &ctx());
            let p = Panel::new(id, title, items, now);
            for cmd in p.draw() {
                match cmd {
                    DrawCmd::Text { col, text, .. } => {
                        assert!(
                            col + text.chars().count() <= p.width,
                            "{id:?}: {text:?} overflows"
                        );
                    }
                    DrawCmd::Swatch { col, w, .. } | DrawCmd::Bar { col, w, .. } => {
                        assert!(col + w < p.width)
                    }
                    _ => {}
                }
            }
            assert!(row_text(&p, 0).starts_with('╔'));
        }
    }

    #[test]
    fn accelerators_unique_per_panel() {
        for id in PANELS {
            let (_, items) = build(id, &ctx());
            let acc: Vec<char> = assign_accelerators(&items)
                .into_iter()
                .flatten()
                .map(|(_, c)| c)
                .collect();
            let mut dedup = acc.clone();
            dedup.sort();
            dedup.dedup();
            assert_eq!(acc.len(), dedup.len(), "{id:?}");
        }
    }

    #[test]
    fn hover_opens_and_closes_submenus() {
        let now = Instant::now();
        let mut menu = Menu::open(ctx(), (100.0, 100.0), &M, now);
        let (x, y) = at(&menu.panels[0], 0);
        assert!(menu.hover(x, y, &M, now));
        assert_eq!(menu.panels.len(), 2);
        assert_eq!(menu.panels[1].id, PanelId::Presets);
        assert!(menu.panels[1].x > menu.panels[0].x);
        // Moving to a plain item closes it again.
        let (x, y) = at(&menu.panels[0], 1);
        menu.hover(x, y, &M, now);
        assert_eq!(menu.panels.len(), 1);
    }

    #[test]
    fn settings_submenus_open_on_click_and_stay() {
        let now = Instant::now();
        let mut s = Menu::settings(ctx(), &M, now);
        let (phosphor, effects) = (at(&s.panels[0], 0), at(&s.panels[0], 1));
        s.hover(effects.0, effects.1, &M, now);
        assert_eq!(s.panels.len(), 1);
        assert_eq!(s.click(effects.0, effects.1, &M, now), Click::Consumed);
        assert_eq!(s.top().id, PanelId::Effects);
        s.hover(phosphor.0, phosphor.1, &M, now);
        assert_eq!(s.top().id, PanelId::Effects);
        s.click(phosphor.0, phosphor.1, &M, now);
        assert_eq!(s.top().id, PanelId::Phosphor);
        // Clicking elsewhere only takes the keyboard away.
        assert_eq!(s.click(5.0, 800.0, &M, now), Click::Outside);
        s.set_active(false);
        assert_eq!((s.panels.len(), s.active()), (2, false));
        assert!(row_text(&s.panels[0], 0).starts_with('┌'));
        s.refresh(ctx(), &M);
        assert!(!s.active());
    }

    #[test]
    fn settings_close_box_closes() {
        let now = Instant::now();
        let mut s = Menu::settings(ctx(), &M, now);
        let p = &s.panels[0];
        assert!(row_text(p, 0).ends_with("[x]╗"));
        let y = p.y + 0.5 * M.cell_h;
        let (box_x, title_x) = (p.x + (p.width as f32 - 2.5) * M.cell_w, p.x + M.cell_w);
        assert_eq!(s.click(title_x, y, &M, now), Click::Consumed);
        assert_eq!(s.click(box_x, y, &M, now), Click::Action(Action::CloseMenu));
    }

    #[test]
    fn nested_settings_do_not_cover_each_other() {
        let now = Instant::now();
        let mut s = Menu::settings(ctx(), &M, now);
        s.key(Key::Char('e'), &M, now);
        while !matches!(
            s.top().hover.map(|i| &s.top().items[i]),
            Some(Item::Submenu { .. })
        ) {
            s.key(Key::Down, &M, now);
        }
        s.key(Key::Enter, &M, now);
        assert_eq!(s.panels.len(), 3);
        for pair in s.panels.windows(2) {
            let (w, _) = pair[1].size_px(&M);
            assert!(pair[1].x + w <= pair[0].x + M.cell_w);
        }
    }

    #[test]
    fn submenu_flips_left_near_the_edge() {
        let now = Instant::now();
        let mut menu = Menu::open(ctx(), (1590.0, 100.0), &M, now);
        menu.key(Key::Char('p'), &M, now);
        assert_eq!(menu.panels.len(), 2);
        assert!(menu.panels[1].x < menu.panels[0].x);
        let (w, _) = menu.panels[1].size_px(&M);
        assert!(menu.panels[1].x + w <= M.bounds[2]);
    }

    #[test]
    fn keyboard_navigation() {
        let now = Instant::now();
        let mut menu = Menu::open(ctx(), (0.0, 0.0), &M, now);
        menu.key(Key::Down, &M, now);
        menu.key(Key::Down, &M, now);
        assert_eq!(menu.key(Key::Enter, &M, now), Some(Action::Settings));
        // Presets' accelerator opens it with the first item highlighted.
        menu.key(Key::Char('p'), &M, now);
        assert_eq!(menu.panels.len(), 2);
        assert_eq!(menu.panels[1].hover, Some(0));
        assert_eq!(
            menu.key(Key::Enter, &M, now),
            Some(Action::Preset(Preset::ALL[0]))
        );
        menu.key(Key::Left, &M, now);
        assert_eq!(menu.panels.len(), 1);
        assert_eq!(menu.key(Key::Escape, &M, now), Some(Action::CloseMenu));
    }

    #[test]
    fn sliders_step_click_and_wheel() {
        let now = Instant::now();
        let mut menu = Menu::settings(ctx(), &M, now);
        menu.key(Key::Char('e'), &M, now);
        assert_eq!(menu.top().id, PanelId::Effects);
        // First slider (Curvature) is highlighted on open.
        let d = CrtConfig::default();
        let (_, _, _, step) = Param::Curvature.spec();
        assert_eq!(
            menu.key(Key::Right, &M, now),
            Some(Action::SetParam(
                Param::Curvature,
                Param::Curvature.quantize(d.curvature + step)
            ))
        );
        // Clicking past the right end of the Scanlines bar gives the maximum.
        let eff = menu.top();
        let (start, len) = eff.slider_bar();
        let x = eff.x + (start + len) as f32 * M.cell_w + 2.0;
        let y = eff.y + 2.5 * M.cell_h; // item 1 = Scanlines
        match menu.click(x, y, &M, now) {
            Click::Action(Action::SetParam(Param::Scanlines, v)) => assert!((v - 1.0).abs() < 1e-6),
            other => panic!("unexpected {other:?}"),
        }
        let (wx, wy) = (menu.top().x + 4.0 * M.cell_w, menu.top().y + 2.5 * M.cell_h);
        assert!(matches!(
            menu.wheel(wx, wy, -1, &M),
            Some(Action::SetParam(Param::Scanlines, _))
        ));
    }

    #[test]
    fn drag_only_moves_sliders() {
        let now = Instant::now();
        let mut menu = Menu::settings(ctx(), &M, now);
        menu.key(Key::Char('e'), &M, now);
        let eff = menu.top();
        let (start, _) = eff.slider_bar();
        let y = eff.y + 2.5 * M.cell_h;
        let x = eff.x + start as f32 * M.cell_w; // left end of the bar
        assert_eq!(
            menu.drag(x, y, &M),
            Some(Action::SetParam(Param::Scanlines, 0.0))
        );
        // Over a toggle row nothing happens.
        let rows = menu.top().items.len();
        let y = menu.top().y + (rows as f32 - 0.5) * M.cell_h;
        assert_eq!(menu.drag(x, y, &M), None);
    }

    #[test]
    fn slider_row_shows_bar_and_value() {
        let (title, items) = build(PanelId::Effects, &ctx());
        let p = Panel::new(PanelId::Effects, title, items, Instant::now());
        let row = row_text(&p, 2); // Scanlines at 45%
        assert!(row.contains("Scanlines"), "{row}");
        assert!(
            row.trim_end_matches('║').trim_end().ends_with("45%"),
            "{row}"
        );
        let bar = p.draw().into_iter().find_map(|c| match c {
            DrawCmd::Bar { row: 2, frac, .. } => Some(frac),
            _ => None,
        });
        assert!(bar.is_some_and(|f| (f - 0.45).abs() < 1e-4), "{bar:?}");
    }

    #[test]
    fn click_outside_and_on_frame() {
        let now = Instant::now();
        let mut menu = Menu::open(ctx(), (200.0, 200.0), &M, now);
        assert_eq!(menu.click(5.0, 5.0, &M, now), Click::Outside);
        let (x, y) = (menu.panels[0].x + 1.0, menu.panels[0].y + 1.0);
        assert_eq!(menu.click(x, y, &M, now), Click::Consumed);
    }

    #[test]
    fn refresh_updates_values() {
        let now = Instant::now();
        let mut menu = Menu::settings(ctx(), &M, now);
        menu.key(Key::Char('e'), &M, now);
        let mut c = ctx();
        c.crt.scanlines = 1.0;
        menu.refresh(c, &M);
        assert!(matches!(menu.top().items[1], Item::Slider { value, .. } if value == 1.0));
        assert_eq!(menu.panels.len(), 2);
    }

    #[test]
    fn help_and_toast_fit_in_bounds() {
        let now = Instant::now();
        let help = Menu::help(ctx(), &M, now);
        assert_eq!(help.top().id, PanelId::Help);
        let hovered = help.top().hover.map(|i| &help.top().items[i]);
        assert!(matches!(
            hovered,
            Some(Item::Action {
                action: Action::CloseMenu,
                ..
            })
        ));
        let t = Toast::new("Settings saved".into(), &M, now);
        let (w, _) = t.panel.size_px(&M);
        assert!(t.panel.x + w <= M.bounds[2] && t.panel.y >= M.bounds[1]);
    }
}
