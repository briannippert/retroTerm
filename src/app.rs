//! Window, event handling and frame orchestration.

mod workspace;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::search::Match;
use alacritty_terminal::term::{TermMode, point_to_viewport, viewport_to_point};
use anyhow::{Context, Result};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{
    ElementState, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Fullscreen, Window, WindowId};

use crate::burn::{self, BurnIn};
use crate::config::{
    self, Config, CrtConfig, Look, MaskType, Param, Persisted, Phosphor, SaverKind,
    ScreensaverConfig, ShellConfig, SoundConfig, TubeShape,
};
use crate::input::{self, Mods, encode_key, encode_mouse, encode_paste, mouse_btn};
use crate::menu::{self, Action, Click, Menu, MenuContext, Metrics, Toast, UpdateStatus};
use crate::prompt::NamePrompt;
use crate::render::atlas::FontRaster;
use crate::render::crt::{CrtUniforms, MAX_SWATCHES, PersistUniforms};
use crate::render::grid::{self, CursorStyle, Marks, Palette};
use crate::render::{Geometry, Layout, OVERSCAN, Renderer, crt_map};
use crate::room::{self, CamStatus, Room, Webcam};
use crate::saver::Saver;
use crate::search::{self, LinkFinder, Search};
use crate::session::{Session, SessionOptions, TabId, TermSize, UserEvent};
use crate::sound::{self, Audio, Sound};
use crate::tabs::{self, Hit};
use crate::update;

const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const BLINK: Duration = Duration::from_millis(530);
/// How long settings must sit unchanged before they're saved.
const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);
const POWER_ON_SECS: f32 = 0.9;
pub(crate) const POWER_OFF_SECS: f32 = 0.75;
/// Tube corner radius, as a fraction of the window's shorter side.
const TUBE_CORNER: f32 = 0.04;
/// How often a hidden window still wakes for timers (config reload, saver).
const HIDDEN_WAKE: Duration = Duration::from_millis(750);
/// Keep animating this long after output so persistence trails can fade.
const SETTLE: Duration = Duration::from_millis(600);

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Beam (scale x, scale y, flash) while the tube warms up.
pub fn power_on_curve(t: f32) -> [f32; 3] {
    const LINE: f32 = 0.004;
    if t < 0.18 {
        [ease(t / 0.18).max(LINE), LINE, 1.0]
    } else if t < 0.6 {
        let p = ease((t - 0.18) / 0.42);
        [1.0, LINE + (1.0 - LINE) * p, 1.0 - p]
    } else {
        [1.0, 1.0, 0.0]
    }
}

/// Beam while switching off; `None` once the dot has faded.
pub fn power_off_curve(t: f32) -> Option<[f32; 3]> {
    const LINE: f32 = 0.004;
    if t < 0.22 {
        let p = ease(t / 0.22);
        Some([1.0, 1.0 - (1.0 - LINE) * p, p])
    } else if t < 0.45 {
        let p = ease((t - 0.22) / 0.23);
        Some([1.0 - (1.0 - LINE) * p, LINE, 1.0])
    } else if t < POWER_OFF_SECS {
        Some([LINE, LINE, 1.0 - (t - 0.45) / (POWER_OFF_SECS - 0.45)])
    } else {
        None
    }
}

/// Window icon for X11 (Wayland takes it from the .desktop file).
fn window_icon() -> Option<winit::window::Icon> {
    const PNG: &[u8] = include_bytes!("../packaging/icons/retroterm-64.png");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(PNG));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    winit::window::Icon::from_rgba(buf, info.width, info.height).ok()
}

pub struct App {
    cfg: Config,
    /// `-e PROGRAM`: runs in the first tab instead of the shell.
    first_command: Option<ShellConfig>,
    config_path: Option<std::path::PathBuf>,
    proxy: EventLoopProxy<UserEvent>,
    state: Option<State>,
    pub error: Option<anyhow::Error>,
}

/// One shell in its own tab. All tabs share the window's grid size.
struct Tab {
    id: TabId,
    session: Session,
    /// Set by the shell (OSC 0/2); None shows the program name.
    title: Option<String>,
    default_title: String,
    /// Bell rang while the tab was in the background.
    bell: bool,
}

impl Tab {
    fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.default_title)
    }
}

/// Ctrl+Shift+1..9 (Cmd+1..9 on macOS): the tab index for a digit key.
fn tab_digit(code: KeyCode) -> Option<usize> {
    const DIGITS: [KeyCode; 9] = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
    ];
    DIGITS.iter().position(|&d| d == code)
}

/// Tab label for a shell config: the program's file name, or "shell".
fn program_name(shell: &ShellConfig) -> String {
    shell
        .program
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "shell".into())
}

/// What a built picture depends on besides the changes `damage` reports.
#[derive(Clone, Copy, PartialEq)]
struct PictureKey {
    /// The blinking cursor is showing.
    blink: bool,
    /// Glyph atlas generation.
    atlas: u64,
    /// The CRT pass draws the cursor.
    overlay: bool,
}

#[derive(Default)]
struct Picture {
    cells: grid::FrameCells,
    swatches: Vec<[f32; 4]>,
    level: f32,
    /// None: something changed, so rebuild.
    key: Option<PictureKey>,
}

impl Picture {
    fn reusable(&self, now: PictureKey, dynamic: bool) -> bool {
        !dynamic
            && self.key.is_some_and(|k| {
                k.atlas == now.atlas
                    && k.overlay == now.overlay
                    && (k.blink == now.blink || !self.cells.cursor)
            })
    }
}

struct State {
    panes: Option<[usize; 2]>,
    workspace: Option<std::path::PathBuf>,
    picker: Option<crate::commands::Picker>,
    bindings: std::collections::BTreeMap<String, String>,
    disk: Option<String>,
    poll_at: Instant,
    performance: config::Performance,
    search_due: Option<Instant>,
    window: Arc<Window>,
    renderer: Renderer,
    tabs: Vec<Tab>,
    active: usize,
    next_tab_id: TabId,
    /// What new tabs run, and how much scrollback they keep.
    shell: ShellConfig,
    scrollback: usize,
    proxy: EventLoopProxy<UserEvent>,
    /// The whole text area; the tab bar takes its top row.
    screen: Layout,
    /// The terminal grid: `screen` minus the tab bar, when it's shown.
    layout: Layout,
    palette: Palette,
    crt: CrtConfig,
    sound: SoundConfig,
    screensaver: ScreensaverConfig,
    looks: Vec<Look>,
    /// Running screensaver, its start, and the mouse position then.
    saver: Option<(Saver, Instant, PhysicalPosition<f64>)>,
    /// Last keyboard or mouse input, for the screensaver's idle timer.
    last_input: Instant,
    burn: BurnIn,
    burn_at: Instant,
    degauss_at: Option<Instant>,
    audio: Audio,
    /// Rotates through the key-click variants.
    click_variant: u8,
    font_px: f32,
    scale: f32,
    mods: ModifiersState,
    focused: bool,
    mouse: PhysicalPosition<f64>,
    selecting: bool,
    menu: Option<Menu>,
    /// The Settings panel. Unlike the menu it stays open while the
    /// terminal is used, until it is closed.
    settings: Option<Menu>,
    /// The link the menu was opened on (for Open/Copy link).
    menu_link: Option<String>,
    /// Find bar, while open.
    search: Option<Search>,
    /// Name bar for saving or renaming a look, while open.
    name_prompt: Option<NamePrompt>,
    links: LinkFinder,
    /// Link under the mouse while Ctrl is held: underlined, Ctrl+click opens.
    hover_link: Option<(Match, String)>,
    /// Left button held on a menu slider: dragging adjusts it.
    menu_drag: bool,
    /// The same for a slider in the Settings panel.
    settings_drag: bool,
    toast: Option<Toast>,
    /// Where "Save settings" writes.
    config_path: Option<std::path::PathBuf>,
    /// The look and window size as of startup or the last save; on exit,
    /// anything that differs is written back so the next launch resumes it.
    saved: Persisted,
    /// When settings first differed from `saved`; autosave runs shortly after.
    unsaved_since: Option<Instant>,
    /// The unsaved settings `unsaved_since` refers to.
    pending: Option<Persisted>,
    swallow_release: bool,
    click_count: u8,
    last_click: Option<(Instant, (usize, usize))>,
    held_button: Option<u8>,
    last_report_cell: Option<(usize, usize)>,
    scroll_acc: f64,
    clipboard: Option<arboard::Clipboard>,
    start: Instant,
    last_frame: Instant,
    /// Frames drawn, for the beam simulation's subframe.
    frames: u64,
    last_damage: Instant,
    /// The last picture built, reused until something in it changes.
    picture: Picture,
    /// The window system says the window is completely covered.
    occluded: bool,
    blink_epoch: Instant,
    power_on_at: Option<Instant>,
    power_off_at: Option<Instant>,
    bell_at: Option<Instant>,
    exit_now: bool,
    /// RETROTERM_SCREENSHOT: (when, path) to capture one frame then quit.
    screenshot: Option<(Instant, std::path::PathBuf)>,
    /// Started for a screenshot: stays set after the capture, so the run
    /// never saves settings, plays sound or starts the screensaver.
    screenshot_run: bool,
    /// RETROTERM_BENCH: frame-time benchmark, then exit.
    bench: Option<Bench>,
    /// When the tube was switched on, while it's still warming up.
    warm_at: Option<Instant>,
    /// The last video-mode change (text size, text mode, fullscreen, window
    /// size), while the picture is still re-syncing.
    mode_switch_at: Option<Instant>,
    /// A window resize in progress; the mode switch comes when it settles.
    resize_at: Option<Instant>,
    webcam: Option<Webcam>,
    /// The "waiting for camera permission" message was shown.
    cam_prompt_shown: bool,
    /// Webcam frames used so far (the first is shown straight away).
    cam_frames: u32,
    /// The room image on the glass now.
    room: Room,
    /// The room's average color (linear), for light on the glass.
    room_avg: [f32; 3],
    /// Picture level last frame, and the last static tick.
    picture_level: f32,
    tick_at: Instant,
    /// The updater's state, and the newer release once one is found.
    update: UpdateStatus,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    update_release: Option<update::Release>,
}

/// Warm-up time constant: most of the drift is over in ~15 s.
const WARM_TAU: f32 = 6.0;
/// How long a mode switch takes: blank, roll and lock.
const MODE_SWITCH_SECS: f32 = 1.2;
/// A resize counts as done when no new size came for this long.
const RESIZE_SETTLE: Duration = Duration::from_millis(250);
/// No mode switches this soon after startup (the first resize events).
const STARTUP_QUIET: Duration = Duration::from_secs(2);

impl App {
    pub fn new(
        cfg: Config,
        first_command: Option<ShellConfig>,
        config_path: Option<std::path::PathBuf>,
        proxy: EventLoopProxy<UserEvent>,
    ) -> Self {
        App {
            cfg,
            first_command,
            config_path,
            proxy,
            state: None,
            error: None,
        }
    }

