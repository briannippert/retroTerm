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
    /// Quit, asking first if programs are still running.
    Quit,
    /// Quit without asking.
    QuitNow,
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
    /// Restart into the installed update, asking first like `Quit`.
    RestartForUpdate,
    /// The same without asking.
    RestartNow,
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

/// The most running programs the quit warning lists.
const MAX_RUNNING: usize = 5;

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
    TextMode,
    Presets,
    Monitors,
    Screen,
    Sound,
    Help,
    /// "Programs are still running": see [`Menu::confirm_quit`].
    ConfirmQuit,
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
    /// A separator with a heading in it, starting a group of items.
    Section(&'static str),
}

impl Item {
    fn selectable(&self) -> bool {
        match self {
            Item::Action { enabled, .. } => *enabled,
            Item::Submenu { .. } | Item::Slider { .. } => true,
            Item::Text(_) | Item::Separator | Item::Section(_) => false,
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
        // The Settings panel's footer; its tabs' pages go above it.
        PanelId::Settings => (
            "Settings".into(),
            vec![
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
            // Signal sliders and dust are on the Monitor page.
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
            items.push(Item::Section("Behavior"));
            items.push(action("Degauss", hk!("D"), Action::Degauss));
            for (label, act, on) in [
                (
                    "Animate flicker & noise",
                    Action::ToggleAnimate,
                    crt.animate,
                ),
                (
                    "Power on/off animation",
                    Action::TogglePowerOn,
                    crt.power_on,
                ),
                ("Warm-up drift", Action::ToggleWarmUp, crt.warm_up),
                (
                    "Mode-switch clunk",
                    Action::ToggleModeSwitch,
                    crt.mode_switch,
                ),
                ("Cursor glow", Action::ToggleCursorGlow, crt.cursor_glow),
            ] {
                items.push(marked(label, "", act, Mark::Check(on)));
            }
            ("Tube".into(), items)
        }
        PanelId::Monitor => {
            let slider = |p: Param| Item::Slider {
                param: p,
                value: p.get(crt),
            };
            let mut items: Vec<Item> = Param::MONITOR.iter().map(|&p| slider(p)).collect();
            items.push(action("Reset geometry", "", Action::ResetGeometry));
            items.push(Item::Section("Signal"));
            items.extend(Param::SIGNAL.iter().map(|&p| slider(p)));
            items.push(with_enabled(
                marked(
                    "Composite color",
                    "",
                    Action::ToggleComposite,
                    Mark::Check(crt.composite),
                ),
                !crt.phosphor.is_mono(),
            ));
            items.push(Item::Section("Room & glass"));
            items.push(slider(Param::RoomLight));
            items.push(slider(Param::Dust));
            items.push(marked(
                "Room from webcam",
                "",
                Action::ToggleWebcam,
                Mark::Check(crt.webcam),
            ));
            ("Monitor".into(), items)
        }
        PanelId::TextMode => {
            let mut items = vec![
                action("Larger text", hk!("="), Action::FontLarger),
                action("Smaller text", hk!("-"), Action::FontSmaller),
                action("Reset text size", hk!("0"), Action::FontReset),
                Item::Section("Text mode"),
            ];
            items.extend(TextMode::ALL.iter().map(|&m| {
                marked(
                    m.label(),
                    "",
                    Action::TextMode(m),
                    Mark::Radio(crt.text_mode == m),
                )
            }));
            ("Text".into(), items)
        }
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
        PanelId::Screen => {
            let sv = &ctx.screensaver;
            let mut items = vec![
                marked(
                    "Fullscreen",
                    "F11",
                    Action::ToggleFullscreen,
                    Mark::Check(ctx.fullscreen),
                ),
                Item::Section("Screen saver"),
            ];
            items.extend(
                SaverKind::ALL
                    .iter()
                    .map(|&k| marked(k.label(), "", Action::Saver(k), Mark::Radio(sv.kind == k))),
            );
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
            ("Screen".into(), items)
        }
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
        // These hold text of their own, made when they open.
        PanelId::ConfirmQuit | PanelId::Toast => (String::new(), Vec::new()),
    }
}

// ---------------------------------------------------------------- layout

const MARK_W: usize = 2;
const GAP: usize = 3;
const BAR_W: usize = 10;
/// The Settings panel is bigger, with longer slider bars.
const WIDE_BAR_W: usize = 24;
const VALUE_W: usize = 6;
/// At the right end of the Settings panel's title row.
const CLOSE_BOX: &str = "[x]";

/// The Settings panel's tabs, each showing a page of [`build`].
pub const SETTINGS_TABS: [(&str, PanelId); 7] = [
    ("Phosphor", PanelId::Phosphor),
    ("Effects", PanelId::Effects),
    ("Tube", PanelId::Tube),
    ("Monitor", PanelId::Monitor),
    ("Text", PanelId::TextMode),
    ("Screen", PanelId::Screen),
    ("Sound", PanelId::Sound),
];

/// Columns a tab label takes in the tab strip, with its padding.
fn tab_w(label: &str) -> usize {
    label.chars().count() + 2
}

/// Width of a tab strip, its "│" dividers included.
fn tab_strip_w(tabs: &[(&str, PanelId)]) -> usize {
    tabs.iter()
        .map(|(l, _)| tab_w(l) + 1)
        .sum::<usize>()
        .saturating_sub(1)
}

/// Items of a tabbed panel showing tab `tab`: the page, padded to the
/// longest page so the panel keeps its size, then the panel's own items.
fn tabbed_items(id: PanelId, tabs: &[(&str, PanelId)], tab: usize, ctx: &MenuContext) -> Vec<Item> {
    let rows = tabs
        .iter()
        .map(|&(_, t)| build(t, ctx).1.len())
        .max()
        .unwrap_or(0);
    let mut items = build(tabs[tab].1, ctx).1;
    items.resize(rows, Item::Text(String::new()));
    items.extend(build(id, ctx).1);
    items
}

/// Width in menu cells of the widest item, frame excluded.
fn content_w(items: &[Item], bar_w: usize) -> usize {
    items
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
            Item::Slider { .. } => MARK_W + slider_label_w() + 1 + bar_w + 2 + 1 + VALUE_W,
            Item::Text(t) => t.chars().count(),
            Item::Section(t) => t.chars().count() + 4,
            Item::Separator => 0,
        })
        .max()
        .unwrap_or(0)
}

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
    /// Tabs along the top, each a page of items; empty for a plain panel.
    tabs: &'static [(&'static str, PanelId)],
    /// The tab showing.
    pub tab: usize,
    bar_w: usize,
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
            tabs: &[],
            tab: 0,
            bar_w: BAR_W,
        };
        p.width = p.compute_width(&[]);
        p
    }

    /// A panel with a row of tabs, showing the first.
    pub fn tabbed(
        id: PanelId,
        tabs: &'static [(&'static str, PanelId)],
        ctx: &MenuContext,
        now: Instant,
    ) -> Self {
        let mut p = Panel::new(id, String::new(), Vec::new(), now);
        p.tabs = tabs;
        p.bar_w = WIDE_BAR_W;
        p.rebuild(ctx);
        p
    }

    /// Re-read title and items from live state.
    fn rebuild(&mut self, ctx: &MenuContext) {
        let (title, items) = build(self.id, ctx);
        self.title = title;
        self.items = if self.tabs.is_empty() {
            items
        } else {
            tabbed_items(self.id, self.tabs, self.tab, ctx)
        };
        self.accel = assign_accelerators(&self.items);
        // Every page sets the width, so switching tabs doesn't resize.
        let pages: Vec<Vec<Item>> = self.tabs.iter().map(|&(_, t)| build(t, ctx).1).collect();
        self.width = self.compute_width(&pages);
    }

    /// Rows above the first item: the title, and the tabs with a rule.
    fn header(&self) -> usize {
        if self.tabs.is_empty() { 1 } else { 3 }
    }

    pub fn height(&self) -> usize {
        self.items.len() + self.header() + 1
    }

    fn compute_width(&self, pages: &[Vec<Item>]) -> usize {
        let content = pages
            .iter()
            .map(|p| content_w(p, self.bar_w))
            .chain([content_w(&self.items, self.bar_w)])
            .max()
            .unwrap_or(0);
        let tabs = if self.tabs.is_empty() {
            0
        } else {
            tab_strip_w(self.tabs)
        };
        let title = if self.title.is_empty() {
            0
        } else {
            self.title.chars().count() + 4 + self.close_box().len()
        };
        content.max(tabs).max(title) + 4
    }

    fn close_box(&self) -> &'static str {
        if self.id == PanelId::Settings {
            CLOSE_BOX
        } else {
            ""
        }
    }

    /// The tab under a texture pixel, if it's on the tab strip.
    fn tab_at(&self, x: f32, y: f32, m: &Metrics) -> Option<usize> {
        if self.tabs.is_empty() || !self.contains(x, y, m) {
            return None;
        }
        if ((y - self.y) / m.cell_h) as usize != 1 {
            return None;
        }
        let col = ((x - self.x) / m.cell_w) as usize;
        let mut start = 2;
        for (i, (label, _)) in self.tabs.iter().enumerate() {
            let end = start + tab_w(label);
            if (start..end).contains(&col) {
                return Some(i);
            }
            start = end + 1;
        }
        None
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
        row.checked_sub(self.header())
            .filter(|&i| i < self.items.len())
    }

    pub fn item_at(&self, x: f32, y: f32, m: &Metrics) -> Option<usize> {
        self.row_at(x, y, m).filter(|&i| self.items[i].selectable())
    }

    /// Column range (start, len) of the slider bar's interior.
    pub fn slider_bar(&self) -> (usize, usize) {
        (2 + MARK_W + slider_label_w() + 1 + 1, self.bar_w)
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
        let close = self.close_box();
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

        if !self.tabs.is_empty() {
            // A row of tabs, the open one in reverse video, over a rule.
            for col in [0, w - 1] {
                out.push(DrawCmd::Text {
                    col,
                    row: 1,
                    text: side.into(),
                    ink: Ink::Frame,
                });
            }
            let mut col = 2;
            for (i, (label, _)) in self.tabs.iter().enumerate() {
                if i > 0 {
                    out.push(DrawCmd::Text {
                        col: col - 1,
                        row: 1,
                        text: "│".into(),
                        ink: Ink::Frame,
                    });
                }
                let open = i == self.tab;
                if open {
                    out.push(DrawCmd::Highlight {
                        col,
                        row: 1,
                        w: tab_w(label),
                    });
                }
                out.push(DrawCmd::Text {
                    col: col + 1,
                    row: 1,
                    text: (*label).into(),
                    ink: if open { Ink::Hover } else { Ink::Normal },
                });
                col += tab_w(label) + 1;
            }
            out.push(DrawCmd::Text {
                col: 0,
                row: 2,
                text: format!("{left}{}{right}", "─".repeat(inner)),
                ink: Ink::Frame,
            });
        }

        for (i, item) in self.items.iter().enumerate() {
            let row = i + self.header();
            match item {
                Item::Separator => {
                    out.push(DrawCmd::Text {
                        col: 0,
                        row,
                        text: format!("{left}{}{right}", "─".repeat(inner)),
                        ink: Ink::Frame,
                    });
                    continue;
                }
                Item::Section(heading) => {
                    let fill = inner.saturating_sub(heading.chars().count() + 3);
                    out.push(DrawCmd::Text {
                        col: 0,
                        row,
                        text: format!("{left}─ {heading} {}{right}", "─".repeat(fill)),
                        ink: Ink::Frame,
                    });
                    continue;
                }
                _ => {}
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
                Item::Separator | Item::Section(_) => {}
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
    /// Tab and Shift+Tab: the next or previous tab, or item if no tabs.
    NextTab,
    PrevTab,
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
        center(&mut p, m);
        p.move_hover(1);
        Menu {
            panels: vec![p],
            pinned: false,
            ctx,
        }
    }

    /// Asks before quitting ends the `running` programs, each with its tab's
    /// number; `then` goes ahead. Cancel is highlighted.
    pub fn confirm_quit(
        running: &[(usize, String)],
        then: Action,
        ctx: MenuContext,
        m: &Metrics,
        now: Instant,
    ) -> Self {
        let restart = then == Action::RestartNow;
        let (title, go) = if restart {
            ("Restart retroTerm?", "Restart anyway")
        } else {
            ("Quit retroTerm?", "Quit anyway")
        };
        let short = |name: &str| name.chars().take(24).collect::<String>();
        let mut items = Vec::new();
        if let [(_, name)] = running {
            items.push(Item::Text(format!("{} is still running.", short(name))));
        } else {
            items.push(Item::Text("Programs are still running:".into()));
            items.extend(
                running
                    .iter()
                    .take(MAX_RUNNING)
                    .map(|(tab, name)| Item::Text(format!("  Tab {tab}: {}", short(name)))),
            );
            if running.len() > MAX_RUNNING {
                let more = running.len() - MAX_RUNNING;
                items.push(Item::Text(format!("  and {more} more")));
            }
        }
        items.extend([
            Item::Separator,
            action(go, "", then),
            action("Cancel", "", Action::CloseMenu),
        ]);
        let mut p = Panel::new(PanelId::ConfirmQuit, title.into(), items, now);
        center(&mut p, m);
        p.move_hover(-1);
        Menu {
            panels: vec![p],
            pinned: false,
            ctx,
        }
    }

    /// The Settings panel: tabbed, centered in the bounds.
    pub fn settings(ctx: MenuContext, m: &Metrics, now: Instant) -> Self {
        let mut p = Panel::tabbed(PanelId::Settings, &SETTINGS_TABS, &ctx, now);
        center(&mut p, m);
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
            if p.id == PanelId::ConfirmQuit {
                center(p, m);
                continue;
            }
            p.rebuild(&ctx);
            if p.tabs.is_empty() {
                let (x, y) = (p.x, p.y);
                place(p, x, y, m);
            } else {
                // Stays centered when the window changes size.
                center(p, m);
            }
        }
        self.ctx = ctx;
    }

    /// Show tab `tab` of panel `k`, highlighting its first item if asked.
    fn set_tab(&mut self, k: usize, tab: usize, hover_first: bool) {
        self.panels.truncate(k + 1);
        let p = &mut self.panels[k];
        p.tab = tab;
        p.rebuild(&self.ctx);
        p.hover = None;
        if hover_first {
            p.move_hover(1);
        }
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
        if let Some(t) = p.tab_at(x, y, m) {
            if t != p.tab {
                self.set_tab(k, t, false);
            }
            return Click::Consumed;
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
        let p = &self.panels[k];
        if p.tab_at(x, y, m).is_some() && steps != 0 {
            // Scrolling up goes back a tab, like PrevTab.
            let n = p.tabs.len() as i32;
            let t = (p.tab as i32 - steps.signum()).rem_euclid(n) as usize;
            self.set_tab(k, t, false);
            return None;
        }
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
            Key::NextTab | Key::PrevTab => {
                let d = if key == Key::NextTab { 1 } else { -1 };
                let top = self.top();
                if top.tabs.is_empty() {
                    self.top_mut().move_hover(d);
                } else {
                    let t = (top.tab as i32 + d).rem_euclid(top.tabs.len() as i32);
                    self.set_tab(depth, t as usize, true);
                }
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

/// Center a panel in the bounds.
fn center(p: &mut Panel, m: &Metrics) {
    let (w, h) = p.size_px(m);
    let [x0, y0, x1, y1] = m.bounds;
    place(p, (x0 + x1 - w) / 2.0, (y0 + y1 - h) / 2.0, m);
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

    /// Texture-y of the middle of item `i` of panel `p`.
    fn row_y(p: &Panel, i: usize) -> f32 {
        p.y + (i + p.header()) as f32 * M.cell_h + 0.5 * M.cell_h
    }

    /// Texture-px point inside item `i` of panel `p`.
    fn at(p: &Panel, i: usize) -> (f32, f32) {
        (p.x + 4.0 * M.cell_w, row_y(p, i))
    }

    /// Texture-px point on tab `t` of panel `p`.
    fn tab_px(p: &Panel, t: usize) -> (f32, f32) {
        let col = 2 + p.tabs[..t].iter().map(|(l, _)| tab_w(l) + 1).sum::<usize>() + 1;
        (p.x + col as f32 * M.cell_w, p.y + 1.5 * M.cell_h)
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

    const PANELS: [PanelId; 12] = [
        PanelId::Root,
        PanelId::Settings,
        PanelId::Phosphor,
        PanelId::Effects,
        PanelId::Tube,
        PanelId::Monitor,
        PanelId::TextMode,
        PanelId::Presets,
        PanelId::Monitors,
        PanelId::Screen,
        PanelId::Sound,
        PanelId::Help,
    ];

    /// The Settings panel on each of its tabs.
    fn settings_pages() -> Vec<Panel> {
        (0..SETTINGS_TABS.len())
            .map(|t| {
                let mut s = Menu::settings(ctx(), &M, Instant::now());
                s.set_tab(0, t, false);
                s.panels.remove(0)
            })
            .collect()
    }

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
        let plain = PANELS.map(|id| {
            let (title, items) = build(id, &ctx());
            Panel::new(id, title, items, now)
        });
        for p in plain.into_iter().chain(settings_pages()) {
            let id = (p.id, p.tab);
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
        for p in settings_pages() {
            let mut acc: Vec<char> = p.accel.iter().flatten().map(|&(_, c)| c).collect();
            let n = acc.len();
            acc.sort();
            acc.dedup();
            assert_eq!(acc.len(), n, "tab {}", p.tab);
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
    fn settings_is_centered_and_switches_tabs() {
        let now = Instant::now();
        let mut s = Menu::settings(ctx(), &M, now);
        let p = s.top();
        let (w, h) = p.size_px(&M);
        assert!((p.x + w / 2.0 - 800.0).abs() <= M.cell_w);
        assert!((p.y + h / 2.0 - 450.0).abs() <= M.cell_h);
        assert!(row_text(p, 1).contains("│ Effects │"), "{}", row_text(p, 1));
        assert!(row_text(p, 2).starts_with('╟'));
        let (x, y, size) = (p.x, p.y, (p.width, p.height()));
        // Clicking a tab shows its page in the same place and size.
        let (tx, ty) = tab_px(p, 1);
        assert_eq!(s.click(tx, ty, &M, now), Click::Consumed);
        assert_eq!(s.top().tab, 1);
        assert!(matches!(
            s.top().items[0],
            Item::Slider {
                param: Param::Curvature,
                ..
            }
        ));
        assert_eq!((s.top().x, s.top().y), (x, y));
        assert_eq!((s.top().width, s.top().height()), size);
        // Tab and Shift+Tab step through the tabs, wrapping around.
        s.key(Key::NextTab, &M, now);
        assert_eq!(SETTINGS_TABS[s.top().tab].1, PanelId::Tube);
        // The masks are off on amber, so the first tube shape is highlighted.
        assert_eq!(s.top().hover, Some(4));
        s.key(Key::PrevTab, &M, now);
        s.key(Key::PrevTab, &M, now);
        s.key(Key::PrevTab, &M, now);
        assert_eq!(s.top().tab, SETTINGS_TABS.len() - 1);
        // Scrolling over the tabs moves between them too.
        let (tx, ty) = tab_px(s.top(), 0);
        assert_eq!(s.wheel(tx, ty, -1, &M), None);
        assert_eq!(s.top().tab, 0);
        // Clicking elsewhere only takes the keyboard away.
        assert_eq!(s.click(5.0, 5.0, &M, now), Click::Outside);
        s.set_active(false);
        assert!(!s.active());
        assert!(row_text(s.top(), 0).starts_with('┌'));
        s.refresh(ctx(), &M);
        assert!(!s.active());
    }

    #[test]
    fn settings_fits_an_80_by_24_terminal() {
        for p in settings_pages() {
            assert!(
                p.width <= 80 && p.height() <= 24,
                "{} x {}",
                p.width,
                p.height()
            );
        }
    }

    #[test]
    fn sections_head_groups() {
        let (_, items) = build(PanelId::Monitor, &ctx());
        let p = Panel::new(PanelId::Monitor, "Monitor".into(), items, Instant::now());
        let i = p.items.iter().position(|it| *it == Item::Section("Signal"));
        let row = row_text(&p, i.unwrap() + 1);
        assert!(
            row.starts_with("╟─ Signal ─") && row.ends_with('╢'),
            "{row}"
        );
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
        menu.key(Key::NextTab, &M, now);
        assert_eq!(SETTINGS_TABS[menu.top().tab].1, PanelId::Effects);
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
        let y = row_y(eff, 1); // Scanlines
        match menu.click(x, y, &M, now) {
            Click::Action(Action::SetParam(Param::Scanlines, v)) => assert!((v - 1.0).abs() < 1e-6),
            other => panic!("unexpected {other:?}"),
        }
        let (wx, wy) = at(menu.top(), 1);
        assert!(matches!(
            menu.wheel(wx, wy, -1, &M),
            Some(Action::SetParam(Param::Scanlines, _))
        ));
    }

    #[test]
    fn drag_only_moves_sliders() {
        let now = Instant::now();
        let mut menu = Menu::settings(ctx(), &M, now);
        menu.key(Key::NextTab, &M, now);
        let eff = menu.top();
        let (start, _) = eff.slider_bar();
        let y = row_y(eff, 1);
        let x = eff.x + start as f32 * M.cell_w; // left end of the bar
        assert_eq!(
            menu.drag(x, y, &M),
            Some(Action::SetParam(Param::Scanlines, 0.0))
        );
        // Over a toggle row nothing happens.
        let y = row_y(menu.top(), menu.top().items.len() - 1);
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
        menu.key(Key::NextTab, &M, now);
        let mut c = ctx();
        c.crt.scanlines = 1.0;
        menu.refresh(c, &M);
        assert!(matches!(menu.top().items[1], Item::Slider { value, .. } if value == 1.0));
        assert_eq!(menu.top().tab, 1);
    }

    #[test]
    fn quit_warning_lists_programs_and_defaults_to_cancel() {
        let now = Instant::now();
        let one = [(1, "vim".to_string())];
        let mut menu = Menu::confirm_quit(&one, Action::QuitNow, ctx(), &M, now);
        assert!(row_text(menu.top(), 1).contains("vim is still running."));
        // An update event refreshes the open menu; the warning must survive.
        menu.refresh(ctx(), &M);
        assert!(row_text(menu.top(), 1).contains("vim is still running."));
        assert_eq!(menu.key(Key::Enter, &M, now), Some(Action::CloseMenu));
        assert_eq!(menu.key(Key::Escape, &M, now), Some(Action::CloseMenu));
        menu.key(Key::Up, &M, now);
        assert_eq!(menu.key(Key::Enter, &M, now), Some(Action::QuitNow));

        let many: Vec<_> = (1..=8).map(|i| (i, "x".repeat(100))).collect();
        let menu = Menu::confirm_quit(&many, Action::RestartNow, ctx(), &M, now);
        let p = menu.top();
        assert!(row_text(p, 2).contains("Tab 1: xxx"));
        assert!(row_text(p, 2 + MAX_RUNNING).contains("and 3 more"));
        assert!(p.width <= 40);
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
