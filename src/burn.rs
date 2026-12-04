//! Phosphor burn-in: text that stays in one place long enough leaves a
//! faint ghost behind after it changes.
//!
//! Tracked per screen cell on the CPU, from wall-clock time, so it builds
//! up while the app is idle (when static text sits longest) and doesn't
//! depend on the frame rate.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, point_to_viewport};

/// Seconds of steady display for a character to burn in fully.
pub const BURN_SECS: f32 = 300.0;
/// Seconds for a full burn to fade once the spot shows something else.
pub const HEAL_SECS: f32 = 1800.0;
/// Below this wear a cell takes on whatever it shows next.
const FRESH: f32 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Cell {
    ch: char,
    wear: f32,
}

const BLANK: Cell = Cell { ch: ' ', wear: 0.0 };

#[derive(Default)]
pub struct BurnIn {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
}

fn blank(c: char) -> bool {
    c == ' ' || c == '\t' || c == '\0'
}

impl BurnIn {
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance by `dt` seconds with the screen showing `chars` (row-major,
    /// `cols` x `rows`). A size change starts over.
    pub fn update(&mut self, cols: usize, rows: usize, chars: &[char], dt: f32) {
        debug_assert_eq!(chars.len(), cols * rows);
        if (cols, rows) != (self.cols, self.rows) {
            self.cols = cols;
            self.rows = rows;
            self.cells = vec![BLANK; cols * rows];
        }
        let burn = dt / BURN_SECS;
        let heal = dt / HEAL_SECS;
        for (cell, &c) in self.cells.iter_mut().zip(chars) {
            if !blank(c) && c == cell.ch {
                cell.wear = (cell.wear + burn).min(1.0);
            } else if !blank(c) && cell.wear < FRESH {
                *cell = Cell {
                    ch: c,
                    wear: burn.min(1.0),
                };
            } else {
                cell.wear = (cell.wear - heal).max(0.0);
            }
        }
    }

    /// Ghosts to draw over `chars`: (column, row, burned char, wear) for
    /// every burned cell now showing something else.
    pub fn ghosts(&self, chars: &[char], min_wear: f32) -> Vec<(usize, usize, char, f32)> {
        if chars.len() != self.cells.len() {
            return Vec::new();
        }
        self.cells
            .iter()
            .zip(chars)
            .enumerate()
            .filter(|(_, (cell, c))| cell.wear >= min_wear && **c != cell.ch)
            .map(|(i, (cell, _))| (i % self.cols, i / self.cols, cell.ch, cell.wear))
            .collect()
    }
}

/// What each viewport cell shows, row-major.
pub fn screen_chars<T: EventListener>(term: &Term<T>) -> (usize, usize, Vec<char>) {
    let (cols, rows) = (term.columns(), term.screen_lines());
    let mut out = vec![' '; cols * rows];
    let content = term.renderable_content();
    let offset = content.display_offset;
    for cell in content.display_iter {
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::HIDDEN)
        {
            continue;
        }
        if let Some(p) = point_to_viewport(offset, cell.point)
            && p.line < rows
            && p.column.0 < cols
        {
            out[p.line * cols + p.column.0] = cell.c;
        }
    }
    (cols, rows, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn steady_text_burns_and_shows_once_it_changes() {
        let mut b = BurnIn::new();
        let a = screen("AB  ");
        // Not burned yet: no ghosts even after the text changes.
        b.update(2, 2, &a, 1.0);
        assert!(b.ghosts(&screen("    "), 0.05).is_empty());
        // Ten minutes of the same text: fully burned.
        for _ in 0..600 {
            b.update(2, 2, &a, 1.0);
        }
        assert!(b.ghosts(&a, 0.05).is_empty(), "no ghost over itself");
        let g = b.ghosts(&screen("Ax  "), 0.05);
        assert_eq!(g, vec![(1, 0, 'B', 1.0)]);
    }

    #[test]
    fn burns_heal_slowly_and_new_text_takes_fresh_cells() {
        let mut b = BurnIn::new();
        b.update(1, 1, &screen("Z"), BURN_SECS); // fully burned
        let other = screen("Q");
        b.update(1, 1, &other, HEAL_SECS / 2.0);
        let g = b.ghosts(&other, 0.0);
        assert_eq!(g.len(), 1);
        assert!((g[0].3 - 0.5).abs() < 1e-4, "{g:?}");
        // Fully healed: the cell now burns in the new character.
        b.update(1, 1, &other, HEAL_SECS);
        b.update(1, 1, &other, 10.0);
        assert_eq!(b.ghosts(&screen(" "), 0.0)[0].2, 'Q');
    }

    #[test]
    fn resize_starts_over() {
        let mut b = BurnIn::new();
        b.update(1, 1, &screen("Z"), BURN_SECS);
        b.update(2, 1, &screen("  "), 1.0);
        assert!(b.ghosts(&screen("  "), 0.0).is_empty());
        assert!(
            b.ghosts(&screen("   "), 0.0).is_empty(),
            "wrong size is ignored"
        );
    }
}
