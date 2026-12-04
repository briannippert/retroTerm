//! Right-click context menu, drawn as a text-mode window in the CRT.

use crate::config::Phosphor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Paste,
    SelectAll,
    ClearScrollback,
    Phosphor(Phosphor),
    ToggleEffects,
    FontLarger,
    FontSmaller,
    FontReset,
    ToggleFullscreen,
    Quit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Item {
        label: &'static str,
        hint: &'static str,
        action: Action,
        /// `Some` renders a check/radio mark.
        checked: Option<bool>,
        enabled: bool,
    },
    Separator,
}

impl Entry {
    fn selectable(&self) -> bool {
        matches!(self, Entry::Item { enabled: true, .. })
    }
}

/// Live state the menu reflects (check marks, enabled items).
pub struct MenuContext {
    pub has_selection: bool,
    pub can_paste: bool,
    pub phosphor: Phosphor,
    pub effects: bool,
    pub fullscreen: bool,
}

pub fn entries(ctx: &MenuContext) -> Vec<Entry> {
    use Entry::{Item, Separator};
    let item = |label, hint, action, checked, enabled| Item {
        label,
        hint,
        action,
        checked,
        enabled,
    };
    let radio = |label, p: Phosphor| {
        item(
            label,
            "",
            Action::Phosphor(p),
            Some(ctx.phosphor == p),
            true,
        )
    };
    vec![
        item(
            "Copy",
            "Ctrl+Shift+C",
            Action::Copy,
            None,
            ctx.has_selection,
        ),
        item("Paste", "Ctrl+Shift+V", Action::Paste, None, ctx.can_paste),
        item("Select all", "", Action::SelectAll, None, true),
        item("Clear scrollback", "", Action::ClearScrollback, None, true),
        Separator,
        radio("Green phosphor", Phosphor::Green),
        radio("Amber phosphor", Phosphor::Amber),
        radio("White phosphor", Phosphor::White),
        radio("Colour", Phosphor::Color),
        item(
            "CRT effects",
            "Ctrl+Shift+E",
            Action::ToggleEffects,
            Some(ctx.effects),
            true,
        ),
        Separator,
        item(
            "Larger text",
            "Ctrl+Shift+=",
            Action::FontLarger,
            None,
            true,
        ),
        item(
            "Smaller text",
            "Ctrl+Shift+-",
            Action::FontSmaller,
            None,
            true,
        ),
        item(
            "Reset text size",
            "Ctrl+Shift+0",
            Action::FontReset,
            None,
            true,
        ),
        item(
            "Fullscreen",
            "F11",
            Action::ToggleFullscreen,
            Some(ctx.fullscreen),
            true,
        ),
        Separator,
        item("Quit", "", Action::Quit, None, true),
    ]
}

pub struct Menu {
    pub entries: Vec<Entry>,
    /// Top-left cell of the frame, in viewport coordinates.
    pub col: usize,
    pub row: usize,
    pub width: usize,
    pub hover: Option<usize>,
}

/// Columns: "│ √ Label    Hint │" = border, space, mark(2), label, gap, hint, space, border.
const MARK_W: usize = 2;
const GAP: usize = 3;

impl Menu {
    /// Open at the clicked cell, shifted to stay inside a `cols` x `rows` grid.
    pub fn open(entries: Vec<Entry>, col: usize, row: usize, cols: usize, rows: usize) -> Self {
        let label_w = entries.iter().map(|e| match e {
            Entry::Item { label, .. } => label.chars().count(),
            Entry::Separator => 0,
        });
        let hint_w = entries.iter().map(|e| match e {
            Entry::Item { hint, .. } => hint.chars().count(),
            Entry::Separator => 0,
        });
        let width =
            1 + 1 + MARK_W + label_w.max().unwrap_or(0) + GAP + hint_w.max().unwrap_or(0) + 1 + 1;
        let height = entries.len() + 2;
        let col = if col + width > cols {
            cols.saturating_sub(width)
        } else {
            col
        };
        let row = if row + height > rows {
            rows.saturating_sub(height)
        } else {
            row
        };
        Menu {
            entries,
            col,
            row,
            width,
            hover: None,
        }
    }

    pub fn height(&self) -> usize {
        self.entries.len() + 2
    }

    pub fn contains(&self, col: usize, row: usize) -> bool {
        (self.col..self.col + self.width).contains(&col)
            && (self.row..self.row + self.height()).contains(&row)
    }

    /// Selectable entry under a viewport cell.
    pub fn item_at(&self, col: usize, row: usize) -> Option<usize> {
        if !self.contains(col, row) || col == self.col || col == self.col + self.width - 1 {
            return None;
        }
        let idx = row.checked_sub(self.row + 1)?;
        self.entries
            .get(idx)
            .filter(|e| e.selectable())
            .map(|_| idx)
    }

    pub fn hover_at(&mut self, col: usize, row: usize) -> bool {
        let h = self.item_at(col, row);
        let changed = h != self.hover;
        self.hover = h;
        changed
    }

