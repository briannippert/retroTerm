//! Shell process + terminal state, driven by alacritty_terminal's PTY thread.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use alacritty_terminal::event::{Event, EventListener, Notify, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{self, Term};
use alacritty_terminal::tty;
use anyhow::Result;
use winit::event_loop::EventLoopProxy;

use crate::config::Config;

#[derive(Debug)]
pub enum UserEvent {
    Term(Event),
}

#[derive(Clone)]
pub struct EventProxy(EventLoopProxy<UserEvent>);

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.send_event(UserEvent::Term(event));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermSize {
    pub columns: usize,
    pub lines: usize,
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

impl TermSize {
    pub fn window_size(&self, cell_w: f32, cell_h: f32) -> WindowSize {
        WindowSize {
            num_lines: self.lines as u16,
            num_cols: self.columns as u16,
            cell_width: cell_w as u16,
            cell_height: cell_h as u16,
        }
    }
}

pub struct Session {
    pub term: Arc<FairMutex<Term<EventProxy>>>,
    notifier: Notifier,
}

impl Session {
    pub fn new(
        cfg: &Config,
        size: TermSize,
        cell: (f32, f32),
        proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self> {
        tty::setup_env();
        let shell = cfg
            .shell
            .program
            .clone()
            .map(|p| tty::Shell::new(p, cfg.shell.args.clone()));
        let mut env = HashMap::new();
        env.insert("TERM_PROGRAM".to_string(), "retroterm".to_string());
        let opts = tty::Options {
            shell,
            working_directory: None,
            drain_on_exit: true,
            env,
            // Quote `-e` arguments by C runtime rules, as Alacritty does.
            #[cfg(windows)]
            escape_args: true,
        };

        let term_cfg = term::Config {
            scrolling_history: cfg.scrollback.0,
            ..Default::default()
        };
        let listener = EventProxy(proxy);
        let term = Arc::new(FairMutex::new(Term::new(term_cfg, &size, listener.clone())));

        let pty = tty::new(&opts, size.window_size(cell.0, cell.1), 0)?;
        let event_loop = EventLoop::new(term.clone(), listener, pty, opts.drain_on_exit, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();

        Ok(Session { term, notifier })
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.notifier.notify(bytes);
    }

    pub fn resize(&self, size: TermSize, cell: (f32, f32)) {
        self.term.lock().resize(size);
        let _ = self
            .notifier
            .0
            .send(Msg::Resize(size.window_size(cell.0, cell.1)));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.notifier.0.send(Msg::Shutdown);
    }
}
