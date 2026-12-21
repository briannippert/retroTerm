//! Shared command names for the palette and physical keyboard shortcuts.
use crate::{config::Preset as Monitor, menu::Action};
use winit::keyboard::{KeyCode, ModifiersState};

pub fn commands() -> impl Iterator<Item = (&'static str, Action)> {
    use crate::config::Performance::*;
    use Action::*;
    [
        ("New tab", NewTab),
        ("Profile battery", Profile(Battery)),
        ("Profile balanced", Profile(Balanced)),
        ("Profile authentic", Profile(Authentic)),
        ("Profile maximum", Profile(Maximum)),
        ("Split panes", Split),
        ("Focus other pane", FocusPane),
        ("Unsplit panes", Unsplit),
        ("Close tab", CloseTab),
        ("Next tab", NextTab),
        ("Previous tab", PrevTab),
        ("New window", NewWindow),
        ("Find", Find),
        ("Copy", Copy),
        ("Paste", Paste),
        ("Select all", SelectAll),
        ("Clear scrollback", ClearScrollback),
        ("Toggle fullscreen", ToggleFullscreen),
        ("Toggle effects", ToggleEffects),
        ("Toggle animation", ToggleAnimate),
        ("Toggle cursor glow", ToggleCursorGlow),
        ("Larger font", FontLarger),
        ("Smaller font", FontSmaller),
        ("Reset font", FontReset),
        ("Degauss", Degauss),
        ("Cold start", ColdStart),
        ("Copy preset", ExportLook),
        ("Paste preset", ImportLook),
        ("Save look", SaveLook),
        ("Settings", Settings),
        ("Save settings", SaveSettings),
        ("Toggle sound", ToggleSound),
        ("Check for updates", CheckUpdate),
        ("Help", Help),
        ("Quit", Quit),
    ]
    .into_iter()
    .chain(
        Monitor::ALL
            .into_iter()
            .chain(Monitor::MONITORS)
            .map(|p| (p.label(), Action::Preset(p))),
    )
}

pub fn action(name: &str) -> Option<Action> {
    if name.eq_ignore_ascii_case("palette") {
        return Some(Action::Palette);
    }
    commands()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, a)| a)
}

pub fn chord(m: ModifiersState, code: KeyCode) -> String {
    let mut key = String::new();
    for (pressed, name) in [
        (m.control_key(), "ctrl+"),
        (m.alt_key(), "alt+"),
        (m.shift_key(), "shift+"),
        (m.super_key(), "super+"),
    ] {
        if pressed {
            key.push_str(name);
        }
    }
    key.push_str(format!("{code:?}").trim_start_matches("Key"));
    key.to_ascii_lowercase()
}

#[derive(Default)]
pub struct Picker {
    pub query: String,
    pub selected: usize,
}

impl Picker {
    pub fn results(&self) -> Vec<(&'static str, Action)> {
        let query = self.query.to_lowercase();
        commands()
            .filter(|(name, _)| name.to_lowercase().contains(&query))
            .collect()
    }
    pub fn rows(&self, height: usize) -> Vec<String> {
        let items = self.results();
        let mut rows = vec![format!(" Commands > {}_", self.query)];
        if items.is_empty() {
            rows.push("   No matches".into());
        }
        let n = height.saturating_sub(1).min(6);
        for (i, (name, _)) in items
            .iter()
            .enumerate()
            .skip((self.selected + 1).saturating_sub(n))
            .take(n)
        {
            rows.push(format!(
                " {} {name}",
                if i == self.selected { ">" } else { " " }
            ));
        }
        rows.truncate(height);
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_and_shortcuts_agree() {
        for (name, a) in commands() {
            assert_eq!(action(name), Some(a));
        }
        let p = Picker {
            query: "SPLIT".into(),
            selected: 1,
        };
        assert_eq!(p.results()[1].1, Action::Unsplit);
        assert!(p.rows(2)[1].contains("> Unsplit"));
        assert_eq!(
            chord(
                ModifiersState::CONTROL | ModifiersState::SHIFT,
                KeyCode::KeyK
            ),
            "ctrl+shift+k"
        );
    }
}