    fn init(&self, event_loop: &ActiveEventLoop) -> Result<State> {
        let font_path = self
            .cfg
            .font
            .resolve_path()
            .context("no usable font found; set [font] path in the config")?;
        log::info!("font: {}", font_path.display());
        let fallbacks = self.cfg.font.resolve_fallbacks();
        let mut raster = FontRaster::new(&font_path, &fallbacks, self.cfg.font.size)?;

        let (w, h) = Layout::window_size_for(
            self.cfg.window.columns,
            self.cfg.window.rows,
            raster.cell_w,
            raster.cell_h,
        );
        #[allow(unused_mut)]
        let mut attrs = Window::default_attributes()
            .with_title("retroTerm")
            .with_inner_size(LogicalSize::new(w, h))
            .with_min_inner_size(LogicalSize::new(240, 160))
            .with_window_icon(window_icon());
        #[cfg(target_os = "linux")]
        {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attrs = attrs.with_name("retroterm", "retroterm");
        }
        let window = Arc::new(event_loop.create_window(attrs)?);

        let scale = window.scale_factor() as f32;
        if (scale - 1.0).abs() > f32::EPSILON {
            raster.set_size(self.cfg.font.size * scale);
        }
        let renderer = pollster::block_on(Renderer::new(window.clone(), raster))?;
        let (pw, ph) = renderer.size();
        let layout = Layout::new(
            pw,
            ph,
            renderer.raster.cell_w,
            renderer.raster.cell_h,
            false,
        );
        let clipboard = arboard::Clipboard::new()
            .map_err(|e| log::warn!("clipboard unavailable: {e}"))
            .ok();

        let now = Instant::now();
        window.request_redraw();
        let mut st = State {
            panes: None,
            workspace: self
                .config_path
                .as_ref()
                .filter(|_| {
                    self.cfg.restore_session
                        && self.first_command.is_none()
                        && std::env::var_os("RETROTERM_SCREENSHOT").is_none()
                        && std::env::var_os("RETROTERM_BENCH").is_none()
                })
                .map(|p| p.with_extension("session.toml")),
            picker: None,
            bindings: self.cfg.bindings.clone(),
            disk: self
                .config_path
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok()),
            poll_at: now,
            performance: self.cfg.performance,
            search_due: None,
            window,
            renderer,
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 0,
            shell: self.cfg.shell.clone(),
            scrollback: self.cfg.scrollback.0,
            proxy: self.proxy.clone(),
            screen: layout,
            layout,
            palette: Palette::default(),
            crt: self.cfg.crt.clone(),
            sound: self.cfg.sound.clone(),
            screensaver: self.cfg.screensaver.clone(),
            looks: self.cfg.looks.clone(),
            saver: None,
            last_input: now,
            burn: BurnIn::new(),
            burn_at: now,
            degauss_at: None,
            audio: Audio::new(),
            click_variant: 0,
            font_px: self.cfg.font.size,
            scale,
            mods: ModifiersState::empty(),
            focused: true,
            mouse: PhysicalPosition::new(0.0, 0.0),
            selecting: false,
            menu: None,
            settings: None,
            menu_link: None,
            search: None,
            name_prompt: None,
            links: LinkFinder::new(),
            hover_link: None,
            menu_drag: false,
            settings_drag: false,
            toast: None,
            config_path: self.config_path.clone(),
            saved: Persisted::from_config(&self.cfg),
            unsaved_since: None,
            pending: None,
            swallow_release: false,
            click_count: 0,
            last_click: None,
            held_button: None,
            last_report_cell: None,
            scroll_acc: 0.0,
            clipboard,
            start: now,
            last_frame: now,
            frames: 0,
            last_damage: now,
            picture: Picture::default(),
            occluded: false,
            blink_epoch: now,
            power_on_at: (self.cfg.crt.power_on && self.cfg.crt.enabled).then_some(now),
            power_off_at: None,
            bell_at: None,
            exit_now: false,
            screenshot_run: std::env::var_os("RETROTERM_SCREENSHOT").is_some(),
            bench: Bench::from_env(now),
            warm_at: (self.cfg.crt.enabled && self.cfg.crt.warm_up).then_some(now),
            mode_switch_at: None,
            resize_at: None,
            webcam: None,
            cam_prompt_shown: false,
            cam_frames: 0,
            room: Room::stand_in(),
            room_avg: [0.0; 3],
            picture_level: 0.0,
            tick_at: now,
            update: UpdateStatus::Idle,
            cancel: Arc::default(),
            update_release: None,
            screenshot: std::env::var_os("RETROTERM_SCREENSHOT").map(|p| {
                let delay = std::env::var("RETROTERM_SCREENSHOT_DELAY")
                    .ok()
                    .and_then(|d| d.parse::<f32>().ok())
                    .unwrap_or(2.5);
                (now + Duration::from_secs_f32(delay), p.into())
            }),
        };
        let first = self
            .first_command
            .as_ref()
            .unwrap_or(&self.cfg.shell)
            .clone();
        if let Err(e) = st.restore_workspace() {
            log::warn!("restore: {e:#}");
            st.toast(format!("Restore failed: {e}"));
        }
        if st.tabs.is_empty() {
            st.spawn_tab(&first, None)?;
        }
        st.set_room(Room::stand_in());
        st.renderer.raster.set_text_mode(st.crt.text_mode);
        st.relayout();
        if st.power_on_at.is_some() {
            st.play(Sound::PowerOn);
        }
        update::clean_up();
        if self.cfg.update.check && !st.screenshot_run && st.bench.is_none() && update::check_due()
        {
            st.check_update(false);
        }
        Ok(st)
    }
}

impl State {
    fn relayout(&mut self) {
        let (w, h) = self.renderer.size();
        let screen = Layout::new(
            w,
            h,
            self.renderer.raster.cell_w,
            self.renderer.raster.cell_h,
            self.is_fullscreen(),
        );
        let mut layout = screen;
        if self.show_tab_bar() && screen.rows > 1 {
            layout.origin_y += screen.cell_h;
            layout.rows -= 1;
        }
        if let Some([_, right]) = self.panes
            && screen.cols >= 5
        {
            layout.cols = (screen.cols - 1) / 2;
            if self.active == right {
                layout.origin_x += (screen.cols - layout.cols) as f32 * layout.cell_w;
            }
        }
        let grid_changed = (layout.cols, layout.rows) != (self.layout.cols, self.layout.rows)
            || layout.cell_w != self.layout.cell_w
            || layout.cell_h != self.layout.cell_h;
        self.screen = screen;
        self.layout = layout;
        if grid_changed {
            if let Some(s) = &mut self.search {
                s.invalidate();
                s.current = None;
            }
            for tab in &self.tabs {
                tab.session
                    .resize(self.term_size(), (layout.cell_w, layout.cell_h));
            }
        }
        self.damage();
    }

    fn term_size(&self) -> TermSize {
        TermSize {
            columns: self.layout.cols,
            lines: self.layout.rows,
        }
    }

    // ------------------------------------------------------------ tabs

    fn session(&self) -> &Session {
        &self.tabs[self.active].session
    }

    fn show_tab_bar(&self) -> bool {
        self.tabs.len() > 1
    }

    /// Start a shell in a new tab (at the end) and switch to it.
    fn spawn_tab(&mut self, shell: &ShellConfig, cwd: Option<std::path::PathBuf>) -> Result<()> {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let session = Session::new(
            id,
            SessionOptions {
                shell,
                scrollback: self.scrollback,
                working_directory: cwd,
            },
            self.term_size(),
            (self.layout.cell_w, self.layout.cell_h),
            self.proxy.clone(),
        )?;
        self.tabs.push(Tab {
            id,
            session,
            title: None,
            default_title: program_name(shell),
            bell: false,
        });
        // The tab bar may have just appeared, shrinking every tab's grid.
        self.relayout();
        self.switch_tab(self.tabs.len() - 1);
        Ok(())
    }

    fn new_tab(&mut self) {
        let cwd = self.session().cwd();
        let shell = self.shell.clone();
        if let Err(e) = self.spawn_tab(&shell, cwd) {
            log::error!("new tab: {e:#}");
            self.toast(format!("New tab failed: {e}"));
        }
    }

