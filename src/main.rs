// Release builds on Windows are GUI apps: no console window behind the terminal.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod animation;
mod app;
mod burn;
mod commands;
mod config;
mod input;
#[cfg(target_os = "macos")]
mod macos;
mod menu;
mod process;
mod prompt;
mod render;
mod room;
mod saver;
mod search;
mod session;
mod sound;
mod tabs;
mod update;

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use winit::event_loop::EventLoop;

use crate::config::{Config, Phosphor, ShellConfig};
use crate::session::UserEvent;

const USAGE: &str = "\
retroterm - a CRT terminal emulator

USAGE:
    retroterm [OPTIONS] [-e PROGRAM [ARGS...]]

OPTIONS:
    -c, --config PATH      Config file (default: retroterm/config.toml in
                           ~/.config, ~/Library/Application Support or %APPDATA%)
    -p, --phosphor NAME    green | mint | amber | white | blue-white | custom | color
        --no-effects       Start with CRT effects disabled
    -e, --command PROG...  Run PROG (and remaining args) instead of the shell
    -h, --help             Show this help
";

#[cfg(not(target_os = "macos"))]
const HOTKEYS: &str = "
HOTKEYS:
    Ctrl+Shift+C / V       Copy / paste       Ctrl+Shift+P   Cycle phosphor
    Ctrl+Shift+E           Toggle effects     Ctrl+Shift+= / - / 0   Font size
    Ctrl+Shift+T / W       New / close tab    Ctrl+PgUp/PgDn, Ctrl+Tab  Switch tab
    Ctrl+Shift+1..9        Go to tab N
    Shift+PgUp/PgDn        Scrollback         F11            Fullscreen
    Ctrl+Shift+F           Find in scrollback Ctrl+click     Open link
    Ctrl+Shift+K           Commands           Ctrl+Shift+L   Split panes
    Ctrl+Shift+D           Degauss
";

#[cfg(target_os = "macos")]
const HOTKEYS: &str = "
HOTKEYS:
    Cmd+C / V              Copy / paste       Cmd+P          Cycle phosphor
    Cmd+E                  Toggle effects     Cmd+= / - / 0  Font size
    Cmd+T / W              New / close tab    Cmd+Shift+[ / ], Ctrl+Tab  Switch tab
    Cmd+1..9               Go to tab N
    Shift+PgUp/PgDn        Scrollback         F11            Fullscreen
    Cmd+F                  Find in scrollback Cmd+click      Open link
    Cmd+K                  Commands           Cmd+L          Split panes
    Cmd+D                  Degauss
";

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let mut args = std::env::args().skip(1);
    let mut config_path: Option<PathBuf> = None;
    let mut phosphor: Option<Phosphor> = None;
    let mut no_effects = false;
    let mut command: Option<(String, Vec<String>)> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}{HOTKEYS}");
                return Ok(());
            }
            "-c" | "--config" => {
                config_path = Some(args.next().context("--config needs a path")?.into())
            }
            "-p" | "--phosphor" => {
                let name = args.next().context("--phosphor needs a value")?;
                phosphor = Some(
                    Phosphor::from_name(&name)
                        .with_context(|| format!("unknown phosphor '{name}'"))?,
                );
            }
            "--no-effects" => no_effects = true,
            "-e" | "--command" => {
                let prog = args.next().context("-e needs a program")?;
                command = Some((prog, args.by_ref().collect()));
            }
            other => bail!("unknown argument '{other}'\n\n{USAGE}{HOTKEYS}"),
        }
    }

    let mut cfg = Config::load(config_path.as_deref())?;
    if let Some(p) = phosphor {
        cfg.crt.phosphor = p;
    }
    if no_effects {
        cfg.crt.enabled = false;
    }
    // `-e` runs in the first tab only; new tabs open the configured shell.
    let first_command = command.map(|(prog, args)| ShellConfig {
        program: Some(prog),
        args,
    });

    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let mut app = app::App::new(
        cfg,
        first_command,
        config_path.or_else(Config::default_path),
        event_loop.create_proxy(),
    );
    event_loop.run_app(&mut app)?;
    match app.error.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
