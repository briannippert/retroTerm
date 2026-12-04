//! Window, event handling and frame orchestration.

use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{TermMode, viewport_to_point};
use anyhow::{Context, Result};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{
    ElementState, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::config::{Config, CrtConfig};
use crate::input::{Mods, encode_key, encode_mouse, encode_paste, mouse_btn};
use crate::menu::{self, Action, Menu, MenuContext};
use crate::render::atlas::FontRaster;
use crate::render::crt::CrtUniforms;
use crate::render::grid::{self, CursorStyle, Palette};
use crate::render::{Layout, OVERSCAN, Renderer, crt_map};
use crate::session::{Session, TermSize, UserEvent};

const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const BLINK: Duration = Duration::from_millis(530);
const POWER_ON_SECS: f32 = 0.9;
const POWER_OFF_SECS: f32 = 0.75;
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
    proxy: EventLoopProxy<UserEvent>,
    state: Option<State>,
    pub error: Option<anyhow::Error>,
}

struct State {
    window: Arc<Window>,
    renderer: Renderer,
    session: Session,
    layout: Layout,
    palette: Palette,
    crt: CrtConfig,
    font_px: f32,
    scale: f32,
    mods: ModifiersState,
    focused: bool,
    mouse: PhysicalPosition<f64>,
    selecting: bool,
    menu: Option<Menu>,
    swallow_release: bool,
    click_count: u8,
    last_click: Option<(Instant, (usize, usize))>,
    held_button: Option<u8>,
    last_report_cell: Option<(usize, usize)>,
    scroll_acc: f64,
    clipboard: Option<arboard::Clipboard>,
    start: Instant,
    last_frame: Instant,
    last_damage: Instant,
    blink_epoch: Instant,
    power_on_at: Option<Instant>,
    power_off_at: Option<Instant>,
    bell_at: Option<Instant>,
    exit_now: bool,
    /// RETROTERM_SCREENSHOT: (when, path) to capture one frame then quit.
    screenshot: Option<(Instant, std::path::PathBuf)>,
}

impl App {
    pub fn new(cfg: Config, proxy: EventLoopProxy<UserEvent>) -> Self {
        App {
            cfg,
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
        let layout = Layout::new(pw, ph, renderer.raster.cell_w, renderer.raster.cell_h);
        let session = Session::new(
            &self.cfg,
            TermSize {
                columns: layout.cols,
                lines: layout.rows,
            },
            (layout.cell_w, layout.cell_h),
            self.proxy.clone(),
        )?;
        let clipboard = arboard::Clipboard::new()
            .map_err(|e| log::warn!("clipboard unavailable: {e}"))
            .ok();

        let now = Instant::now();
        window.request_redraw();
        Ok(State {
            window,
            renderer,
            session,
            layout,
            palette: Palette::default(),
            crt: self.cfg.crt.clone(),
            font_px: self.cfg.font.size,
            scale,
            mods: ModifiersState::empty(),
            focused: true,
            mouse: PhysicalPosition::new(0.0, 0.0),
            selecting: false,
            menu: None,
            swallow_release: false,
            click_count: 0,
            last_click: None,
            held_button: None,
            last_report_cell: None,
            scroll_acc: 0.0,
            clipboard,
            start: now,
            last_frame: now,
            last_damage: now,
            blink_epoch: now,
            power_on_at: (self.cfg.crt.power_on && self.cfg.crt.enabled).then_some(now),
            power_off_at: None,
            bell_at: None,
            exit_now: false,
            screenshot: std::env::var_os("RETROTERM_SCREENSHOT").map(|p| {
                let delay = std::env::var("RETROTERM_SCREENSHOT_DELAY")
                    .ok()
                    .and_then(|d| d.parse::<f32>().ok())
                    .unwrap_or(2.5);
                (now + Duration::from_secs_f32(delay), p.into())
            }),
        })
    }
}

impl State {
    fn relayout(&mut self) {
        let (w, h) = self.renderer.size();
        let layout = Layout::new(
            w,
            h,
            self.renderer.raster.cell_w,
            self.renderer.raster.cell_h,
        );
        let grid_changed = (layout.cols, layout.rows) != (self.layout.cols, self.layout.rows)
            || layout.cell_w != self.layout.cell_w
            || layout.cell_h != self.layout.cell_h;
        self.layout = layout;
        if grid_changed {
            self.session.resize(
                TermSize {
                    columns: layout.cols,
                    lines: layout.rows,
                },
                (layout.cell_w, layout.cell_h),
            );
        }
        self.damage();
    }

