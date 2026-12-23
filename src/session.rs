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
pub struct EventProxy(EventSink, TabId);

#[derive(Clone)]
enum EventSink {
    Window(EventLoopProxy<UserEvent>),
    #[cfg(test)]
    Test(std::sync::mpsc::Sender<UserEvent>),
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        match &self.0 {
            EventSink::Window(proxy) => {
                let _ = proxy.send_event(UserEvent::Term(self.1, event));
            }
            #[cfg(test)]
            EventSink::Test(sender) => {
                let _ = sender.send(UserEvent::Term(self.1, event));
            }
        }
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
    pid: Option<u32>,
    /// The terminal's controlling side, to ask what's in the foreground.
    #[cfg(unix)]
    pty: std::fs::File,
    /// `pid` is macOS's login(1), with the shell as its child.
    #[cfg(unix)]
    login: bool,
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
        Self::with_listener(opts, size, cell, EventProxy(EventSink::Window(proxy), id))
    }

    fn with_listener(
        opts: SessionOptions,
        size: TermSize,
        cell: (f32, f32),
        listener: EventProxy,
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
        let term = Arc::new(FairMutex::new(Term::new(term_cfg, &size, listener.clone())));

        let pty = tty::new(&opts, size.window_size(cell.0, cell.1), 0)?;
        #[cfg(unix)]
        let pid = Some(pty.child().id());
        #[cfg(windows)]
        let pid = pty.child_watcher().pid().map(|p| p.get());
        #[cfg(unix)]
        let master = pty.file().try_clone()?;
        let event_loop = EventLoop::new(term.clone(), listener, pty, opts.drain_on_exit, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();

        Ok(Session {
            term,
            notifier,
            pid,
            #[cfg(unix)]
            pty: master,
            #[cfg(unix)]
            login: cfg!(target_os = "macos") && opts.shell.is_none(),
        })
    }

    /// The program running in the shell, or None while it's at its prompt.
    pub fn running(&self) -> Option<String> {
        #[cfg(unix)]
        {
            crate::process::foreground(&self.pty, self.pid?, self.login)
        }
        #[cfg(windows)]
        {
            crate::process::child_of(self.pid?)
        }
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line, Point};
    use alacritty_terminal::term::TermMode;
    use std::time::{Duration, Instant};

    fn text(session: &Session) -> String {
        let term = session.term.lock();
        let grid = term.grid();
        (0..grid.screen_lines())
            .map(|line| {
                (0..grid.columns())
                    .map(|col| grid[Point::new(Line(line as i32), Column(col))].c)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn real_shell_sessions_handle_io_resize_alternate_screen_and_drop() {
        let shell = ShellConfig {
            program: Some("/bin/sh".into()),
            args: vec![],
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let make = |id| {
            Session::with_listener(
                SessionOptions {
                    shell: &shell,
                    scrollback: 100,
                    working_directory: None,
                },
                TermSize {
                    columns: 80,
                    lines: 24,
                },
                (8.0, 16.0),
                EventProxy(EventSink::Test(tx.clone()), id),
            )
            .unwrap()
        };
        let first = make(1);
        let second = make(2);
        // The shell writes α (UTF-8 CE B1) from octal escapes: typing it in
        // would go through the shell's line editor, which on a runner with
        // no UTF-8 locale (macOS bash) turns high-bit bytes into Meta keys.
        first.write(b"printf 'READY-\\316\\261\\n'\n".to_vec());
        wait_for("UTF-8 output", || text(&first).contains("READY-α"));
        assert!(!text(&second).contains("READY-α"));
        first.resize(
            TermSize {
                columns: 42,
                lines: 12,
            },
            (8.0, 16.0),
        );
        wait_for("the resize", || {
            let term = first.term.lock();
            term.columns() == 42 && term.screen_lines() == 12
        });
        first.write(b"stty size\n".to_vec());
        wait_for("stty to see the new size", || {
            text(&first).contains("12 42")
        });
        first.write(b"printf '\\033[?1049hALT-SCREEN'\n".to_vec());
        wait_for("the alternate screen", || {
            let alternate = first.term.lock().mode().contains(TermMode::ALT_SCREEN);
            alternate && text(&first).contains("ALT-SCREEN")
        });
        first.write(b"printf '\\033[?1049l'\n".to_vec());
        wait_for("leaving the alternate screen", || {
            !first.term.lock().mode().contains(TermMode::ALT_SCREEN)
        });
        assert_eq!(first.running(), None);
        first.write(b"sleep 60\n".to_vec());
        wait_for("sleep to be seen running", || {
            first.running().as_deref() == Some("sleep")
        });
        first.write(b"\x03".to_vec());
        wait_for("the prompt to return", || first.running().is_none());
        drop(first);
        second.write(b"printf 'SECOND-%s\\n' OK\n".to_vec());
        wait_for("the second session's output", || {
            text(&second).contains("SECOND-OK")
        });
        second.write(b"exit\n".to_vec());
        wait_for("the second session to exit", || {
            rx.try_iter()
                .any(|event| matches!(event, UserEvent::Term(2, Event::Exit)))
        });
    }
}
