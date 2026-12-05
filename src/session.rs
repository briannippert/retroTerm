//! Shell process + terminal state, driven by alacritty_terminal's PTY thread.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use alacritty_terminal::event::{Event, EventListener, Notify, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{self, Term};
use alacritty_terminal::tty;
use anyhow::Result;
use winit::event_loop::EventLoopProxy;

use crate::config::ShellConfig;

/// Identifies a tab's session; events from its PTY thread carry it.
pub type TabId = u64;

#[derive(Debug)]
pub enum UserEvent {
    Term(TabId, Event),
    Update(crate::update::Event),
}

#[derive(Clone)]
pub struct EventProxy(EventLoopProxy<UserEvent>, TabId);

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.send_event(UserEvent::Term(self.1, event));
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
    /// The shell's process id, where the platform exposes it.
    #[allow(dead_code)]
    pid: Option<u32>,
}

pub struct SessionOptions<'a> {
    pub shell: &'a ShellConfig,
    pub scrollback: usize,
    pub working_directory: Option<PathBuf>,
}

impl Session {
    pub fn new(
        id: TabId,
        opts: SessionOptions,
        size: TermSize,
        cell: (f32, f32),
        proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self> {
        tty::setup_env();
        let shell = opts
            .shell
            .program
            .clone()
            .map(|p| tty::Shell::new(p, opts.shell.args.clone()));
        let mut env = HashMap::new();
        env.insert("TERM_PROGRAM".to_string(), "retroterm".to_string());
        let scrollback = opts.scrollback;
        let opts = tty::Options {
            shell,
            working_directory: opts.working_directory.filter(|d| d.is_dir()),
            drain_on_exit: true,
            env,
            // Quote `-e` arguments by C runtime rules, as Alacritty does.
            #[cfg(windows)]
            escape_args: true,
        };

        let term_cfg = term::Config {
            scrolling_history: scrollback,
            ..Default::default()
        };
        let listener = EventProxy(proxy, id);
        let term = Arc::new(FairMutex::new(Term::new(term_cfg, &size, listener.clone())));

        let pty = tty::new(&opts, size.window_size(cell.0, cell.1), 0)?;
        #[cfg(unix)]
        let pid = Some(pty.child().id());
        #[cfg(not(unix))]
        let pid = None;
        let event_loop = EventLoop::new(term.clone(), listener, pty, opts.drain_on_exit, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();

        Ok(Session {
            term,
            notifier,
            pid,
        })
    }

    /// The shell's current directory, so a new tab can start there.
    /// Only Linux exposes it cheaply (via /proc).
    pub fn cwd(&self) -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        {
            self.pid
                .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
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
