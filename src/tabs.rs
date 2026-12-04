//! Tab bar layout: where each tab's label goes in the top text row, and
//! what a click there hits. Pure text-cell math, so it's easy to test.

/// Widest a tab label gets, in cells, when there's room to spare.
const MAX_TAB: usize = 24;
/// The "new tab" button at the right end of the bar.
pub const NEW_BUTTON: &str = "[+]";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub col: usize,
    pub width: usize,
    /// Exactly `width` characters, padded with spaces.
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(usize),
    New,
}

pub struct Bar {
    pub tabs: Vec<Segment>,
    pub new_button: Option<Segment>,
}

/// Lay out `titles` across a bar `cols` cells wide. Tabs share the width
/// evenly (capped at MAX_TAB); the [+] button goes at the far right when
/// it fits.
pub fn layout(titles: &[&str], cols: usize) -> Bar {
    let button_w = NEW_BUTTON.len();
    let show_button = cols >= button_w + titles.len().max(1);
    let area = if show_button { cols - button_w } else { cols };
    let n = titles.len().max(1);
    let width = (area / n).clamp(1, MAX_TAB);

    let tabs = titles
        .iter()
        .enumerate()
        .map(|(i, title)| Segment {
            col: i * width,
            width,
            text: label(i, title, width),
        })
        .collect();
    let new_button = show_button.then(|| Segment {
        col: cols - button_w,
        width: button_w,
        text: NEW_BUTTON.to_string(),
    });
    Bar { tabs, new_button }
}

/// " 2 vim " style label, clipped/padded to `width` cells. Tabs 1-9 show
/// their number, matching the Ctrl+Shift+digit hotkeys.
fn label(index: usize, title: &str, width: usize) -> String {
    let text = if index < 9 {
        format!(" {} {}", index + 1, title.trim())
    } else {
        format!(" {}", title.trim())
    };
    // Keep one blank cell as a divider between tabs.
    let room = width.saturating_sub(1);
    let mut out: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(room)
        .collect();
    let len = out.chars().count();
    out.extend(std::iter::repeat_n(' ', width - len));
    out
}

impl Bar {
    pub fn hit(&self, col: usize) -> Option<Hit> {
        let inside = |s: &Segment| col >= s.col && col < s.col + s.width;
        if self.new_button.as_ref().is_some_and(inside) {
            return Some(Hit::New);
        }
        self.tabs.iter().position(inside).map(Hit::Tab)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_share_width_and_button_sits_right() {
        let bar = layout(&["bash", "vim"], 80);
        assert_eq!(bar.tabs.len(), 2);
        assert_eq!(bar.tabs[0].col, 0);
        assert_eq!(bar.tabs[0].width, MAX_TAB);
        assert_eq!(bar.tabs[1].col, MAX_TAB);
        assert_eq!(bar.tabs[0].text, format!("{:<24}", " 1 bash"));
        let b = bar.new_button.as_ref().unwrap();
        assert_eq!((b.col, b.width), (77, 3));
    }

    #[test]
    fn labels_clip_and_keep_a_divider() {
        let bar = layout(&["a very long window title indeed", "x"], 23);
        // (23 - 3) / 2 = 10 cells per tab.
        assert_eq!(bar.tabs[0].width, 10);
        assert_eq!(bar.tabs[0].text, " 1 a very ");
        assert_eq!(bar.tabs[0].text.chars().count(), 10);
    }

    #[test]
    fn tenth_tab_has_no_number() {
        let titles = ["t"; 10];
        let bar = layout(&titles, 300);
        assert!(bar.tabs[9].text.starts_with(" t"));
        assert!(bar.tabs[8].text.starts_with(" 9 t"));
    }

    #[test]
    fn hit_testing() {
        let bar = layout(&["a", "b"], 80);
        assert_eq!(bar.hit(0), Some(Hit::Tab(0)));
        assert_eq!(bar.hit(23), Some(Hit::Tab(0)));
        assert_eq!(bar.hit(24), Some(Hit::Tab(1)));
        assert_eq!(bar.hit(60), None);
        assert_eq!(bar.hit(78), Some(Hit::New));
    }

    #[test]
    fn narrow_bar_drops_button_but_keeps_tabs() {
        let bar = layout(&["a", "b", "c"], 4);
        assert!(bar.new_button.is_none());
        assert_eq!(bar.tabs.len(), 3);
        assert!(bar.tabs.iter().all(|t| t.width == 1));
    }
}