    fn set_font_px(&mut self, px: f32) {
        self.font_px = px.clamp(8.0, 96.0);
        self.renderer.raster.set_size(self.font_px * self.scale);
        self.relayout();
    }

    fn damage(&mut self) {
        self.last_damage = Instant::now();
        self.window.request_redraw();
    }

    fn begin_power_off(&mut self) {
        if self.power_off_at.is_some() {
            self.exit_now = true;
        } else if self.crt.enabled && self.crt.power_on {
            self.power_off_at = Some(Instant::now());
            self.window.request_redraw();
        } else {
            self.exit_now = true;
        }
    }

    fn animating(&self) -> bool {
        let now = Instant::now();
        (self.crt.enabled && self.crt.animate)
            || self
                .power_on_at
                .is_some_and(|t| now - t < Duration::from_secs_f32(POWER_ON_SECS))
            || self.power_off_at.is_some()
            || self
                .bell_at
                .is_some_and(|t| now - t < Duration::from_millis(300))
            || now - self.last_damage < SETTLE
            || self.screenshot.is_some()
    }

    // ------------------------------------------------------------ clipboard

    fn copy(&mut self) {
        let text = self.session.term.lock().selection_to_string();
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
            .session
            .term
            .lock()
            .mode()
            .contains(TermMode::BRACKETED_PASTE);
        self.session.write(encode_paste(&text, bracketed));
    }

    // ------------------------------------------------------------ keyboard

    fn on_key(&mut self, ev: &KeyEvent) {
        if ev.state != ElementState::Pressed {
            return;
        }
        let m = self.mods;

        if self.menu.is_some() {
            match &ev.logical_key {
                Key::Named(NamedKey::Escape) => self.close_menu(),
                Key::Named(NamedKey::ArrowUp) => self.menu_hover(-1),
                Key::Named(NamedKey::ArrowDown) | Key::Named(NamedKey::Tab) => self.menu_hover(1),
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                    if let Some(action) = self.menu.as_ref().and_then(|m| m.hovered_action()) {
                        self.close_menu();
                        self.perform(action);
                    }
                }
                _ => self.close_menu(),
            }
            return;
        }

        if m.control_key()
            && m.shift_key()
            && let PhysicalKey::Code(code) = ev.physical_key
        {
            let action = match code {
                KeyCode::KeyC => Some(Action::Copy),
                KeyCode::KeyV => Some(Action::Paste),
                KeyCode::KeyP => Some(Action::Phosphor(self.crt.phosphor.next())),
                KeyCode::KeyE => Some(Action::ToggleEffects),
                KeyCode::Equal | KeyCode::NumpadAdd => Some(Action::FontLarger),
                KeyCode::Minus | KeyCode::NumpadSubtract => Some(Action::FontSmaller),
                KeyCode::Digit0 => Some(Action::FontReset),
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
                    .session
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
                    self.session.term.lock().scroll_display(scroll);
                    self.damage();
                    return;
                }
            }
        }