    /// Close tab `i`, ending its shell. Closing the last tab quits.
    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            self.begin_power_off();
            return;
        }
        if i == self.active {
            self.close_search();
        }
        // Dropping the session hangs up its shell.
        self.tabs.remove(i);
        if let Some(pair) = self.panes {
            self.panes = if pair.contains(&i) {
                None
            } else {
                Some(pair.map(|k| if k > i { k - 1 } else { k }))
            };
        }
        if i < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.tab_switched();
        self.relayout();
    }

    fn switch_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if i != self.active {
            self.close_search();
            self.send_focus(false);
            self.active = i;
            self.send_focus(self.focused);
        }
        self.tab_switched();
    }

    /// Reset per-tab interaction state after the active tab changes.
    fn tab_switched(&mut self) {
        if let Some([l, r]) = self.panes {
            if self.active != l && self.active != r {
                self.panes = Some([l, self.active]);
            }
            self.relayout();
        }
        self.tabs[self.active].bell = false;
        self.search_due = None;
        self.search = None;
        self.set_hover_link(None);
        self.selecting = false;
        self.held_button = None;
        self.last_report_cell = None;
        self.scroll_acc = 0.0;
        self.update_window_title();
        self.damage();
    }

    fn cycle_tab(&mut self, step: isize) {
        let n = self.tabs.len() as isize;
        self.switch_tab((self.active as isize + step).rem_euclid(n) as usize);
    }

    fn update_window_title(&self) {
        let tab = &self.tabs[self.active];
        match &tab.title {
            Some(t) => self.window.set_title(t),
            None if self.tabs.len() > 1 => self
                .window
                .set_title(&format!("retroTerm - {}", tab.default_title)),
            None => self.window.set_title("retroTerm"),
        }
    }

    /// Focus in/out report (CSI I / CSI O) for apps that asked for them.
    fn send_focus(&self, focused: bool) {
        let session = self.session();
        if session.term.lock().mode().contains(TermMode::FOCUS_IN_OUT) {
            session.write(if focused {
                &b"\x1b[I"[..]
            } else {
                &b"\x1b[O"[..]
            });
        }
    }

    fn tab_bar(&self) -> tabs::Bar {
        let titles: Vec<String> = self
            .tabs
            .iter()
            .map(|t| {
                if t.bell {
                    format!("\u{266A}{}", t.title())
                } else {
                    t.title().to_string()
                }
            })
            .collect();
        let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
        tabs::layout(&refs, self.screen.cols)
    }

    /// What the mouse is over in the tab bar, if it's over the bar.
    fn tab_bar_hit(&self) -> Option<Hit> {
        if !self.show_tab_bar() {
            return None;
        }
        let (x, y) = self.mouse_tex_px();
        let s = &self.screen;
        if y < s.origin_y || y >= s.origin_y + s.cell_h || x < s.origin_x {
            return None;
        }
        let col = ((x - s.origin_x) / s.cell_w) as usize;
        if col >= s.cols {
            return None;
        }
        self.tab_bar().hit(col)
    }

    fn set_font_px(&mut self, px: f32) {
        self.font_px = px.clamp(8.0, 96.0);
        self.renderer.raster.set_size(self.font_px * self.scale);
        self.relayout();
        self.mode_switch();
    }

    /// The monitor changes video mode: a relay clicks, the picture blanks
    /// and then rolls into place.
    fn mode_switch(&mut self) {
        let now = Instant::now();
        if !self.crt.mode_switch
            || !self.crt.enabled
            || self.screenshot_run
            || now - self.start < STARTUP_QUIET
            || self.power_off_at.is_some()
        {
            return;
        }
        // Several changes in a row: one clunk, the blank just restarts.
        let recent = self
            .mode_switch_at
            .is_some_and(|t| now - t < Duration::from_millis(500));
        if !recent {
            self.play(Sound::Relay);
        }
        self.mode_switch_at = Some(now);
        self.damage();
    }

    fn set_room(&mut self, room: Room) {
        self.renderer.set_room(&room.rgba);
        self.room_avg = room.avg;
        self.room = room;
    }

    /// Keep the glyph rasterizer and the webcam in step with the settings,
    /// whichever way they changed (menu, preset, reset).
    fn sync_switches(&mut self) {
        let mode = self.crt.text_mode;
        if self.renderer.raster.text_mode() != mode {
            self.renderer.raster.set_text_mode(mode);
            self.mode_switch();
            self.damage();
        }
        let want_cam = self.crt.webcam && self.crt.enabled && !self.screenshot_run;
        match (&self.webcam, want_cam) {
            (None, true) if let Some(why) = room::unavailable_reason() => {
                self.crt.webcam = false;
                self.toast(format!("Can't use the webcam: {why}"));
            }
            (None, true) => {
                self.webcam = Some(Webcam::start());
                self.cam_frames = 0;
                self.cam_prompt_shown = false;
                if self.crt.room_light <= 0.0 {
                    self.crt.room_light = 0.4;
                }
                self.toast("Webcam on: only a tiny, blurred view is used".into());
            }
            (Some(_), false) => {
                self.webcam = None;
                self.set_room(Room::stand_in());
                self.damage();
            }
            _ => {}
        }
        if let Some(cam) = &self.webcam {
            let status = cam.status();
            if status == CamStatus::AwaitingPermission && !self.cam_prompt_shown {
                self.cam_prompt_shown = true;
                self.toast("Waiting for camera permission: answer the macOS prompt".into());
            } else if let CamStatus::Failed(e) = status {
                self.webcam = None;
                self.crt.webcam = false;
                self.set_room(Room::stand_in());
                self.toast(format!("Webcam unavailable: {e}"));
            } else if let Some(room) = cam.take() {
                // Blend toward the new view over a second or so.
                let mut shown = self.room.clone();
                shown.blend_toward(&room, if self.cam_frames == 0 { 1.0 } else { 0.25 });
                self.cam_frames += 1;
                self.set_room(shown);
                self.damage();
            }
        }
    }

    /// Something visible changed: rebuild the picture and redraw.
    fn damage(&mut self) {
        self.picture.key = None;
        self.last_damage = Instant::now();
        self.window.request_redraw();
    }

    fn begin_power_off(&mut self) {
        if self.power_off_at.is_some() {
            self.exit_now = true;
        } else if self.crt.enabled && self.crt.power_on {
            self.power_off_at = Some(Instant::now());
            self.play(Sound::PowerOff);
            self.window.request_redraw();
        } else {
            self.exit_now = true;
        }
    }

    fn continuous(&self) -> bool {
        match self.performance {
            config::Performance::Battery => false,
            config::Performance::Balanced => {
                self.crt.animate && self.last_damage.elapsed() < Duration::from_secs(2)
            }
            config::Performance::Authentic => self.crt.animate,
            config::Performance::Maximum => true,
        }
    }

    fn animating(&self) -> bool {
        let now = Instant::now();
        (self.crt.enabled && self.continuous())
            || self.search.as_ref().is_some_and(Search::counting)
            || self.beam_subframes() >= 2
            || self
                .power_on_at
                .is_some_and(|t| now - t < Duration::from_secs_f32(POWER_ON_SECS))
            || self.power_off_at.is_some()
            || self
                .bell_at
                .is_some_and(|t| now - t < Duration::from_millis(300))
            || now - self.last_damage < SETTLE
            || self.screenshot.is_some()
            || self.bench.is_some()
            || self.toast.is_some()
            || self.menu.as_ref().is_some_and(|m| m.animating(now))
            || self.settings.as_ref().is_some_and(|m| m.animating(now))
            || self.degauss_at.is_some()
            || self.saver.as_ref().is_some_and(|(s, ..)| s.animated())
            || (self.crt.enabled && self.crt.warm_up && self.warm_at.is_some())
            || self.mode_switch_at.is_some()
            || self.resize_at.is_some()
    }

    // ------------------------------------------------------------ clipboard

    fn copy(&mut self) {
        let text = self.session().term.lock().selection_to_string();
        if let (Some(text), Some(cb)) = (text.filter(|t| !t.is_empty()), self.clipboard.as_mut())
            && let Err(e) = cb.set_text(text)
        {
            log::warn!("copy failed: {e}");
        }
    }

    fn paste(&mut self) {
        let Some(text) = self.clipboard.as_mut().and_then(|cb| cb.get_text().ok()) else {
            return;
        };
        let bracketed = self
            .session()
            .term
            .lock()
            .mode()
            .contains(TermMode::BRACKETED_PASTE);
        self.session().write(encode_paste(&text, bracketed));
    }

    // ------------------------------------------------------------ keyboard

    fn on_key(&mut self, ev: &KeyEvent) {
        if ev.state != ElementState::Pressed {
            return;
        }
        if self.user_input() {
            return;
        }
        let m = self.mods;

        if self.picker.is_some() {
            self.picker_key(ev);
            return;
        }
        if self.menu.is_some() {
            let key = menu_key(&ev.logical_key, m);
            let toggle = input::is_hotkey(m) && ev.physical_key == PhysicalKey::Code(KeyCode::KeyM);
            if toggle {
                self.close_menu();
            } else if let Some(key) = key {
                let metrics = self.menu_metrics();
                let action = self
                    .menu
                    .as_mut()
                    .and_then(|menu| menu.key(key, &metrics, Instant::now()));
                if let Some(action) = action {
                    self.menu_action(action);
                }
                self.damage();
            }
            return;
        }

        if self.search.is_some() {
            self.search_key(ev);
            return;
        }

        if self.name_prompt.is_some() {
            self.name_key(ev);
            return;
        }

        // Shortcuts still work while the Settings panel has the keyboard.
        if self.settings.as_ref().is_some_and(Menu::active)
            && !(m.control_key() || m.alt_key() || m.super_key())
            && ev.logical_key != Key::Named(NamedKey::ContextMenu)
            && let Some(key) = menu_key(&ev.logical_key, m)
        {
            let metrics = self.menu_metrics();
            let action = self
                .settings
                .as_mut()
                .and_then(|s| s.key(key, &metrics, Instant::now()));
            if let Some(action) = action {
                self.settings_action(action);
            }
            self.damage();
            return;
        }

        if !self.bindings.is_empty()
            && let PhysicalKey::Code(code) = ev.physical_key
            && let Some(action) = self.shortcut(code)
        {
            if !ev.repeat {
                self.perform(action);
            }
            return;
        }
        if matches!(ev.logical_key, Key::Named(NamedKey::ContextMenu))
            || (input::is_hotkey(m) && ev.physical_key == PhysicalKey::Code(KeyCode::KeyM))
        {
            self.open_menu_at_cursor();
            return;
        }

        if input::is_hotkey(m)
            && let PhysicalKey::Code(code) = ev.physical_key
        {
            let action = match code {
                KeyCode::KeyK => Some(Action::Palette),
                KeyCode::KeyL if ev.repeat => return,
                KeyCode::KeyL => Some(Action::Split),
                KeyCode::KeyC => Some(Action::Copy),
                KeyCode::KeyV => Some(Action::Paste),
                KeyCode::KeyP => Some(Action::Phosphor(self.crt.phosphor.next())),
                KeyCode::KeyE => Some(Action::ToggleEffects),
                KeyCode::Equal | KeyCode::NumpadAdd => Some(Action::FontLarger),
                KeyCode::Minus | KeyCode::NumpadSubtract => Some(Action::FontSmaller),
                KeyCode::Digit0 => Some(Action::FontReset),
                KeyCode::KeyT => Some(Action::NewTab),
                KeyCode::KeyW => Some(Action::CloseTab),
                KeyCode::KeyF => Some(Action::Find),
                KeyCode::KeyD => Some(Action::Degauss),
                // Cmd+Shift+[ / ]: the usual macOS previous / next tab.
                KeyCode::BracketLeft if input::MAC => Some(Action::PrevTab),
                KeyCode::BracketRight if input::MAC => Some(Action::NextTab),
                _ => tab_digit(code).map(Action::SelectTab),
            };
            if let Some(action) = action {
                self.perform(action);
                return;
            }
        }

        // On macOS, Cmd+<key> is never typed into the terminal, matching
        // Terminal.app and iTerm2.
        if input::MAC && m.super_key() {
            return;
        }

        // Tab switching. With one tab these keys go to the application.
        if self.show_tab_bar() && m.control_key() && !m.alt_key() {
            let action = match &ev.logical_key {
                Key::Named(NamedKey::PageDown) if !m.shift_key() => Some(Action::NextTab),
                Key::Named(NamedKey::PageUp) if !m.shift_key() => Some(Action::PrevTab),
                Key::Named(NamedKey::Tab) if m.shift_key() => Some(Action::PrevTab),
                Key::Named(NamedKey::Tab) => Some(Action::NextTab),
                _ => None,
            };
            if let Some(action) = action {
                self.perform(action);
                return;
            }
        }

        if let Key::Named(named) = &ev.logical_key {
            if *named == NamedKey::F11 && !m.shift_key() && !m.control_key() {
                self.perform(Action::ToggleFullscreen);
                return;
            }
            if m.shift_key() && !m.control_key() && !m.alt_key() {
                let alt_screen = self
                    .session()
                    .term
                    .lock()
                    .mode()
                    .contains(TermMode::ALT_SCREEN);
                let scroll = match named {
                    NamedKey::PageUp => Some(Scroll::PageUp),
                    NamedKey::PageDown => Some(Scroll::PageDown),
                    NamedKey::Home => Some(Scroll::Top),
                    NamedKey::End => Some(Scroll::Bottom),
                    _ => None,
                };
                if let (Some(scroll), false) = (scroll, alt_screen) {
                    self.session().term.lock().scroll_display(scroll);
                    self.damage();
                    return;
                }
            }
        }

        let bytes = {
            let term = self.session().term.lock();
            let app_cursor = term.mode().contains(TermMode::APP_CURSOR);
            encode_key(
                &ev.logical_key,
                ev.text.as_deref(),
                Mods::from(m),
                app_cursor,
            )
        };
        if let Some(bytes) = bytes {
            if self.sound.key_clicks && !ev.repeat {
                self.click_variant = (self.click_variant + 1) % sound::KEY_CLICK_VARIANTS;
                self.play(Sound::KeyClick(self.click_variant));
            }
            {
                let mut term = self.session().term.lock();
                term.scroll_display(Scroll::Bottom);
                term.selection = None;
            }
            self.blink_epoch = Instant::now();
            self.damage();
            self.session().write(bytes);
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::Palette => self.picker = Some(Default::default()),
            Action::Profile(profile) => {
                self.performance = profile;
                self.toast(format!("{profile:?} profile for this window"));
            }
            Action::Split => self.split(),
            Action::FocusPane => {
                if let Some(i) = self.partner() {
                    self.switch_tab(i);
                }
            }
            Action::Unsplit => {
                self.panes = None;
                self.relayout();
            }
            Action::ColdStart => {
                self.crt.enabled = true;
                self.crt.warm_up = true;
                self.warm_at = Some(Instant::now());
                self.power_on_at = self.warm_at;
                self.play(Sound::PowerOn);
            }
            Action::ExportLook | Action::ImportLook => {
                if let Err(e) = self.share(action == Action::ExportLook) {
                    self.toast(format!("Preset error: {e}"));
                }
            }
            Action::Copy => self.copy(),
            Action::Paste => self.paste(),
            Action::SelectAll => {
                let mut term = self.session().term.lock();
                let (top, bottom) = (term.topmost_line(), term.bottommost_line());
                let last = term.last_column();
                let mut sel = Selection::new(
                    SelectionType::Simple,
                    Point::new(top, Column(0)),
                    Side::Left,
                );
                sel.update(Point::new(bottom, last), Side::Right);
                term.selection = Some(sel);
            }
            Action::ClearScrollback => {
                let mut term = self.session().term.lock();
                term.scroll_display(Scroll::Bottom);
                term.grid_mut().clear_history();
                term.selection = None;
            }
            Action::Phosphor(p) => {
                self.crt.phosphor = p;
                log::info!("phosphor: {p:?}");
            }
            Action::ToggleEffects => self.crt.enabled = !self.crt.enabled,
            Action::FontLarger => self.set_font_px(self.font_px + 2.0),
            Action::FontSmaller => self.set_font_px(self.font_px - 2.0),
            Action::FontReset => self.set_font_px(self.font_size_default()),
            Action::ToggleFullscreen => {
                let fs = self
                    .window
                    .fullscreen()
                    .is_none()
                    .then_some(Fullscreen::Borderless(None));
                self.window.set_fullscreen(fs);
                // Resized usually follows, but not if the size didn't change.
                self.relayout();
                self.mode_switch();
                self.resize_at = None;
            }
            Action::ToggleAnimate => self.crt.animate = !self.crt.animate,
            Action::TogglePowerOn => self.crt.power_on = !self.crt.power_on,
            Action::MaskType(m) => self.crt.mask_type = m,
            Action::TubeShape(t) => self.crt.tube_shape = t,
            Action::ToggleBeamSim => self.crt.beam_sim = !self.crt.beam_sim,
            Action::ToggleWarmUp => self.crt.warm_up = !self.crt.warm_up,
            Action::ToggleModeSwitch => self.crt.mode_switch = !self.crt.mode_switch,
            Action::ToggleCursorGlow => self.crt.cursor_glow = !self.crt.cursor_glow,
            Action::ToggleComposite => self.crt.composite = !self.crt.composite,
            Action::ToggleWebcam => {
                self.crt.webcam = !self.crt.webcam;
                self.sync_switches();
            }
            Action::TextMode(m) => {
                self.crt.text_mode = m;
                self.sync_switches();
            }
            Action::ResetGeometry => {
                self.crt.tilt = 0.0;
                self.crt.pincushion = 0.0;
                self.crt.trapezoid = 0.0;
            }
            Action::ResetEffects => {
                self.crt = CrtConfig {
                    phosphor: self.crt.phosphor,
                    ..CrtConfig::default()
                };
            }
            Action::SetParam(param, v) => {
                param.set(&mut self.crt, v);
                if Param::COLOR.contains(&param) {
                    self.crt.phosphor = Phosphor::Custom;
                }
            }
            Action::Preset(p) => self.crt = p.apply(&self.crt),
            Action::NewTab => self.new_tab(),
            Action::CloseTab => self.close_tab(self.active),
            Action::NextTab => self.cycle_tab(1),
            Action::PrevTab => self.cycle_tab(-1),
            Action::SelectTab(i) => self.switch_tab(i),
            Action::NewWindow => self.new_window(),
            Action::CheckUpdate => self.check_update(true),
            Action::InstallUpdate => self.install_update(),
            Action::RestartForUpdate => match update::relaunch() {
                Ok(()) => self.begin_power_off(),
                Err(e) => self.toast(format!("Restart failed: {e}")),
            },
            Action::SaveSettings => self.save_settings(),
            Action::Settings => self.open_settings(),
            Action::Help => {
                let metrics = self.menu_metrics();
                self.menu = Some(Menu::help(self.menu_ctx(), &metrics, Instant::now()));
            }
            Action::CloseMenu => self.close_menu(),
            Action::Find => self.open_search(),
            Action::ToggleSound => self.sound.enabled = !self.sound.enabled,
            Action::ToggleKeyClicks => {
                self.sound.key_clicks = !self.sound.key_clicks;
                if self.sound.key_clicks {
                    self.play(Sound::KeyClick(0));
                }
            }
            Action::ToggleHum => self.sound.hum = !self.sound.hum,
            Action::SetVolume(v) => {
                self.sound.volume = v;
                self.play(Sound::Bell);
            }
            Action::TestSound => self.play(Sound::Bell),
            Action::Degauss => {
                self.degauss_at = Some(Instant::now());
                self.play(Sound::Degauss);
            }
            Action::Look(i) => {
                if let Some(l) = self.looks.get(i) {
                    self.crt = l.apply(&self.crt);
                }
            }
            Action::SaveLook => {
                let name = (1..)
                    .map(|n| format!("My look {n}"))
                    .find(|n| self.looks.iter().all(|l| &l.name != n))
                    .unwrap_or_default();
                self.close_menu();
                self.name_prompt = Some(NamePrompt::new(name, None));
            }
            Action::RenameLook => {
                let crt = self.crt.clone();
                if let Some(i) = self.looks.iter().position(|l| l.matches(&crt)) {
                    self.close_menu();
                    self.name_prompt = Some(NamePrompt::new(self.looks[i].name.clone(), Some(i)));
                }
            }
            Action::DeleteLook => {
                let crt = self.crt.clone();
                self.looks.retain(|l| !l.matches(&crt));
            }
            Action::Saver(k) => self.screensaver.kind = k,
            Action::SaverMinutes(m) => self.screensaver.minutes = m,
            Action::SaverPreview => self.start_saver(),
            Action::OpenLink => {
                if let Some(url) = self.menu_link.clone() {
                    self.open_url(&url);
                }
            }
            Action::CopyLink => {
                if let (Some(url), Some(cb)) = (self.menu_link.clone(), self.clipboard.as_mut())
                    && let Err(e) = cb.set_text(url)
                {
                    log::warn!("copy link: {e}");
                }
            }
            Action::Quit => self.begin_power_off(),
        }
        self.damage();
    }

    /// Run an action chosen in the menu. Look-and-feel tweaks keep the menu
    /// open so you can see the result and keep adjusting.
    fn menu_action(&mut self, action: Action) {
        let keep_open = matches!(
            action,
            Action::SetParam(..)
                | Action::Phosphor(_)
                | Action::Preset(_)
                | Action::ToggleEffects
                | Action::ToggleAnimate
                | Action::TogglePowerOn
                | Action::MaskType(_)
                | Action::TubeShape(_)
                | Action::ToggleBeamSim
                | Action::ToggleWarmUp
                | Action::ToggleModeSwitch
                | Action::ToggleCursorGlow
                | Action::ToggleComposite
                | Action::ToggleWebcam
                | Action::TextMode(_)
                | Action::ResetGeometry
                | Action::ResetEffects
                | Action::FontLarger
                | Action::FontSmaller
                | Action::FontReset
                | Action::ToggleSound
                | Action::ToggleKeyClicks
                | Action::ToggleHum
                | Action::SetVolume(_)
                | Action::TestSound
                | Action::Degauss
                | Action::Look(_)
                | Action::SaveLook
                | Action::DeleteLook
                | Action::Saver(_)
                | Action::SaverMinutes(_)
        );
        if !keep_open && !matches!(action, Action::Help) {
            self.close_menu();
        }
        self.perform(action);
        if keep_open {
            let (ctx, metrics) = (self.menu_ctx(), self.menu_metrics());
            if let Some(menu) = self.menu.as_mut() {
                menu.refresh(ctx, &metrics);
            }
        }
    }

    // ------------------------------------------------------------ search

    fn open_search(&mut self) {
        if self.search.is_none() {
            self.search = Some(Search::new());
        }
        self.damage();
    }

    /// Close the find bar, leaving the current match selected.
    fn close_search(&mut self) {
        self.search_due = None;
        if let Some(s) = self.search.take() {
            let mut term = self.tabs[self.active].session.term.lock();
            search::finish(&mut term, s.current.as_ref());
            drop(term);
            self.damage();
        }
    }

    fn search_find(&mut self, direction: Direction) {
        self.search_due = None;
        if let Some(s) = self.search.as_mut() {
            let mut term = self.tabs[self.active].session.term.lock();
            s.find(&mut term, direction);
        }
        self.damage();
    }

    /// Keys while the name bar is open. It takes every key.
    fn name_key(&mut self, ev: &KeyEvent) {
        let m = self.mods;
        let Some(p) = self.name_prompt.as_mut() else {
            return;
        };
        match &ev.logical_key {
            Key::Named(NamedKey::Escape) => self.name_prompt = None,
            Key::Named(NamedKey::Enter) => self.finish_name(),
            Key::Named(NamedKey::Backspace) => p.backspace(),
            _ if input::is_hotkey(m) && ev.physical_key == PhysicalKey::Code(KeyCode::KeyV) => {
                if let Some(t) = self.clipboard.as_mut().and_then(|c| c.get_text().ok())
                    && let Some(p) = self.name_prompt.as_mut()
                {
                    p.paste(&t);
                }
            }
            Key::Named(NamedKey::Space) if !m.control_key() && !m.alt_key() && !m.super_key() => {
                p.push(' ')
            }
            Key::Character(c) if !m.control_key() && !m.alt_key() && !m.super_key() => {
                c.chars().for_each(|ch| p.push(ch))
            }
            _ => {}
        }
        self.damage();
    }

    /// Enter in the name bar: save the new look or rename the old one.
    fn finish_name(&mut self) {
        let Some(p) = self.name_prompt.as_mut() else {
            return;
        };
        let Some(name) = p.name() else {
            p.error = Some("Type a name".into());
            return;
        };
        let taken = self
            .looks
            .iter()
            .enumerate()
            .any(|(i, l)| l.name == name && Some(i) != p.rename);
        if taken {
            p.error = Some(format!("\"{name}\" is taken"));
            return;
        }
        let rename = p.rename;
        self.name_prompt = None;
        match rename {
            Some(i) if i < self.looks.len() => {
                self.looks[i].name = name.clone();
                self.toast(format!("Renamed to \"{name}\""));
            }
            _ => {
                self.looks.push(Look {
                    name: name.clone(),
                    crt: self.crt.clone(),
                });
                self.toast(format!("Saved as \"{name}\""));
            }
        }
    }

    /// Keys while the find bar is open. It takes every key, so nothing
    /// typed into it reaches the shell.
    fn search_key(&mut self, ev: &KeyEvent) {
        let m = self.mods;
        let hotkey = input::is_hotkey(m);
        let code = ev.physical_key;
        let edited = match &ev.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.close_search();
                return;
            }
            _ if hotkey && code == PhysicalKey::Code(KeyCode::KeyF) => {
                self.close_search();
                return;
            }
            Key::Named(NamedKey::Enter) => {
                let dir = if m.shift_key() {
                    Direction::Right
                } else {
                    Direction::Left
                };
                self.search_find(dir);
                return;
            }
            Key::Named(NamedKey::ArrowUp) => {
                self.search_find(Direction::Left);
                return;
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.search_find(Direction::Right);
                return;
            }
            _ if hotkey && code == PhysicalKey::Code(KeyCode::KeyV) => {
                let text = self.clipboard.as_mut().and_then(|c| c.get_text().ok());
                if let (Some(t), Some(s)) = (text, self.search.as_mut()) {
                    s.paste(&t);
                }
                true
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(s) = self.search.as_mut() {
                    s.backspace();
                }
                true
            }
            Key::Named(NamedKey::Space) if !m.control_key() && !m.alt_key() && !m.super_key() => {
                if let Some(s) = self.search.as_mut() {
                    s.push(' ');
                }
                true
            }
            Key::Character(c) if !m.control_key() && !m.alt_key() && !m.super_key() => {
                if let Some(s) = self.search.as_mut() {
                    c.chars().for_each(|ch| s.push(ch));
                }
                true
            }
            _ => false,
        };
        if edited {
            self.search_due = Some(Instant::now() + Duration::from_millis(65));
            self.damage();
        }
    }

    // ------------------------------------------------------------ links

    /// The link under the mouse pointer, if it's over the terminal grid.
    fn link_under_mouse(&mut self) -> Option<(Match, String)> {
        if self.tab_bar_hit().is_some() {
            return None;
        }
        let (x, y) = self.mouse_tex_px();
        let l = &self.layout;
        if y < l.origin_y || x < l.origin_x {
            return None;
        }
        let (point, _) = self.mouse_point();
        let term = self.tabs[self.active].session.term.lock();
        self.links.link_at(&term, point)
    }

    fn set_hover_link(&mut self, link: Option<(Match, String)>) {
        let had = self.hover_link.is_some();
        if self.hover_link.as_ref().map(|l| &l.0) != link.as_ref().map(|l| &l.0) {
            self.hover_link = link;
            self.damage();
        }
        if had != self.hover_link.is_some() {
            let icon = if self.hover_link.is_some() {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            };
            self.window.set_cursor(icon);
        }
    }

    /// Link modifier (Cmd on macOS, Ctrl elsewhere) held over a link:
    /// underline it and show a hand cursor.
    fn update_hover_link(&mut self) {
        let link = if input::link_mod(self.mods) && self.menu.is_none() && !self.selecting {
            self.link_under_mouse()
        } else {
            None
        };
        self.set_hover_link(link);
    }

    // ------------------------------------------------------------ screensaver

    /// Note keyboard/mouse input. Returns true if it only dismissed the
    /// screensaver (so the event shouldn't go further).
    fn user_input(&mut self) -> bool {
        let now = Instant::now();
        self.last_input = now;
        match &self.saver {
            None => false,
            // Ignore input for a moment so the click or key that started a
            // preview doesn't end it straight away.
            Some((_, since, _)) if now - *since < Duration::from_millis(800) => true,
            Some(_) => {
                self.saver = None;
                self.damage();
                true
            }
        }
    }

    fn start_saver(&mut self) {
        let kind = self.screensaver.kind;
        if kind == SaverKind::Off || self.saver.is_some() {
            return;
        }
        self.close_menu();
        self.set_hover_link(None);
        let seed = self.start.elapsed().subsec_nanos();
        self.saver = Some((Saver::new(kind, seed), Instant::now(), self.mouse));
        self.damage();
    }

    /// Start the screensaver once input has been idle long enough.
    fn check_saver(&mut self, now: Instant) {
        let sv = &self.screensaver;
        let idle = Duration::from_secs(sv.minutes.max(1) as u64 * 60);
        if sv.kind != SaverKind::Off
            && self.saver.is_none()
            && !self.screenshot_run
            && now - self.last_input >= idle
        {
            self.start_saver();
        }
    }

    /// Keep the CRT hum in step with the settings: on while the sound and
    /// hum settings are on, fading out as the set powers off.
    fn sync_hum(&mut self) {
        let on = self.sound.enabled
            && self.sound.hum
            && !self.screenshot_run
            && self.power_off_at.is_none();
        self.audio.set_hum(on.then_some(self.sound.volume));
    }

    fn play(&mut self, s: Sound) {
        // Screenshot runs are for testing the picture; keep them quiet.
        if self.sound.enabled && !self.screenshot_run {
            self.audio.play(s, self.sound.volume);
        }
    }

    fn open_url(&mut self, url: &str) {
        match search::open_url_command(url).spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => self.toast(format!("Couldn't open link: {e}")),
        }
    }

    fn new_window(&mut self) {
        let spawned = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .arg("--phosphor")
                .arg(self.crt.phosphor.name())
                .stdin(std::process::Stdio::null())
                .spawn()
        });
        match spawned {
            // Reap the child when it exits so it doesn't linger as a zombie.
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => self.toast(format!("New window failed: {e}")),
        }
    }

    fn snapshot(&self) -> Persisted {
        let w = &self.window;
        let window = (w.fullscreen().is_none() && !w.is_maximized()).then(|| {
            let l = &self.screen;
            (
                l.cols.clamp(1, u16::MAX as usize) as u16,
                l.rows.clamp(1, u16::MAX as usize) as u16,
            )
        });
        Persisted {
            crt: self.crt.clone(),
            sound: self.sound.clone(),
            screensaver: self.screensaver.clone(),
            looks: self.looks.clone(),
            font_size: self.font_px,
            window,
        }
    }

    /// Write the current settings. With `only_changed`, only settings that
    /// differ from what this window last loaded or saved are written.
    fn write_snapshot(&mut self, path: &std::path::Path, only_changed: bool) -> Result<()> {
        let now = self.snapshot();
        config::save(path, &now, only_changed.then_some(&self.saved))?;
        self.disk = std::fs::read_to_string(path).ok();
        self.unsaved_since = None;
        self.pending = None;
        self.saved = Persisted {
            window: now.window.or(self.saved.window),
            ..now
        };
        Ok(())
    }

    /// Whether any setting differs from what was last loaded or saved.
    fn settings_changed(&self) -> bool {
        let mut now = self.snapshot();
        if now.window.is_none() {
            now.window = self.saved.window;
        }
        now != self.saved
    }

    /// Write back whatever changed, so the next launch looks the same.
    /// Untouched settings (including one-off CLI overrides like
    /// `--phosphor`) are left alone.
    fn persist(&mut self) {
        let Some(path) = self.config_path.clone() else {
            return;
        };
        if !self.settings_changed() {
            self.unsaved_since = None;
            return;
        }
        if let Err(e) = self.write_snapshot(&path, true) {
            log::error!("saving settings: {e:#}");
            self.unsaved_since = Some(Instant::now() + Duration::from_secs(10));
            self.toast(format!("Autosave failed: {e}"));
        }
    }

    /// Save changed settings once they've been left alone for a moment, so
    /// they survive a crash or kill and other windows see them. Returns when
    /// to check again, if a save is pending.
    fn autosave(&mut self, now: Instant) -> Option<Instant> {
        if self.screenshot_run || self.config_path.is_none() {
            return None;
        }
        if !self.settings_changed() {
            self.unsaved_since = None;
            self.pending = None;
            return None;
        }
        // Restart the wait on every change, so a slider drag saves once.
        let snap = self.snapshot();
        if self.pending.as_ref() != Some(&snap) {
            self.pending = Some(snap);
            self.unsaved_since = Some(now);
        }
        let due = self.unsaved_since.unwrap_or(now) + AUTOSAVE_DELAY;
        if now >= due {
            self.persist();
            return None;
        }
        Some(due)
    }

    fn save_settings(&mut self) {
        let Some(path) = self.config_path.clone() else {
            self.toast("No config directory found".into());
            return;
        };
        match self.write_snapshot(&path, false) {
            Ok(()) => {
                let shown = match dirs::home_dir()
                    .and_then(|h| path.strip_prefix(h).ok().map(|p| p.to_path_buf()))
                {
                    Some(rel) => format!("~/{}", rel.display()),
                    None => path.display().to_string(),
                };
                self.toast(format!("Settings saved to {shown}"));
            }
            Err(e) => {
                log::error!("saving settings: {e:#}");
                self.toast(format!("Save failed: {e}"));
            }
        }
    }

    // ------------------------------------------------------------ updates

    /// Ask GitHub for a newer release in the background. Automatic checks
    /// stay quiet unless there is one.
    fn check_update(&mut self, manual: bool) {
        if matches!(
            self.update,
            UpdateStatus::Checking | UpdateStatus::Downloading | UpdateStatus::Installing
        ) {
            return;
        }
        self.update = UpdateStatus::Checking;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = update::check().map_err(|e| format!("{e:#}"));
            let _ = proxy.send_event(UserEvent::Update(update::Event::Checked { manual, result }));
        });
    }

    fn install_update(&mut self) {
        let Some(rel) = self.update_release.clone() else {
            return;
        };
        if rel.asset.is_none() {
            self.open_url(&rel.page);
            return;
        }
        if matches!(self.update, UpdateStatus::Downloading) {
            self.cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        if matches!(self.update, UpdateStatus::Installing) {
            return;
        }
        self.update = UpdateStatus::Downloading;
        self.cancel = Arc::default();
        let cancel = self.cancel.clone();
        self.toast(format!("Downloading {}...", rel.tag));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = update::install(&rel, &cancel, |ev| {
                let _ = proxy.send_event(UserEvent::Update(ev));
            })
            .map_err(|e| format!("{e:#}"));
            let _ = proxy.send_event(UserEvent::Update(update::Event::Installed(result)));
        });
    }

    fn on_update_event(&mut self, ev: update::Event) {
        match ev {
            update::Event::Checked { manual, result } => match result {
                Ok(Some(rel)) => {
                    self.update = UpdateStatus::Available(rel.tag.clone(), rel.asset.is_some());
                    self.toast(format!("retroTerm {} is available: see the menu", rel.tag));
                    self.update_release = Some(rel);
                }
                Ok(None) => {
                    self.update = UpdateStatus::Idle;
                    if manual {
                        self.toast(format!("retroTerm {} is up to date", update::current()));
                    }
                }
                Err(e) => {
                    self.update = UpdateStatus::Idle;
                    log::warn!("update check failed: {e}");
                    if manual {
                        self.toast(format!("Update check failed: {e}"));
                    }
                }
            },
            update::Event::Progress(mb) => self.toast(format!("Downloaded {mb} MiB")),
            update::Event::Installing => {
                self.update = UpdateStatus::Installing;
                self.toast("Installing update...".into());
            }
            update::Event::Installed(Ok(msg)) => {
                self.update = UpdateStatus::Installed;
                self.toast(format!("{msg}: restart from the menu to finish"));
            }
            update::Event::Installed(Err(e)) => {
                if let Some(rel) = &self.update_release {
                    self.update = UpdateStatus::Available(rel.tag.clone(), true);
                }
                self.toast(format!("Update failed: {e}"));
            }
        }
        let (ctx, metrics) = (self.menu_ctx(), self.menu_metrics());
        if let Some(menu) = self.menu.as_mut() {
            menu.refresh(ctx, &metrics);
        }
        self.damage();
    }

    fn toast(&mut self, text: String) {
        let metrics = self.menu_metrics();
        self.toast = Some(Toast::new(text, &metrics, Instant::now()));
        self.damage();
    }

    /// Pixel size of menu text: the same as the terminal text.
    fn menu_px(&self) -> f32 {
        self.font_px * self.scale
    }

    fn menu_metrics(&self) -> Metrics {
        let (cell_w, cell_h, _) = self.renderer.raster.metrics(self.menu_px());
        let l = &self.screen;
        Metrics {
            cell_w,
            cell_h,
            bounds: [
                l.origin_x,
                l.origin_y,
                l.origin_x + l.cols as f32 * l.cell_w,
                l.origin_y + l.rows as f32 * l.cell_h,
            ],
        }
    }

    fn menu_ctx(&self) -> MenuContext {
        MenuContext {
            fullscreen: self.window.fullscreen().is_some(),
            crt: self.crt.clone(),
            link: self.menu_link.clone(),
            sound: self.sound.clone(),
            screensaver: self.screensaver.clone(),
            looks: self.looks.clone(),
            fast_display: self.refresh_hz().is_some_and(|hz| hz >= 100.0),
            update: self.update.clone(),
        }
    }

    /// Open the menu where the mouse is, with link items if it's on one.
    fn open_menu_at_mouse(&mut self) {
        self.menu_link = self.link_under_mouse().map(|(_, url)| url);
        let at = self.mouse_tex_px();
        self.open_menu_at(at);
    }

    fn open_menu_at(&mut self, at: (f32, f32)) {
        self.set_hover_link(None);
        let metrics = self.menu_metrics();
        self.menu = Some(Menu::open(self.menu_ctx(), at, &metrics, Instant::now()));
        self.damage();
    }

    /// Keyboard open: anchor at the text cursor, first item highlighted.
    fn open_menu_at_cursor(&mut self) {
        self.menu_link = None;
        let (col, row) = {
            let term = self.session().term.lock();
            let p = term.grid().cursor.point;
            let row = p.line.0 + term.grid().display_offset() as i32;
            (p.column.0, row.max(0) as usize)
        };
        let l = &self.layout;
        let at = (
            l.origin_x + (col + 1) as f32 * l.cell_w,
            l.origin_y + (row + 1) as f32 * l.cell_h,
        );
        self.open_menu_at(at);
        let metrics = self.menu_metrics();
        if let Some(menu) = self.menu.as_mut() {
            menu.key(menu::Key::Down, &metrics, Instant::now());
        }
    }

    /// Show the Settings panel, or give it the keyboard if it's open.
    fn open_settings(&mut self) {
        let metrics = self.menu_metrics();
        let ctx = self.menu_ctx();
        match self.settings.as_mut() {
            Some(settings) => {
                settings.set_active(true);
                settings.key(menu::Key::Down, &metrics, Instant::now());
            }
            None => self.settings = Some(Menu::settings(ctx, &metrics, Instant::now())),
        }
        self.damage();
    }

    /// Run an action chosen in the Settings panel, which stays open.
    fn settings_action(&mut self, action: Action) {
        if action == Action::CloseMenu {
            self.settings = None;
            self.settings_drag = false;
            self.damage();
        } else {
            self.perform(action);
        }
    }

    fn mouse_over_settings(&self) -> bool {
        let (x, y) = self.mouse_tex_px();
        self.settings
            .as_ref()
            .is_some_and(|s| s.contains(x, y, &self.menu_metrics()))
    }

    /// A mouse button while the Settings panel is open. Returns true if the
    /// panel took it; a click elsewhere gives the keyboard back to the
    /// terminal and goes on to it.
    fn settings_mouse_button(&mut self, button: MouseButton, pressed: bool) -> bool {
        if !pressed {
            // Its release is swallowed like any other click's.
            self.settings_drag = false;
            return false;
        }
        let over = self.mouse_over_settings();
        let (x, y) = self.mouse_tex_px();
        let metrics = self.menu_metrics();
        let Some(settings) = self.settings.as_mut() else {
            return false;
        };
        if settings.active() != over {
            settings.set_active(over);
            self.damage();
        }
        if !over {
            return false;
        }
        self.swallow_release = true;
        if button == MouseButton::Left
            && let Some(settings) = self.settings.as_mut()
            && let Click::Action(action) = settings.click(x, y, &metrics, Instant::now())
        {
            self.settings_drag = matches!(action, Action::SetParam(..));
            self.settings_action(action);
        }
        self.damage();
        true
    }

    /// Returns true if the mouse is on the Settings panel, or dragging one of
    /// its sliders, and not busy in the terminal.
    fn settings_mouse_move(&mut self) -> bool {
        if self.selecting || self.held_button.is_some() {
            return false;
        }
        let over = self.mouse_over_settings();
        if !over && !self.settings_drag {
            return false;
        }
        self.set_hover_link(None);
        let (x, y) = self.mouse_tex_px();
        let metrics = self.menu_metrics();
        let Some(settings) = self.settings.as_mut() else {
            return false;
        };
        let mut changed = settings.hover(x, y, &metrics, Instant::now());
        if self.settings_drag
            && let Some(action) = settings.drag(x, y, &metrics)
        {
            self.settings_action(action);
            changed = true;
        }
        if changed {
            self.damage();
        }
        true
    }

    fn close_menu(&mut self) {
        self.menu_drag = false;
        if self.menu.take().is_some() {
            self.damage();
        }
    }

    /// Mouse handling while the menu is open; always consumes the event.
    fn menu_mouse_button(&mut self, button: MouseButton, state: ElementState) {
        let (x, y) = self.mouse_tex_px();
        let metrics = self.menu_metrics();
        let now = Instant::now();
        match (button, state) {
            (_, ElementState::Released) => {
                self.menu_drag = false;
                self.swallow_release = false;
            }
            (MouseButton::Right, ElementState::Pressed) => self.open_menu_at_mouse(),
            (_, ElementState::Pressed) => {
                // The release that follows belongs to the menu too.
                self.swallow_release = true;
                let click = self.menu.as_mut().map(|m| m.click(x, y, &metrics, now));
                match click {
                    Some(Click::Action(a)) if button == MouseButton::Left => {
                        self.menu_drag = matches!(a, Action::SetParam(..));
                        self.menu_action(a);
                    }
                    Some(Click::Outside) => self.close_menu(),
                    _ => {}
                }
                self.damage();
            }
        }
    }

    fn font_size_default(&self) -> f32 {
        Config::default().font.size
    }

    // ------------------------------------------------------------ mouse

    /// Viewport cell under the mouse, following the CRT warp:
    /// (column, row, past the cell midpoint).
    fn mouse_cell(&self) -> (usize, usize, bool) {
        let (x, y) = self.mouse_tex_px();
        self.layout.cell_at(x, y)
    }

    /// Display refresh rate in Hz, if the monitor reports one.
    fn refresh_hz(&self) -> Option<f32> {
        self.window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .map(|mhz| mhz as f32 / 1000.0)
    }

    /// Subframes per 60 Hz frame for the beam simulation, or 0 when it's
    /// off or the display is too slow for it.
    fn beam_subframes(&self) -> u32 {
        let c = &self.crt;
        let beam = match self.performance {
            config::Performance::Maximum => true,
            config::Performance::Battery => false,
            config::Performance::Balanced => self.continuous() && c.beam_sim,
            config::Performance::Authentic => c.beam_sim,
        };
        if !c.enabled || !beam || self.screenshot_run {
            return 0;
        }
        match self.refresh_hz() {
            Some(hz) if hz >= 100.0 => (hz / 60.0).round() as u32,
            _ => 0,
        }
    }

    fn is_fullscreen(&self) -> bool {
        self.window.fullscreen().is_some()
    }

    /// Bezel size: none in fullscreen, so the picture fills the screen.
    fn overscan(&self) -> f32 {
        if self.is_fullscreen() { 1.0 } else { OVERSCAN }
    }

    /// Mouse position in screen-texture pixels, following the CRT warp.
    fn mouse_tex_px(&self) -> (f32, f32) {
        let (w, h) = self.renderer.size();
        let uv = [
            self.mouse.x as f32 / w as f32,
            self.mouse.y as f32 / h as f32,
        ];
        let t = if self.crt.enabled {
            crt_map(
                uv,
                self.crt.curvature,
                self.overscan(),
                self.crt.tube_shape == TubeShape::Cylindrical,
                Geometry {
                    tilt: self.crt.tilt,
                    pincushion: self.crt.pincushion,
                    trapezoid: self.crt.trapezoid,
                    aspect: w as f32 / h.max(1) as f32,
                },
            )
        } else {
            uv
        };
        (t[0] * w as f32, t[1] * h as f32)
    }

    /// Terminal grid point under the mouse (accounts for scrollback).
    fn mouse_point(&self) -> (Point, Side) {
        let (col, row, right) = self.mouse_cell();
        let offset = self.session().term.lock().grid().display_offset();
        let point = viewport_to_point(offset, Point::new(row, Column(col)));
        (point, if right { Side::Right } else { Side::Left })
    }

    /// Whether mouse events go to the application. Shift overrides, so
    /// text can still be selected inside mouse-aware programs.
    fn reporting_mouse(&self) -> bool {
        !self.mods.shift_key()
            && self
                .session()
                .term
                .lock()
                .mode()
                .intersects(TermMode::MOUSE_MODE)
    }

    fn report_mouse(&self, button: u8, pressed: bool, motion: bool) {
        let (col, row, _) = self.mouse_cell();
        let sgr = self
            .session()
            .term
            .lock()
            .mode()
            .contains(TermMode::SGR_MOUSE);
        if let Some(bytes) = encode_mouse(
            button,
            pressed,
            motion,
            col,
            row,
            Mods::from(self.mods),
            sgr,
        ) {
            self.session().write(bytes);
        }
    }

    fn on_mouse_button(&mut self, button: MouseButton, state: ElementState) {
        let code = match button {
            MouseButton::Left => mouse_btn::LEFT,
            MouseButton::Middle => mouse_btn::MIDDLE,
            MouseButton::Right => mouse_btn::RIGHT,
            _ => return,
        };
        let pressed = state == ElementState::Pressed;

        if self.picker.is_some() {
            if pressed {
                self.picker = None;
                self.swallow_release = true;
                self.damage();
            }
            return;
        }
        if self.saver.is_some() || (pressed && self.user_input()) {
            // Dismissing click (and its release) doesn't reach the terminal.
            if pressed {
                self.user_input();
            }
            self.swallow_release = true;
            return;
        }
        if self.menu.is_some() {
            self.menu_mouse_button(button, state);
            return;
        }
        if self.settings_mouse_button(button, pressed) {
            return;
        }
        if self.swallow_release && pressed {
            self.swallow_release = false;
        }
        if self.swallow_release && !pressed {
            self.swallow_release = false;
            return;
        }

        if pressed && let Some(hit) = self.tab_bar_hit() {
            match (button, hit) {
                (MouseButton::Left, Hit::Tab(i)) => self.switch_tab(i),
                (MouseButton::Middle, Hit::Tab(i)) => self.close_tab(i),
                (MouseButton::Left, Hit::New) => self.new_tab(),
                (MouseButton::Right, _) => {
                    self.open_menu_at_mouse();
                    return;
                }
                _ => {}
            }
            self.swallow_release = true;
            return;
        }

        if pressed && let Some(other) = self.mouse_over_partner() {
            self.switch_tab(other);
        }
        // Ctrl+click (Cmd+click on macOS) opens a link; add Shift inside
        // mouse-aware apps.
        if pressed
            && button == MouseButton::Left
            && input::link_mod(self.mods)
            && !self.reporting_mouse()
            && let Some((_, url)) = self.link_under_mouse()
        {
            self.open_url(&url);
            self.swallow_release = true;
            return;
        }

        if self.reporting_mouse() {
            self.held_button = pressed.then_some(code);
            let (c, r, _) = self.mouse_cell();
            self.last_report_cell = Some((c, r));
            self.report_mouse(code, pressed, false);
            return;
        }

        match (button, state) {
            (MouseButton::Left, ElementState::Pressed) => {
                let now = Instant::now();
                let (col, row, _) = self.mouse_cell();
                self.click_count = match self.last_click {
                    Some((t, cell)) if now - t < DOUBLE_CLICK && cell == (col, row) => {
                        self.click_count % 3 + 1
                    }
                    _ => 1,
                };
                self.last_click = Some((now, (col, row)));
                let ty = match self.click_count {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                let (point, side) = self.mouse_point();
                self.session().term.lock().selection = Some(Selection::new(ty, point, side));
                self.selecting = true;
                self.damage();
            }
            (MouseButton::Left, ElementState::Released) => {
                self.selecting = false;
                let mut term = self.session().term.lock();
                if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                    term.selection = None;
                }
                drop(term);
                self.damage();
            }
            (MouseButton::Middle, ElementState::Pressed) => self.paste(),
            (MouseButton::Right, ElementState::Pressed) => self.open_menu_at_mouse(),
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, pos: PhysicalPosition<f64>) {
        self.mouse = pos;
        // A nudge isn't enough to end the screensaver; a real move is.
        if let Some((_, _, at)) = &self.saver {
            if (pos.x - at.x).hypot(pos.y - at.y) > 24.0 {
                self.user_input();
            }
            return;
        }
        self.last_input = Instant::now();
        if self.menu.is_some() {
            let (x, y) = self.mouse_tex_px();
            let metrics = self.menu_metrics();
            let now = Instant::now();
            let Some(menu) = self.menu.as_mut() else {
                return;
            };
            let mut changed = menu.hover(x, y, &metrics, now);
            if self.menu_drag
                && let Some(action) = menu.drag(x, y, &metrics)
            {
                self.menu_action(action);
                changed = true;
            }
            if changed {
                self.damage();
            }
            return;
        }
        if self.picker.is_some() {
            return;
        }
        if self.settings_mouse_move() {
            return;
        }
        if self.held_button.is_none() && !self.selecting && self.mouse_over_partner().is_some() {
            self.set_hover_link(None);
            return;
        }
        self.update_hover_link();
        if self.held_button.is_some() || self.reporting_mouse() {
            let mode = *self.session().term.lock().mode();
            let (c, r, _) = self.mouse_cell();
            let cell = (c, r);
            if self.last_report_cell == Some(cell) {
                return;
            }
            let report = match self.held_button {
                Some(b) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
                    Some(b)
                }
                None if mode.contains(TermMode::MOUSE_MOTION) => Some(mouse_btn::NONE),
                _ => None,
            };
            if let Some(b) = report {
                self.last_report_cell = Some(cell);
                self.report_mouse(b, true, true);
            }
            return;
        }
        if self.selecting {
            let (point, side) = self.mouse_point();
            if let Some(sel) = self.session().term.lock().selection.as_mut() {
                sel.update(point, side);
            }
            self.damage();
        }
    }

    fn mouse_over_partner(&self) -> Option<usize> {
        let other = self.partner()?;
        let (x, y) = self.mouse_tex_px();
        let right = x > self.screen.width as f32 / 2.0;
        (y >= self.layout.origin_y && right == (self.panes?[1] == other)).then_some(other)
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        if self.picker.is_some() {
            return;
        }
        if self.user_input() {
            return;
        }
        if self.menu.is_some() {
            let steps = match delta {
                MouseScrollDelta::LineDelta(_, y) => y.signum() as i32,
                MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
            };
            let (x, y) = self.mouse_tex_px();
            let metrics = self.menu_metrics();
            let action = self
                .menu
                .as_mut()
                .and_then(|m| m.wheel(x, y, steps, &metrics));
            if let Some(action) = action {
                self.menu_action(action);
            }
            self.damage();
            return;
        }
        if self.mouse_over_settings() {
            let steps = match delta {
                MouseScrollDelta::LineDelta(_, y) => y.signum() as i32,
                MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
            };
            let (x, y) = self.mouse_tex_px();
            let metrics = self.menu_metrics();
            let action = self
                .settings
                .as_mut()
                .and_then(|s| s.wheel(x, y, steps, &metrics));
            if let Some(action) = action {
                self.settings_action(action);
            }
            self.damage();
            return;
        }
        if let Some(other) = self.mouse_over_partner() {
            self.switch_tab(other);
        }
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * 3.0,
            MouseScrollDelta::PixelDelta(p) => p.y / self.layout.cell_h as f64,
        };
        self.scroll_acc += lines;
        let whole = self.scroll_acc.trunc() as i32;
        if whole == 0 {
            return;
        }
        self.scroll_acc -= whole as f64;

        if self.reporting_mouse() {
            let b = if whole > 0 {
                mouse_btn::WHEEL_UP
            } else {
                mouse_btn::WHEEL_DOWN
            };
            for _ in 0..whole.unsigned_abs() {
                self.report_mouse(b, true, false);
            }
            return;
        }

        let mut term = self.session().term.lock();
        let mode = *term.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let app = mode.contains(TermMode::APP_CURSOR);
            let seq: &[u8] = match (whole > 0, app) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            drop(term);
            let bytes: Vec<u8> = seq.repeat(whole.unsigned_abs() as usize);
            self.session().write(bytes);
        } else {
            term.scroll_display(Scroll::Delta(whole));
            drop(term);
            self.update_hover_link();
            self.damage();
        }
    }

    // ------------------------------------------------------------ terminal events

    fn on_term_event(&mut self, id: TabId, ev: TermEvent) {
        // Events from a tab that was just closed are stale.
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let active = i == self.active;
        let session = &self.tabs[i].session;
        match ev {
            TermEvent::Wakeup => {
                if self.partner() == Some(i) {
                    self.damage();
                }
                if active {
                    if let Some(s) = &mut self.search {
                        s.invalidate();
                    }
                    self.damage();
                }
            }
            TermEvent::Title(t) => {
                self.tabs[i].title = Some(t);
                self.title_changed(active);
            }
            TermEvent::ResetTitle => {
                self.tabs[i].title = None;
                self.title_changed(active);
            }
            TermEvent::PtyWrite(s) => session.write(s.into_bytes()),
            TermEvent::ClipboardStore(_, text) => {
                if let Some(cb) = self.clipboard.as_mut() {
                    let _ = cb.set_text(text);
                }
            }
            TermEvent::ClipboardLoad(_, fmt) => {
                let text = self
                    .clipboard
                    .as_mut()
                    .and_then(|cb| cb.get_text().ok())
                    .unwrap_or_default();
                self.tabs[i].session.write(fmt(&text).into_bytes());
            }
            TermEvent::ColorRequest(index, fmt) => {
                let rgb = {
                    let term = session.term.lock();
                    self.palette.get(term.colors(), index)
                };
                session.write(fmt(rgb).into_bytes());
            }
            TermEvent::TextAreaSizeRequest(fmt) => {
                let size = self
                    .term_size()
                    .window_size(self.layout.cell_w, self.layout.cell_h);
                session.write(fmt(size).into_bytes());
            }
            TermEvent::Bell => {
                // Several bells at once (e.g. a pasted ^G run) beep once.
                if self
                    .bell_at
                    .is_none_or(|t| t.elapsed() > Duration::from_millis(120))
                {
                    self.play(Sound::Bell);
                }
                if active {
                    self.bell_at = Some(Instant::now());
                    self.window.request_redraw();
                } else {
                    // Flag it in the tab bar instead of flashing the screen.
                    self.tabs[i].bell = true;
                    self.damage();
                }
            }
            TermEvent::Exit | TermEvent::ChildExit(_) => {
                if self.tabs.len() == 1 {
                    self.begin_power_off();
                } else {
                    self.close_tab(i);
                }
            }
            TermEvent::MouseCursorDirty | TermEvent::CursorBlinkingChange => {
                if active {
                    self.damage();
                }
            }
        }
    }

    fn title_changed(&mut self, active: bool) {
        if active {
            self.update_window_title();
        }
        if self.show_tab_bar() {
            self.damage();
        }
    }

    // ------------------------------------------------------------ drawing

    /// Everything on screen as quads, plus the menu's true-color swatches.
    fn build_cells(
        &mut self,
        now: Instant,
        dt: f32,
        blink_on: bool,
        overlay: bool,
    ) -> (grid::FrameCells, Vec<[f32; 4]>) {
        let (cells, chars) = {
            let term = self.tabs[self.active].session.term.lock();
            let matches = match self.search.as_mut() {
                Some(s) => {
                    s.advance_count(&term);
                    s.visible_matches(&term)
                }
                None => Vec::new(),
            };
            let marks = Marks {
                matches: &matches,
                current: self.search.as_ref().and_then(|s| s.current.as_ref()),
                link: self.hover_link.as_ref().map(|l| &l.0),
            };
            let cells = grid::build(
                &term,
                &mut self.renderer.raster,
                &self.palette,
                &self.layout,
                CursorStyle {
                    visible: blink_on || !self.focused,
                    focused: self.focused,
                    overlay,
                },
                &marks,
            );
            let chars = (self.crt.burn_in > 0.0 && self.crt.enabled && self.saver.is_none())
                .then(|| burn::screen_chars(&term));
            (cells, chars)
        };
        let mut cells = cells;
        if let Some(i) = self.partner() {
            let mut peer = self.layout;
            peer.origin_x = self.screen.origin_x;
            if i == self.panes.unwrap()[1] {
                peer.origin_x += (self.screen.cols - peer.cols) as f32 * peer.cell_w;
            }
            let term = self.tabs[i].session.term.lock();
            let second = grid::build(
                &term,
                &mut self.renderer.raster,
                &self.palette,
                &peer,
                CursorStyle {
                    visible: true,
                    focused: false,
                    overlay: false,
                },
                &Marks::default(),
            );
            cells.add_pane(second, &peer);
            let divider = (0..self.layout.rows).map(|row| {
                (
                    self.layout.cols,
                    row + self.screen.rows - self.layout.rows,
                    '│',
                    [0.45, 0.45, 0.45, 1.0],
                )
            });
            grid::draw_chars(
                divider,
                &mut self.renderer.raster,
                &self.screen,
                &mut cells.fg,
            );
        }
        match chars {
            Some((cols, rows, chars)) => {
                let since = (now - self.burn_at).as_secs_f32();
                if since >= 0.25 {
                    self.burn.update(cols, rows, &chars, since);
                    self.burn_at = now;
                }
                // Ghosts go under the live text. Their strength is in alpha:
                // they faintly lighten whatever is beneath (black or a
                // colored/inverse background) instead of replacing it,
                // which would stamp dark copies of old text into bright cells.
                let k = self.crt.burn_in * 0.25;
                let ghosts = self
                    .burn
                    .ghosts(&chars, 0.03)
                    .into_iter()
                    .map(|(c, r, ch, w)| (c, r, ch, [1.0, 1.0, 1.0, w * k]));
                let mut under = Vec::new();
                grid::draw_chars(ghosts, &mut self.renderer.raster, &self.layout, &mut under);
                cells.fg.splice(0..0, under);
            }
            None => self.burn_at = now,
        }
        if let Some(s) = &self.search {
            // Bottom row, unless the current match is there: then the top.
            let offset = self.session().term.lock().grid().display_offset();
            let last = self.layout.rows.saturating_sub(1);
            let on_last = s
                .current
                .as_ref()
                .and_then(|m| point_to_viewport(offset, *m.end()))
                .is_some_and(|p| p.line >= last);
            let row = if on_last {
                self.screen.rows - self.layout.rows
            } else {
                self.screen.rows - 1
            };
            let text = search::bar_text(s, self.screen.cols);
            grid::draw_find_bar(
                &text,
                row,
                &mut self.renderer.raster,
                &self.screen,
                &mut cells,
            );
        }
        if let Some(p) = &self.name_prompt {
            let text = p.bar_text(self.screen.cols);
            grid::draw_find_bar(
                &text,
                self.screen.rows - 1,
                &mut self.renderer.raster,
                &self.screen,
                &mut cells,
            );
        }
        if self.show_tab_bar() {
            let bar = self.tab_bar();
            grid::draw_tab_bar(
                &bar,
                self.active,
                &mut self.renderer.raster,
                &self.screen,
                &mut cells,
            );
        }
        if let Some(p) = &self.picker {
            let rows = p.rows(self.screen.rows);
            let top = (self.screen.rows - rows.len()) / 2;
            for (i, text) in rows.iter().enumerate() {
                grid::draw_find_bar(
                    text,
                    top + i,
                    &mut self.renderer.raster,
                    &self.screen,
                    &mut cells,
                );
            }
        }
        if self.toast.as_ref().is_some_and(|t| now >= t.until) {
            self.toast = None;
        }
        let mut swatches = Vec::new();
        if self.menu.is_some() || self.settings.is_some() || self.toast.is_some() {
            let metrics = self.menu_metrics();
            // Anything can change under the open panel: shortcuts, the
            // config file, the window size.
            if self.settings.is_some() {
                let ctx = self.menu_ctx();
                if let Some(settings) = self.settings.as_mut() {
                    settings.refresh(ctx, &metrics);
                }
            }
            let menu_px = self.menu_px();
            let mut panels: Vec<&menu::Panel> = Vec::new();
            if let Some(settings) = &self.settings {
                panels.extend(settings.draw_order(&metrics));
            }
            if let Some(menu) = &self.menu {
                panels.extend(menu.draw_order(&metrics));
            }
            if let Some(t) = &self.toast {
                panels.push(&t.panel);
            }
            swatches = grid::draw_overlay(
                &panels,
                &mut self.renderer.raster,
                menu_px,
                &metrics,
                now,
                &mut cells,
            );
        }

        if let Some((saver, ..)) = self.saver.as_mut() {
            saver.step(dt, self.screen.cols, self.screen.rows);
            let glyphs = saver.glyphs().into_iter().map(|g| {
                let v = g.bright;
                (g.col, g.row, g.ch, [v, v, v, 1.0])
            });
            cells = grid::FrameCells {
                bg: Vec::new(),
                fg: Vec::new(),
                clear: [0.0, 0.0, 0.0, 1.0],
                cursor: false,
                overlay: None,
            };
            grid::draw_chars(
                glyphs,
                &mut self.renderer.raster,
                &self.screen,
                &mut cells.fg,
            );
            swatches.clear();
        }
        (cells, swatches)
    }

    /// Nobody can see the window, and nothing needs its frames.
    fn hidden(&self) -> bool {
        self.occluded
            && self.power_off_at.is_none()
            && self.screenshot.is_none()
            && self.bench.is_none()
    }

    fn draw(&mut self) {
        if self.hidden() {
            return;
        }
        let now = Instant::now();
        if let Some(b) = self.bench.as_mut()
            && b.frame(now, now - self.last_frame)
        {
            if let Some(gpu) = self.renderer.gpu_report() {
                eprintln!("{gpu}");
            }
            self.bench = None;
            self.exit_now = true;
        }
        let dt = (now - self.last_frame).as_secs_f32().min(0.25);
        self.last_frame = now;
        let time = if self.screenshot_run && !self.crt.animate {
            0.0
        } else {
            (now - self.start).as_secs_f32()
        };

        let beam = if let Some(t0) = self.power_off_at {
            match power_off_curve((now - t0).as_secs_f32()) {
                Some(b) => b,
                None => {
                    self.exit_now = true;
                    [0.0, 0.0, 0.0]
                }
            }
        } else if let Some(t0) = self.power_on_at {
            power_on_curve((now - t0).as_secs_f32())
        } else {
            [1.0, 1.0, 0.0]
        };

        let blink_on = self.screenshot_run
            || ((now - self.blink_epoch).as_millis() / BLINK.as_millis()).is_multiple_of(2);
        // Menus, toasts, savers, burn-in and a running match count change
        // on their own. Everything else goes through `damage`.
        let dynamic = self.menu.is_some()
            || self.settings.is_some()
            || self.toast.is_some()
            || self.saver.is_some()
            || (self.crt.enabled && self.crt.burn_in > 0.0)
            || self.search.as_ref().is_some_and(Search::counting);
        // Anything that can cover the text must cover the cursor too, so
        // those frames draw it the normal way.
        let overlay = !self.crt.cursor_glow
            && self.crt.enabled
            && self.focused
            && !dynamic
            && self.search.is_none()
            && self.picker.is_none()
            && self.name_prompt.is_none();
        let key = PictureKey {
            blink: blink_on || !self.focused,
            atlas: self.renderer.raster.generation,
            overlay,
        };
        let changed = !self.picture.reusable(key, dynamic);
        if changed {
            let (cells, swatches) = self.build_cells(now, dt, blink_on, overlay);
            let (w, h) = self.renderer.size();
            self.picture = Picture {
                level: cells.picture_level(w as f32, h as f32),
                cells,
                swatches,
                key: (!dynamic).then_some(key),
            };
        }
        if self
            .degauss_at
            .is_some_and(|t| now - t > Duration::from_secs_f32(1.8))
        {
            self.degauss_at = None;
        }
        let degauss = self.degauss_at.map_or(-1.0, |t| (now - t).as_secs_f32());

        // The hum follows the picture's brightness; a sudden jump ticks.
        let level = self.picture.level;
        self.audio.set_load(level * 1.5);
        if self.sound.hum
            && (level - self.picture_level).abs() > 0.15
            && now - self.tick_at > Duration::from_millis(300)
        {
            self.tick_at = now;
            self.play(Sound::Tick);
        }
        self.picture_level = level;
        let c = &self.crt;
        let persist = phosphor_decay(c, dt);
        // Scanlines line up with the font's pixel rows: one per row (or per
        // 2, 4 rows) so each is at least 3 physical px tall.
        let period = if c.scanline_period > 0.0 {
            c.scanline_period * self.scale
        } else if let Some(n) = c.text_mode.rows() {
            // Text mode: one scanline per row of the character's pixels.
            (self.layout.cell_h / n as f32).max(2.0)
        } else {
            let ch = self.layout.cell_h;
            [16.0, 8.0, 4.0, 2.0]
                .into_iter()
                .map(|n| ch / n)
                .find(|&p| p >= 3.0)
                .unwrap_or(ch)
                .max(2.0)
        };
        let bell = self
            .bell_at
            .map_or(0.0, |t| (1.0 - (now - t).as_secs_f32() / 0.3).max(0.0));
        let subframes = self.beam_subframes();
        let animated =
            self.continuous() || (self.performance == config::Performance::Balanced && c.animate);
        let flicker = if animated { c.flicker } else { 0.0 };
        self.frames = self.frames.wrapping_add(1);
        let subframe = if subframes >= 2 {
            (self.frames % subframes as u64) as f32
        } else {
            0.0
        };
        let (w, h) = self.renderer.size();
        // Warm-up: 0 when switched on, approaching 1.
        let warm = match self.warm_at {
            Some(t0) if c.enabled && c.warm_up => {
                let w = 1.0 - (-(now - t0).as_secs_f32() / WARM_TAU).exp();
                if w > 0.995 {
                    self.warm_at = None;
                }
                w
            }
            _ => 1.0,
        };
        let resync = match self.mode_switch_at {
            Some(t0) if (now - t0).as_secs_f32() < MODE_SWITCH_SECS => (now - t0).as_secs_f32(),
            Some(_) => {
                self.mode_switch_at = None;
                -1.0
            }
            None => -1.0,
        };
        let ph = c.tint();
        let mut uniforms = CrtUniforms {
            a: [w as f32, h as f32, time, c.curvature],
            b: [c.scanlines, period, c.mask, c.bloom],
            c: [c.chromatic * self.scale, c.vignette, c.flicker, c.noise],
            d: [
                c.hum_bar,
                c.glass,
                c.brightness,
                c.phosphor.is_mono() as u32 as f32,
            ],
            e: [ph[0], ph[1], ph[2], c.enabled as u32 as f32],
            f: [beam[0], beam[1], beam[2], bell],
            // Fullscreen: square glass, no bezel, no rounded corners.
            g: if self.is_fullscreen() {
                [1.0, 0.0, 0.0, degauss]
            } else {
                [OVERSCAN, c.tube_curvature, TUBE_CORNER, degauss]
            },
            h: [
                self.layout.origin_y,
                match c.mask_type {
                    MaskType::Grille => 0.0,
                    MaskType::Slot => 1.0,
                    MaskType::Shadow => 2.0,
                },
                (c.tube_shape == TubeShape::Cylindrical) as u32 as f32,
                self.scale,
            ],
            i: [
                subframes as f32,
                subframe,
                // Mains flicker and the brightness slider (a perceptual
                // control, so it scales linear light by its 2.2 power).
                (1.0 - flicker * (0.5 + 0.5 * (time * 93.0 + (time * 13.0).sin() * 2.0).sin()))
                    * c.brightness.powf(2.2)
                    * (0.55 + 0.45 * warm),
                self.renderer.srgb_output() as u32 as f32,
            ],
            j: [c.ghosting, c.smear, c.dust, c.room_light],
            k: [c.tilt, c.pincushion, c.trapezoid, c.composite as u32 as f32],
            l: [warm, resync, 0.0, (self.frames % 2) as f32],
            m: [self.room_avg[0], self.room_avg[1], self.room_avg[2], 0.0],
            cursor: [[0.0; 4]; 5],
            swatch: [[0.0; 4]; MAX_SWATCHES],
        };
        if let Some(o) = self.picture.cells.overlay.filter(|_| blink_on) {
            let [r, g, b, _] = o.color;
            let kind = if o.block { 2.0 } else { 1.0 };
            uniforms.cursor = [
                o.rect,
                [r, g, b, kind],
                o.fg,
                o.bg,
                self.picture.cells.clear,
            ];
        }
        for (slot, r) in uniforms.swatch.iter_mut().zip(&self.picture.swatches) {
            *slot = [
                r[0] / w as f32,
                r[1] / h as f32,
                r[2] / w as f32,
                r[3] / h as f32,
            ];
        }
        if !animated {
            uniforms.c[2] = 0.0; // no flicker
            uniforms.c[3] = 0.0; // no noise
            uniforms.d[0] = 0.0; // no hum bar
        }
        if self.performance == config::Performance::Battery {
            uniforms.b[3] = 0.0;
        }
        let capturing = self.screenshot.as_ref().is_some_and(|(at, _)| now >= *at);
        if capturing {
            self.renderer.capture = self.screenshot.as_ref().map(|(_, p)| p.clone());
        }
        let presented = self.renderer.render(
            &self.picture.cells,
            changed,
            &persist,
            c.bloom_spread * self.scale,
            c.enabled && uniforms.b[3] > 0.0,
            &uniforms,
        );
        if !presented {
            // The GPU never got this picture: send it again next time.
            self.picture.key = None;
        }
        if let Some(b) = self.bench.as_mut() {
            b.cpu(now.elapsed().saturating_sub(self.renderer.waited));
        }
        if capturing && presented {
            self.screenshot = None;
            self.exit_now = true;
        }
    }
}

