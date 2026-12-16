use super::*;
use crate::commands;
use std::path::PathBuf;

#[derive(serde::Serialize, serde::Deserialize)]
struct Workspace {
    directories: Vec<String>,
    active: usize,
    panes: Option<[usize; 2]>,
}

impl State {
    pub(super) fn restore_workspace(&mut self) -> Result<()> {
        let Some(path) = &self.workspace else {
            return Ok(());
        };
        if !path.exists() {
            return Ok(());
        }
        let data: Workspace = toml::from_str(&std::fs::read_to_string(path)?)?;
        anyhow::ensure!(
            (1..=64).contains(&data.directories.len()),
            "invalid tab count"
        );
        let shell = self.shell.clone();
        for dir in data.directories {
            let path = PathBuf::from(dir);
            self.spawn_tab(&shell, path.is_dir().then_some(path))?;
        }
        self.panes = data
            .panes
            .filter(|[l, r]| l != r && *l < self.tabs.len() && *r < self.tabs.len());
        self.switch_tab(data.active.min(self.tabs.len() - 1));
        self.relayout();
        Ok(())
    }

    pub(super) fn save_workspace(&self) -> Result<()> {
        if let Some(path) = &self.workspace {
            let data = Workspace {
                directories: self
                    .tabs
                    .iter()
                    .map(|t| {
                        t.session
                            .cwd()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect(),
                active: self.active,
                panes: self.panes,
            };
            config::atomic_write(path, &toml::to_string(&data)?)?;
        }
        Ok(())
    }

    pub(super) fn partner(&self) -> Option<usize> {
        self.panes
            .filter(|_| self.screen.cols >= 5)
            .map(|[l, r]| if l == self.active { r } else { l })
    }

    pub(super) fn split(&mut self) {
        if self.screen.cols < 5 {
            self.toast("Window too narrow".into());
            return;
        }
        let left = self.active;
        self.new_tab();
        if left != self.active {
            self.panes = Some([left, self.active]);
            self.relayout();
        }
    }

    pub(super) fn picker_key(&mut self, ev: &KeyEvent) {
        let Some(p) = &mut self.picker else { return };
        let items = p.results();
        let n = items.len().max(1);
        match &ev.logical_key {
            Key::Named(NamedKey::Escape) => self.picker = None,
            Key::Named(NamedKey::Enter) => {
                let action = items.get(p.selected).map(|(_, a)| *a);
                self.picker = None;
                if let Some(a) = action {
                    self.perform(a);
                }
            }
            Key::Named(NamedKey::ArrowUp) => p.selected = (p.selected + n - 1) % n,
            Key::Named(NamedKey::ArrowDown | NamedKey::Tab) => p.selected = (p.selected + 1) % n,
            Key::Named(NamedKey::Backspace) => {
                p.query.pop();
                p.selected = 0;
            }
            Key::Named(NamedKey::Space) => {
                p.query.push(' ');
                p.selected = 0;
            }
            Key::Character(c) if p.query.len() < 100 => {
                p.query.push_str(c);
                p.selected = 0;
            }
            _ => {}
        }
        self.damage();
    }

    pub(super) fn reload(&mut self, now: Instant) {
        if self.screenshot_run || self.bench.is_some() || now < self.poll_at {
            return;
        }
        self.poll_at = now + Duration::from_millis(750);
        let Some(path) = &self.config_path else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        if self.disk.as_ref() == Some(&text) {
            return;
        }
        let prev = self
            .disk
            .as_deref()
            .and_then(|s| Config::parse(s).ok())
            .unwrap_or_default();
        let mut cfg = match Config::parse(&text) {
            Ok(c) => c,
            Err(e) => {
                self.disk = Some(text);
                log::warn!("reload: {e:#}");
                self.toast("Invalid config, keeping current settings".into());
                return;
            }
        };
        // Merge changes still waiting for autosave over the newly loaded file.
        let local = self.snapshot();
        if prev.crt.phosphor == cfg.crt.phosphor {
            cfg.crt.phosphor = self.saved.crt.phosphor;
        }
        if prev.crt.enabled == cfg.crt.enabled {
            cfg.crt.enabled = self.saved.crt.enabled;
        }
        let mut baseline = Persisted::from_config(&cfg);
        baseline.window = self.saved.window;
        if self.settings_changed() {
            let merged = config::update_config_text(&text, &local, Some(&self.saved))
                .and_then(|t| Config::parse(&t));
            let Ok(mut merged) = merged else {
                self.toast("Config merge failed".into());
                return;
            };
            if local.crt.phosphor == self.saved.crt.phosphor {
                merged.crt.phosphor = baseline.crt.phosphor;
            }
            if local.crt.enabled == self.saved.crt.enabled {
                merged.crt.enabled = baseline.crt.enabled;
            }
            cfg = merged;
        }
        self.disk = Some(text);
        self.saved = baseline;
        self.crt = cfg.crt;
        self.sound = cfg.sound;
        self.screensaver = cfg.screensaver;
        self.looks = cfg.looks;
        self.bindings = cfg.bindings;
        if cfg.performance != prev.performance {
            self.performance = cfg.performance;
        }
        if self.font_px != cfg.font.size {
            self.set_font_px(cfg.font.size);
        }
        self.close_menu();
        self.damage();
    }

    pub(super) fn shortcut(&self, code: KeyCode) -> Option<Action> {
        let key = commands::chord(self.mods, code);
        self.bindings
            .get(&key)
            .and_then(|name| commands::action(name))
    }

    pub(super) fn share(&mut self, export: bool) -> Result<()> {
        let snapshot = self.snapshot();
        let cb = self.clipboard.as_mut().context("clipboard unavailable")?;
        if export {
            cb.set_text(config::export_preset(&snapshot)?)?;
            self.toast("Preset copied".into());
        } else {
            self.crt = config::import_preset(&cb.get_text()?, &self.crt)?;
            self.toast("Preset applied".into());
        }
        Ok(())
    }
}