    /// Move the highlight by `delta`, skipping separators and disabled items.
    pub fn move_hover(&mut self, delta: i32) {
        let n = self.entries.len() as i32;
        if !self.entries.iter().any(Entry::selectable) {
            return;
        }
        let mut i = match self.hover {
            Some(h) => h as i32,
            None if delta > 0 => -1,
            None => n,
        };
        loop {
            i = (i + delta).rem_euclid(n);
            if self.entries[i as usize].selectable() {
                self.hover = Some(i as usize);
                return;
            }
        }
    }

    pub fn action(&self, idx: usize) -> Option<Action> {
        match self.entries.get(idx)? {
            Entry::Item {
                action,
                enabled: true,
                ..
            } => Some(*action),
            _ => None,
        }
    }

    pub fn hovered_action(&self) -> Option<Action> {
        self.hover.and_then(|h| self.action(h))
    }

    /// The menu's text rows, including the frame.
    pub fn lines(&self) -> Vec<MenuLine> {
        let inner = self.width - 2;
        let mut out = Vec::with_capacity(self.height());
        out.push(MenuLine {
            text: format!("┌{}┐", "─".repeat(inner)),
            kind: LineKind::Frame,
        });
        for (i, e) in self.entries.iter().enumerate() {
            match e {
                Entry::Separator => out.push(MenuLine {
                    text: format!("├{}┤", "─".repeat(inner)),
                    kind: LineKind::Frame,
                }),
                Entry::Item {
                    label,
                    hint,
                    checked,
                    enabled,
                    action,
                } => {
                    let mark = match (checked, action) {
                        (Some(true), Action::Phosphor(_)) => "• ",
                        (Some(true), _) => "√ ",
                        _ => "  ",
                    };
                    let body_w = inner - 2; // one space of padding each side
                    let left = format!("{mark}{label}");
                    let pad = body_w.saturating_sub(left.chars().count() + hint.chars().count());
                    let text = format!("│ {left}{}{hint} │", " ".repeat(pad));
                    let kind = if !enabled {
                        LineKind::Disabled
                    } else if self.hover == Some(i) {
                        LineKind::Hover
                    } else {
                        LineKind::Item
                    };
                    out.push(MenuLine { text, kind });
                }
            }
        }
        out.push(MenuLine {
            text: format!("└{}┘", "─".repeat(inner)),
            kind: LineKind::Frame,
        });
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Frame,
    Item,
    Hover,
    Disabled,
}

pub struct MenuLine {
    pub text: String,
    pub kind: LineKind,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> MenuContext {
        MenuContext {
            has_selection: false,
            can_paste: true,
            phosphor: Phosphor::Amber,
            effects: true,
            fullscreen: false,
        }
    }

    #[test]
    fn lines_have_uniform_width() {
        let m = Menu::open(entries(&ctx()), 0, 0, 200, 100);
        let lines = m.lines();
        assert_eq!(lines.len(), m.height());
        for l in &lines {
            assert_eq!(l.text.chars().count(), m.width, "{:?}", l.text);
        }
        assert!(lines.iter().any(|l| l.text.contains("• Amber phosphor")));
        assert!(lines.iter().any(|l| l.text.contains("√ CRT effects")));
    }

    #[test]
    fn clamps_inside_grid() {
        let m = Menu::open(entries(&ctx()), 95, 25, 100, 30);
        assert!(m.col + m.width <= 100);
        assert!(m.row + m.height() <= 30);
    }

    #[test]
    fn disabled_and_separators_are_not_selectable() {
        let m = Menu::open(entries(&ctx()), 0, 0, 200, 100);
        // Row 1 is "Copy" (disabled: no selection), row 2 is "Paste".
        assert_eq!(m.item_at(3, 1), None);
        assert_eq!(m.item_at(3, 2), Some(1));
        assert_eq!(m.action(1), Some(Action::Paste));
        // Frame and separator rows.
        assert_eq!(m.item_at(3, 0), None);
        assert_eq!(m.item_at(3, 5), None);
        // Border columns.
        assert_eq!(m.item_at(0, 2), None);
        assert_eq!(m.item_at(m.width - 1, 2), None);
        assert!(!m.contains(m.width, 2));
    }

    #[test]
    fn keyboard_navigation_skips_and_wraps() {
        let mut m = Menu::open(entries(&ctx()), 0, 0, 200, 100);
        m.move_hover(1);
        assert_eq!(m.hovered_action(), Some(Action::Paste)); // Copy is disabled
        m.move_hover(-1);
        assert_eq!(m.hovered_action(), Some(Action::Quit)); // wraps
        m.move_hover(1);
        assert_eq!(m.hovered_action(), Some(Action::Paste));
        m.move_hover(1);
        m.move_hover(1);
        m.move_hover(1); // skips separator
        assert_eq!(m.hovered_action(), Some(Action::Phosphor(Phosphor::Green)));
    }
}