/// `RETROTERM_BENCH=SECS`: with vsync off, time every frame for SECS seconds
/// (after a 2 s warm-up that skips the power-on animation), print the
/// statistics to stderr and exit.
struct Bench {
    start: Instant,
    secs: f32,
    times: Vec<f32>,
    /// CPU milliseconds spent drawing each frame, without display waits.
    cpu: Vec<f32>,
}

impl Bench {
    const WARMUP: Duration = Duration::from_secs(2);

    fn from_env(now: Instant) -> Option<Self> {
        let secs = std::env::var("RETROTERM_BENCH").ok()?.parse::<f32>().ok()?;
        Some(Bench {
            start: now + Self::WARMUP,
            secs: secs.max(1.0),
            times: Vec::new(),
            cpu: Vec::new(),
        })
    }

    /// Record the CPU time of a measured frame.
    fn cpu(&mut self, time: Duration) {
        if !self.times.is_empty() {
            self.cpu.push(time.as_secs_f32() * 1000.0);
        }
    }

    /// Record one frame interval; true when the run is over.
    fn frame(&mut self, now: Instant, interval: Duration) -> bool {
        // Shader compilation can make the frame straddling the warm-up
        // boundary longer than the whole measurement window.
        if now < self.start {
            return false;
        }
        if now - interval < self.start {
            self.start = now;
            return false;
        }
        self.times.push(interval.as_secs_f32() * 1000.0);
        if (now - self.start).as_secs_f32() < self.secs {
            return false;
        }
        let mut t = std::mem::take(&mut self.times);
        t.sort_by(f32::total_cmp);
        let pct = |p: f32| t[((t.len() - 1) as f32 * p).round() as usize];
        let mean = t.iter().sum::<f32>() / t.len() as f32;
        let cpu = self.cpu.iter().sum::<f32>() / self.cpu.len().max(1) as f32;
        eprintln!(
            "bench: {} frames, mean {mean:.2} ms ({:.0} fps), p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, cpu {cpu:.3} ms",
            t.len(),
            1000.0 / mean,
            pct(0.5),
            pct(0.95),
            pct(0.99),
        );
        true
    }
}