        let bytes = {
            let term = self.session.term.lock();
            let app_cursor = term.mode().contains(TermMode::APP_CURSOR);
            encode_key(
                &ev.logical_key,
                ev.text.as_deref(),
                Mods::from(m),
                app_cursor,
            )
        };
        if let Some(bytes) = bytes {
            {
                let mut term = self.session.term.lock();
                term.scroll_display(Scroll::Bottom);
                term.selection = None;
            }
            self.blink_epoch = Instant::now();
            self.session.write(bytes);
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::Copy => self.copy(),
            Action::Paste => self.paste(),
            Action::SelectAll => {
                let mut term = self.session.term.lock();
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
                let mut term = self.session.term.lock();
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
            }
            Action::Quit => self.begin_power_off(),
        }
        self.damage();
    }

    fn open_menu(&mut self) {
        let has_selection = self
            .session
            .term
            .lock()
            .selection
            .as_ref()
            .is_some_and(|s| !s.is_empty());
        let ctx = MenuContext {
            has_selection,
            can_paste: self.clipboard.is_some(),
            phosphor: self.crt.phosphor,
            effects: self.crt.enabled,
            fullscreen: self.window.fullscreen().is_some(),
        };
        let (col, row, _) = self.mouse_cell();
        let mut menu = Menu::open(
            menu::entries(&ctx),
            col,
            row,
            self.layout.cols,
            self.layout.rows,
        );
        menu.hover_at(col, row);
        self.menu = Some(menu);
        self.damage();
    }

    fn close_menu(&mut self) {
        if self.menu.take().is_some() {
            self.damage();
        }
    }

    fn menu_hover(&mut self, delta: i32) {
        if let Some(m) = self.menu.as_mut() {
            m.move_hover(delta);
        }
        self.damage();
    }

    /// Mouse handling while the menu is open; always consumes the event.
    fn menu_mouse_button(&mut self, button: MouseButton, state: ElementState) {
        let (col, row, _) = self.mouse_cell();
        match (button, state) {
            (MouseButton::Right, ElementState::Pressed) => self.open_menu(),
            (MouseButton::Left, ElementState::Released) => {
                let Some(menu) = self.menu.as_ref() else {
                    return;
                };
                if let Some(action) = menu.item_at(col, row).and_then(|i| menu.action(i)) {
                    self.close_menu();
                    self.perform(action);
                } else if !menu.contains(col, row) {
                    self.close_menu();
                }
            }
            (_, ElementState::Pressed)
                if self.menu.as_ref().is_some_and(|m| !m.contains(col, row)) =>
            {
                self.close_menu();
                // Swallow the matching release too.
                self.swallow_release = true;
            }
            _ => {}
        }
    }

    fn font_size_default(&self) -> f32 {
        Config::default().font.size
    }

    // ------------------------------------------------------------ mouse

    /// Viewport cell under the mouse, following the CRT warp:
    /// (column, row, past the cell midpoint).
    fn mouse_cell(&self) -> (usize, usize, bool) {
        let (w, h) = self.renderer.size();
        let uv = [
            self.mouse.x as f32 / w as f32,
            self.mouse.y as f32 / h as f32,
        ];
        let t = if self.crt.enabled {
            crt_map(uv, self.crt.curvature, OVERSCAN)
        } else {
            uv
        };
        self.layout.cell_at(t[0] * w as f32, t[1] * h as f32)
    }

    /// Terminal grid point under the mouse (accounts for scrollback).
    fn mouse_point(&self) -> (Point, Side) {
        let (col, row, right) = self.mouse_cell();
        let offset = self.session.term.lock().grid().display_offset();
        let point = viewport_to_point(offset, Point::new(row, Column(col)));
        (point, if right { Side::Right } else { Side::Left })
    }

    /// Whether mouse events go to the application. Shift overrides, so
    /// text can still be selected inside mouse-aware programs.
    fn reporting_mouse(&self) -> bool {
        !self.mods.shift_key()
            && self
                .session
                .term
                .lock()
                .mode()
                .intersects(TermMode::MOUSE_MODE)
    }

    fn report_mouse(&self, button: u8, pressed: bool, motion: bool) {
        let (col, row, _) = self.mouse_cell();
        let sgr = self
            .session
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
            self.session.write(bytes);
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

        if self.menu.is_some() {
            self.menu_mouse_button(button, state);
            return;
        }
        if self.swallow_release && !pressed {
            self.swallow_release = false;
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
                self.session.term.lock().selection = Some(Selection::new(ty, point, side));
                self.selecting = true;
                self.damage();
            }
            (MouseButton::Left, ElementState::Released) => {
                self.selecting = false;
                let mut term = self.session.term.lock();
                if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                    term.selection = None;
                }
                drop(term);
                self.damage();
            }
            (MouseButton::Middle, ElementState::Pressed) => self.paste(),
            (MouseButton::Right, ElementState::Pressed) => self.open_menu(),
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, pos: PhysicalPosition<f64>) {
        self.mouse = pos;
        if self.menu.is_some() {
            let (col, row, _) = self.mouse_cell();
            if self.menu.as_mut().is_some_and(|m| m.hover_at(col, row)) {
                self.damage();
            }
            return;
        }
        if self.held_button.is_some() || self.reporting_mouse() {
            let mode = *self.session.term.lock().mode();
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
            if let Some(sel) = self.session.term.lock().selection.as_mut() {
                sel.update(point, side);
            }
            self.damage();
        }
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        if self.menu.is_some() {
            self.close_menu();
            return;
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

        let mut term = self.session.term.lock();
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
            self.session.write(bytes);
        } else {
            term.scroll_display(Scroll::Delta(whole));
            drop(term);
            self.damage();
        }
    }

    // ------------------------------------------------------------ terminal events

    fn on_term_event(&mut self, ev: TermEvent) {
        match ev {
            TermEvent::Wakeup => self.damage(),
            TermEvent::Title(t) => self.window.set_title(&t),
            TermEvent::ResetTitle => self.window.set_title("retroTerm"),
            TermEvent::PtyWrite(s) => self.session.write(s.into_bytes()),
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
                self.session.write(fmt(&text).into_bytes());
            }
            TermEvent::ColorRequest(index, fmt) => {
                let rgb = {
                    let term = self.session.term.lock();
                    self.palette.get(term.colors(), index)
                };
                self.session.write(fmt(rgb).into_bytes());
            }
            TermEvent::TextAreaSizeRequest(fmt) => {
                let size = TermSize {
                    columns: self.layout.cols,
                    lines: self.layout.rows,
                }
                .window_size(self.layout.cell_w, self.layout.cell_h);
                self.session.write(fmt(size).into_bytes());
            }
            TermEvent::Bell => {
                self.bell_at = Some(Instant::now());
                self.window.request_redraw();
            }
            TermEvent::Exit | TermEvent::ChildExit(_) => self.begin_power_off(),
            TermEvent::MouseCursorDirty | TermEvent::CursorBlinkingChange => self.damage(),
        }
    }

    // ------------------------------------------------------------ drawing

    fn draw(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().min(0.25);
        self.last_frame = now;
        let time = (now - self.start).as_secs_f32();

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

        let blink_on = ((now - self.blink_epoch).as_millis() / BLINK.as_millis()).is_multiple_of(2);
        let cells = {
            let term = self.session.term.lock();
            grid::build(
                &term,
                &mut self.renderer.raster,
                &self.palette,
                &self.layout,
                CursorStyle {
                    visible: blink_on || !self.focused,
                    focused: self.focused,
                },
            )
        };
        let mut cells = cells;
        if let Some(menu) = &self.menu {
            grid::draw_menu(menu, &mut self.renderer.raster, &self.layout, &mut cells);
        }

        let c = &self.crt;
        let decay = if c.enabled && c.persistence > 0.0 {
            (-dt / c.persistence).exp()
        } else {
            0.0
        };
        let period = if c.scanline_period > 0.0 {
            c.scanline_period * self.scale
        } else {
            (self.layout.cell_h / 8.0).max(2.0)
        };
        let bell = self
            .bell_at
            .map_or(0.0, |t| (1.0 - (now - t).as_secs_f32() / 0.3).max(0.0));
        let (w, h) = self.renderer.size();
        let ph = c.phosphor.rgb();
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
            g: [OVERSCAN, c.tube_curvature, 0.0, 0.0],
        };
        if !c.animate {
            uniforms.c[2] = 0.0; // no flicker
            uniforms.c[3] = 0.0; // no noise
            uniforms.d[0] = 0.0; // no hum bar
        }
        let capturing = self.screenshot.as_ref().is_some_and(|(at, _)| now >= *at);
        if capturing {
            self.renderer.capture = self.screenshot.as_ref().map(|(_, p)| p.clone());
        }
        let presented = self
            .renderer
            .render(&cells, decay, c.bloom_spread * self.scale, &uniforms);
        if capturing && presented {
            self.screenshot = None;
            self.exit_now = true;
        }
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
        if let (StartCause::ResumeTimeReached { .. }, Some(st)) = (cause, &self.state) {
            st.window.request_redraw();
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
        if let Some(st) = self.state.as_mut() {
            let UserEvent::Term(ev) = event;
            log::debug!("term event: {ev:?}");
            st.on_term_event(ev);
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
            WindowEvent::Resized(size) => {
                st.renderer.resize(size.width, size.height);
                st.relayout();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                st.scale = scale_factor as f32;
                st.set_font_px(st.font_px);
            }
            WindowEvent::ModifiersChanged(m) => st.mods = m.state(),
            WindowEvent::Focused(f) => {
                st.focused = f;
                if st
                    .session
                    .term
                    .lock()
                    .mode()
                    .contains(TermMode::FOCUS_IN_OUT)
                {
                    st.session
                        .write(if f { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
                }
                if !f {
                    st.held_button = None;
                }
                st.damage();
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

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        if st.exit_now {
            event_loop.exit();
            return;
        }
        if st.animating() {
            event_loop.set_control_flow(ControlFlow::Wait);
            st.window.request_redraw();
        } else {
            // Idle: wake only for the next cursor blink.
            let since = Instant::now() - st.blink_epoch;
            let n = since.as_millis() / BLINK.as_millis() + 1;
            let next = st.blink_epoch + BLINK * n as u32;
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
