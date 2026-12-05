//! The one-line name bar used to name or rename a saved look. It takes
//! every key while open, like the find bar.

/// Longest look name, in characters.
pub const MAX_NAME: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub struct NamePrompt {
    pub text: String,
    /// The text is a suggestion: the first character typed replaces it.
    fresh: bool,
    /// Renaming saved look N; None names a new look.
    pub rename: Option<usize>,
    /// Shown instead of the hint after a refused name.
    pub error: Option<String>,
}

impl NamePrompt {
    pub fn new(suggestion: String, rename: Option<usize>) -> Self {
        NamePrompt {
            text: suggestion,
            fresh: true,
            rename,
            error: None,
        }
    }

    pub fn push(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        if self.fresh {
            self.text.clear();
            self.fresh = false;
        }
        if self.text.chars().count() < MAX_NAME {
            self.text.push(c);
        }
        self.error = None;
    }

    pub fn backspace(&mut self) {
        self.fresh = false;
        self.text.pop();
        self.error = None;
    }

    /// Pasted text: the first line, without control characters.
    pub fn paste(&mut self, s: &str) {
        for c in s.lines().next().unwrap_or("").chars() {
            self.push(c);
        }
    }

    /// The name to save: trimmed, never empty.
    pub fn name(&self) -> Option<String> {
        let t = self.text.trim();
        (!t.is_empty()).then(|| t.to_string())
    }

    /// The bar's text, fitted to `cols` cells.
    pub fn bar_text(&self, cols: usize) -> String {
        let label = if self.rename.is_some() {
            "Rename look:"
        } else {
            "Name this look:"
        };
        let hint = self
            .error
            .clone()
            .unwrap_or_else(|| "Enter saves, Esc cancels".into());
        let line = format!(" {label} {}_   {hint}", self.text);
        let mut out: String = line.chars().take(cols).collect();
        let n = out.chars().count();
        out.extend(std::iter::repeat_n(' ', cols.saturating_sub(n)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_replaces_the_suggestion_then_edits() {
        let mut p = NamePrompt::new("My look 1".into(), None);
        p.push('D');
        p.push('i');
        p.push('m');
        assert_eq!(p.text, "Dim");
        p.backspace();
        assert_eq!(p.name().as_deref(), Some("Di"));
        // Backspace first keeps the suggestion to edit.
        let mut q = NamePrompt::new("Amber".into(), Some(0));
        q.backspace();
        q.push('!');
        assert_eq!(q.text, "Ambe!");
    }

    #[test]
    fn names_are_trimmed_capped_and_clean() {
        let mut p = NamePrompt::new(String::new(), None);
        p.paste("  late\tnight\nsecond line");
        assert_eq!(p.name().as_deref(), Some("latenight"));
        p.paste(&"x".repeat(100));
        assert_eq!(p.text.chars().count(), MAX_NAME);
        let mut blank = NamePrompt::new("x".into(), None);
        blank.backspace();
        blank.push(' ');
        assert_eq!(blank.name(), None);
    }

    #[test]
    fn bar_fits_the_width() {
        let mut p = NamePrompt::new("Green glow".into(), None);
        assert_eq!(p.bar_text(80).chars().count(), 80);
        assert!(p.bar_text(80).contains("Green glow_"));
        assert_eq!(p.bar_text(10).chars().count(), 10);
        p.error = Some("Taken".into());
        assert!(p.bar_text(80).contains("Taken"));
    }
}