/// Persistence settings for this frame. Each phosphor fades along its own
/// curve: amber has a long tail, white a short one, and on a color tube red
/// lingers longest and blue fades first.
fn phosphor_decay(c: &CrtConfig, dt: f32) -> PersistUniforms {
    let (tail, rgb) = match c.phosphor {
        Phosphor::Green | Phosphor::Mint | Phosphor::Custom => (0.25, [1.0, 1.0, 1.0]),
        Phosphor::Amber => (0.45, [1.0, 1.0, 1.0]),
        Phosphor::White | Phosphor::BlueWhite => (0.15, [1.0, 1.0, 1.0]),
        Phosphor::Color => (0.10, [1.0, 0.6, 0.3]),
    };
    let on = c.enabled && c.persistence > 0.0;
    PersistUniforms {
        a: [dt, c.persistence, tail, on as u32 as f32],
        b: [rgb[0], rgb[1], rgb[2], 0.0],
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match self.init(event_loop) {
            Ok(s) => self.state = Some(s),
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if let (StartCause::ResumeTimeReached { .. }, Some(st)) = (cause, &self.state)
            && !st.hidden()
        {
            st.window.request_redraw();
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
        if let Some(st) = self.state.as_mut() {
            match event {
                UserEvent::Term(id, ev) => {
                    log::debug!("term event (tab {id}): {ev:?}");
                    st.on_term_event(id, ev);
                }
                UserEvent::Update(ev) => st.on_update_event(ev),
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        if !matches!(
            event,
            WindowEvent::RedrawRequested | WindowEvent::CursorMoved { .. }
        ) {
            log::debug!("window event: {event:?}");
        }
        match event {
            WindowEvent::CloseRequested => st.begin_power_off(),
            WindowEvent::Destroyed => st.exit_now = true,
            WindowEvent::Resized(size) => {
                let changed = st.renderer.size() != (size.width.max(1), size.height.max(1));
                st.renderer.resize(size.width, size.height);
                st.relayout();
                if changed {
                    st.resize_at = Some(Instant::now());
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                st.scale = scale_factor as f32;
                st.set_font_px(st.font_px);
            }
            WindowEvent::ModifiersChanged(m) => {
                st.mods = m.state();
                st.update_hover_link();
            }
            WindowEvent::Focused(f) => {
                st.focused = f;
                st.send_focus(f);
                if !f {
                    st.held_button = None;
                }
                st.damage();
            }
            WindowEvent::Occluded(o) => {
                st.occluded = o;
                if !o {
                    st.damage();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => st.on_key(&event),
            WindowEvent::CursorMoved { position, .. } => st.on_mouse_move(position),
            WindowEvent::MouseInput { state, button, .. } => st.on_mouse_button(button, state),
            WindowEvent::MouseWheel { delta, .. } => st.on_wheel(delta),
            WindowEvent::RedrawRequested => st.draw(),
            _ => {}
        }
        if st.exit_now {
            event_loop.exit();
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(st) = self.state.as_mut()
            && !st.screenshot_run
        {
            st.persist();
            if let Err(e) = st.save_workspace() {
                log::error!("save workspace: {e:#}");
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        // A hidden window may get no frames, so the power-off can't rely on
        // drawing one to finish.
        let power_off = Duration::from_secs_f32(POWER_OFF_SECS);
        if st.exit_now || st.power_off_at.is_some_and(|t| t.elapsed() > 2 * power_off) {
            event_loop.exit();
            return;
        }
        if st.search_due.is_some_and(|t| Instant::now() >= t) {
            st.search_find(Direction::Left);
        }
        st.reload(Instant::now());
        st.sync_hum();
        st.sync_switches();
        if st
            .resize_at
            .is_some_and(|t| Instant::now() - t >= RESIZE_SETTLE)
        {
            st.resize_at = None;
            st.mode_switch();
        }
        st.audio.idle(Instant::now());
        st.check_saver(Instant::now());
        let save_due = st.autosave(Instant::now());
        if st.hidden() {
            // Keep the timers above going, without drawing.
            let next = Instant::now() + HIDDEN_WAKE;
            let next = [st.search_due, save_due]
                .into_iter()
                .flatten()
                .fold(next, Instant::min);
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        } else if st.animating() {
            // Vsync paces this. The timer is for a hidden window whose
            // frames the compositor holds back.
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + HIDDEN_WAKE));
            st.window.request_redraw();
        } else {
            // Idle: wake only for the next cursor blink or a pending save.
            let since = Instant::now() - st.blink_epoch;
            let n = since.as_millis() / BLINK.as_millis() + 1;
            let mut next = st.blink_epoch + BLINK * n as u32;
            if st.performance == config::Performance::Balanced && st.crt.enabled && st.crt.animate {
                next = next.min(st.last_frame + Duration::from_millis(125));
            }
            if let Some(due) = st.search_due {
                next = next.min(due);
            }
            if let Some(due) = save_due {
                next = next.min(due);
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }
}

/// The menu key for a key press, if it has one.
fn menu_key(key: &Key, m: ModifiersState) -> Option<menu::Key> {
    match key {
        Key::Named(NamedKey::Escape | NamedKey::ContextMenu) => Some(menu::Key::Escape),
        Key::Named(NamedKey::ArrowUp) => Some(menu::Key::Up),
        Key::Named(NamedKey::ArrowDown) => Some(menu::Key::Down),
        Key::Named(NamedKey::Tab) if m.shift_key() => Some(menu::Key::PrevTab),
        Key::Named(NamedKey::Tab) => Some(menu::Key::NextTab),
        Key::Named(NamedKey::ArrowLeft) => Some(menu::Key::Left),
        Key::Named(NamedKey::ArrowRight) => Some(menu::Key::Right),
        Key::Named(NamedKey::Enter | NamedKey::Space) => Some(menu::Key::Enter),
        Key::Character(c) if !m.control_key() && !m.alt_key() && !m.super_key() => {
            c.chars().next().map(menu::Key::Char)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchmark_skips_frame_spanning_warmup() {
        let now = Instant::now();
        let mut bench = Bench {
            start: now,
            secs: 1.0,
            times: Vec::new(),
            cpu: Vec::new(),
        };
        let first = now + Duration::from_secs(2);
        assert!(!bench.frame(first, Duration::from_secs(3)));
        assert!(bench.times.is_empty());
        assert!(!bench.frame(first + Duration::from_millis(30), Duration::from_millis(30)));
        assert_eq!(bench.times.len(), 1);
    }

    #[test]
    fn picture_is_reused_until_something_changes() {
        let key = PictureKey {
            blink: true,
            atlas: 1,
            overlay: false,
        };
        let off = PictureKey {
            blink: false,
            ..key
        };
        let mut p = Picture::default();
        assert!(!p.reusable(key, false), "nothing built yet");
        p.key = Some(key);
        assert!(p.reusable(key, false));
        assert!(!p.reusable(key, true), "menus and savers always rebuild");
        assert!(!p.reusable(PictureKey { atlas: 2, ..key }, false));
        assert!(!p.reusable(
            PictureKey {
                overlay: true,
                ..key
            },
            false
        ));
        assert!(p.reusable(off, false), "no cursor to blink");
        p.cells.cursor = true;
        assert!(!p.reusable(off, false), "cursor blinked");
    }

    #[test]
    fn embedded_icon_decodes() {
        assert!(window_icon().is_some());
    }

    #[test]
    fn power_curves_start_and_end_sensibly() {
        let first = power_on_curve(0.0);
        assert!(first[1] < 0.01 && first[2] == 1.0);
        assert_eq!(power_on_curve(POWER_ON_SECS), [1.0, 1.0, 0.0]);
        let off0 = power_off_curve(0.0).unwrap();
        assert!((off0[0] - 1.0).abs() < 1e-6 && (off0[1] - 1.0).abs() < 1e-6);
        assert!(power_off_curve(POWER_OFF_SECS + 0.01).is_none());
    }
}
