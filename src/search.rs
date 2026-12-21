//! Scrollback search and link detection.
//!
//! Thin wrappers over `alacritty_terminal`'s regex search, kept free of
//! window/GPU state so they can be tested against a real `Term`.

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};

/// How far past the viewport a wrapped line is followed when looking for
/// matches that start or end off screen.
const MAX_SEARCH_LINES: i32 = 100;
/// Stop counting matches past this many; the bar then shows "1000+".
const MAX_COUNT: usize = 1000;

/// Find-bar state for one search session.
pub struct Search {
    starts: Vec<Point>,
    resume: Option<Point>,
    pub query: String,
    regex: Option<RegexSearch>,
    /// The match the view is on.
    pub current: Option<Match>,
    /// The query isn't a valid regex.
    pub error: bool,
    /// (1-based index of `current`, total), counted newest-first.
    pub count: Option<(usize, usize)>,
}

impl Search {
    pub fn new() -> Self {
        Search {
            starts: Vec::new(),
            resume: None,
            query: String::new(),
            regex: None,
            current: None,
            error: false,
            count: None,
        }
    }

    pub fn invalidate(&mut self) {
        self.starts.clear();
        self.resume = None;
        self.count = None;
    }

    pub fn push(&mut self, c: char) {
        let mut q = std::mem::take(&mut self.query);
        q.push(c);
        self.set_query(q);
    }

    pub fn paste(&mut self, text: &str) {
        // A search is a single line; newlines would never match anyway.
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        let q = format!("{}{clean}", self.query);
        self.set_query(q);
    }

    pub fn backspace(&mut self) {
        let mut q = std::mem::take(&mut self.query);
        q.pop();
        self.set_query(q);
    }

    pub fn set_query(&mut self, query: String) {
        self.starts.clear();
        self.resume = None;
        self.query = query;
        self.current = None;
        self.count = None;
        self.error = false;
        self.regex = None;
        if !self.query.is_empty() {
            match RegexSearch::new(&self.query) {
                Ok(r) => self.regex = Some(r),
                Err(_) => self.error = true,
            }
        }
    }

    /// Move to the next match: `Left` = older (up), `Right` = newer (down).
    /// Starts from the bottom of the screen when there's no current match.
    /// Wraps around at either end. Scrolls the view to the match.
    pub fn find<T>(&mut self, term: &mut Term<T>, direction: Direction)
    where
        T: alacritty_terminal::event::EventListener,
    {
        let Some(regex) = self.regex.as_mut() else {
            return;
        };
        let origin = match (&self.current, direction) {
            (Some(m), Direction::Left) => m.start().sub(term, Boundary::None, 1),
            (Some(m), Direction::Right) => m.start().add(term, Boundary::None, 1),
            (None, _) => Point::new(Line(term.screen_lines() as i32 - 1), term.last_column()),
        };
        self.current = term.search_next(regex, origin, direction, Side::Left, None);
        match &self.current {
            Some(m) => {
                term.scroll_to_point(*m.start());
                if self.starts.is_empty() && self.resume.is_none() {
                    self.resume = Some(Point::new(term.bottommost_line(), term.last_column()));
                    self.advance_count(term);
                } else {
                    self.refresh_index();
                }
            }
            None => self.count = Some((0, 0)),
        }
    }

    pub fn counting(&self) -> bool {
        self.resume.is_some()
    }

    /// Bound each pass by complete logical lines, so a wrapped match is
    /// never counted twice. Release the PTY lock between frames.
    pub fn advance_count<T>(&mut self, term: &Term<T>) {
        let (Some(start), Some(regex)) = (self.resume.take(), self.regex.as_mut()) else {
            return;
        };
        let line = (start.line - 511i32).max(term.topmost_line());
        let end = term.line_search_left(Point::new(line, Column(0)));
        self.starts.extend(
            RegexIter::new(start, end, Direction::Left, term, regex)
                .take(MAX_COUNT - self.starts.len())
                .map(|m| *m.start()),
        );
        if self.starts.len() < MAX_COUNT && end.line > term.topmost_line() {
            self.resume = Some(Point::new(end.line - 1i32, term.last_column()));
        }
        self.refresh_index();
    }

    fn refresh_index(&mut self) {
        if let Some(m) = &self.current {
            let index = self
                .starts
                .iter()
                .position(|p| p == m.start())
                .map_or(0, |i| i + 1);
            self.count = Some((index, self.starts.len()));
        }
    }

    /// Matches in (or wrapping into) the viewport.
    pub fn visible_matches<T>(&mut self, term: &Term<T>) -> Vec<Match> {
        match self.regex.as_mut() {
            Some(regex) => visible_matches(term, regex),
            None => Vec::new(),
        }
    }

    /// Text for the find bar's status: "3 of 17", "no matches", ...
    pub fn status(&self) -> String {
        if self.error {
            return "bad pattern".into();
        }
        match self.count {
            _ if self.query.is_empty() => String::new(),
            Some((_, n)) if self.counting() => format!("{n}+ matches..."),
            Some((_, 0)) => "no matches".into(),
            Some((0, n)) if n >= MAX_COUNT => format!("{MAX_COUNT}+ matches"),
            Some((i, n)) if n >= MAX_COUNT => format!("{i} of {MAX_COUNT}+"),
            Some((i, n)) => format!("{i} of {n}"),
            None => String::new(),
        }
    }
}

/// The find bar's text, exactly `cols` characters: the query on the left,
/// status and key hints on the right. Hints go first when space is short,
/// then the query scrolls so its end (where you type) stays visible.
pub fn bar_text(search: &Search, cols: usize) -> String {
    let status = search.status();
    let hints = "Enter older  Shift+Enter newer  Esc close ";
    let prefix = " Find: ";
    let cursor = '_';
    let fit = |right: &str| {
        let room = cols.saturating_sub(prefix.len() + 1 + right.chars().count() + 2);
        let q: Vec<char> = search.query.chars().collect();
        let shown: String = q[q.len().saturating_sub(room)..].iter().collect();
        let left = format!("{prefix}{shown}{cursor}");
        let gap = cols.saturating_sub(left.chars().count() + right.chars().count());
        format!("{left}{}{right}", " ".repeat(gap))
    };
    let full = if status.is_empty() {
        hints.to_string()
    } else {
        format!("{status}   {hints}")
    };
    let short = if status.is_empty() {
        String::new()
    } else {
        format!("{status} ")
    };
    let right = if prefix.len() + search.query.chars().count() + 3 + full.chars().count() <= cols {
        full
    } else {
        short
    };
    let mut out: String = fit(&right).chars().take(cols).collect();
    while out.chars().count() < cols {
        out.push(' ');
    }
    out
}

/// End the search: back to the live screen, with `current` left selected
/// so it can be copied.
pub fn finish<T>(term: &mut Term<T>, current: Option<&Match>)
where
    T: alacritty_terminal::event::EventListener,
{
    use alacritty_terminal::selection::{Selection, SelectionType};
    if let Some(m) = current {
        let mut sel = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
        sel.update(*m.end(), Side::Right);
        term.selection = Some(sel);
    }
    term.scroll_display(Scroll::Bottom);
}

/// Matches touching the viewport. Mirrors Alacritty's
/// `visible_regex_match_iter`.
pub fn visible_matches<T>(term: &Term<T>, regex: &mut RegexSearch) -> Vec<Match> {
    let top = Line(-(term.grid().display_offset() as i32));
    let bottom = top + (term.screen_lines() as i32 - 1);
    let mut start = term.line_search_left(Point::new(top, Column(0)));
    let mut end = term.line_search_right(Point::new(bottom, Column(0)));
    start.line = start.line.max(top - MAX_SEARCH_LINES);
    end.line = end.line.min(bottom + MAX_SEARCH_LINES);
    RegexIter::new(start, end, Direction::Right, term, regex)
        .skip_while(|m| m.end().line < top)
        .take_while(|m| m.start().line <= bottom)
        .collect()
}

/// URL schemes recognized in plain text.
const URL_PATTERN: &str =
    "(?:https?://|ftp://|file://|mailto:)[^\\s<>\"'`{}|\\\\^\\x00-\\x1f\\x7f\u{2500}-\u{259f}]+";

/// Finds links under the mouse; holds the compiled URL regex.
pub struct LinkFinder {
    regex: RegexSearch,
}

impl LinkFinder {
    pub fn new() -> Self {
        LinkFinder {
            regex: RegexSearch::new(URL_PATTERN).expect("URL pattern compiles"),
        }
    }

    /// The link at `point`, if any: an OSC 8 hyperlink first, else a URL in
    /// the (wrapped) line's text. Returns the cells it covers and its target.
    pub fn link_at<T>(&mut self, term: &Term<T>, point: Point) -> Option<(Match, String)> {
        if point.line < term.topmost_line()
            || point.line > term.bottommost_line()
            || point.column > term.last_column()
        {
            return None;
        }
        let line_start = term.line_search_left(point);
        let line_end = term.line_search_right(point);

        if let Some(link) = term.grid()[point].hyperlink() {
            let same = |p: Point| term.grid()[p].hyperlink().as_ref() == Some(&link);
            let (mut a, mut b) = (point, point);
            while a > line_start && same(a.sub(term, Boundary::Grid, 1)) {
                a = a.sub(term, Boundary::Grid, 1);
            }
            while b < line_end && same(b.add(term, Boundary::Grid, 1)) {
                b = b.add(term, Boundary::Grid, 1);
            }
            return Some((a..=b, link.uri().to_string()));
        }

        RegexIter::new(
            line_start,
            line_end,
            Direction::Right,
            term,
            &mut self.regex,
        )
        .find(|m| m.contains(&point))
        .and_then(|m| {
            let raw = term.bounds_to_string(*m.start(), *m.end());
            let url = trim_url(raw.trim_end());
            let cut = raw.chars().count() - url.chars().count();
            let end = m.end().sub(term, Boundary::Grid, cut);
            (point <= end).then(|| (*m.start()..=end, url.to_string()))
        })
    }
}

/// Drop trailing punctuation that's almost never part of a URL, and a
/// closing bracket with no opening partner ("(see https://x.org/a)").
pub fn trim_url(mut url: &str) -> &str {
    loop {
        let before = url.len();
        url = url.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '"']);
        for (open, close) in [('(', ')'), ('[', ']')] {
            if url.ends_with(close) && url.matches(open).count() < url.matches(close).count() {
                url = &url[..url.len() - 1];
            }
        }
        if url.len() == before {
            return url;
        }
    }
}

/// Hand a URL to the desktop's opener.
pub fn open_url_command(url: &str) -> std::process::Command {
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(windows)]
    let mut cmd = std::process::Command::new("explorer");
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    use crate::session::TermSize;

    fn term(cols: usize, lines: usize, text: &str) -> Term<VoidListener> {
        let size = TermSize {
            columns: cols,
            lines,
        };
        let config = Config {
            scrolling_history: 100_000,
            ..Config::default()
        };
        let mut t = Term::new(config, &size, VoidListener);
        let mut p: Processor = Processor::new();
        p.advance(&mut t, text.replace('\n', "\r\n").as_bytes());
        t
    }

    #[test]
    #[ignore = "timing benchmark"]
    fn benchmark_search() {
        let mut t = term(40, 24, &numbers(100_000));
        let mut s = Search::new();
        s.set_query("line [0-9]+7".into());
        let now = std::time::Instant::now();
        s.find(&mut t, Direction::Left);
        eprintln!("first search {:?}", now.elapsed());
        assert!(s.current.is_some());
        while s.counting() {
            s.advance_count(&t);
        }
        let now = std::time::Instant::now();
        for _ in 0..100 {
            s.find(&mut t, Direction::Left);
        }
        eprintln!("100 navigation steps {:?}", now.elapsed());
    }

    fn numbers(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    fn text_at<T>(t: &Term<T>, m: &Match) -> String {
        t.bounds_to_string(*m.start(), *m.end())
    }

    #[test]
    fn finds_deep_in_scrollback_and_walks_both_ways() {
        let mut t = term(20, 5, &numbers(2000));
        let mut s = Search::new();
        for c in r"line 1[0-9](?-u:\b)".chars() {
            s.push(c);
        }
        assert!(!s.error);

        // Newest first: "line 19" is the newest of line 10..19.
        s.find(&mut t, Direction::Left);
        assert_eq!(text_at(&t, s.current.as_ref().unwrap()), "line 19");
        assert!(s.counting());
        while s.counting() {
            s.advance_count(&t);
        }
        assert_eq!(s.count, Some((1, 10)));
        assert!(t.grid().display_offset() > 1900, "scrolled to the match");
        assert!(s.visible_matches(&t).contains(s.current.as_ref().unwrap()));

        s.find(&mut t, Direction::Left);
        assert_eq!(text_at(&t, s.current.as_ref().unwrap()), "line 18");
        assert_eq!(s.status(), "2 of 10");

        // Newer again, then wrap past the newest to the oldest.
        s.find(&mut t, Direction::Right);
        assert_eq!(text_at(&t, s.current.as_ref().unwrap()), "line 19");
        s.find(&mut t, Direction::Right);
        assert_eq!(text_at(&t, s.current.as_ref().unwrap()), "line 10");
    }

    #[test]
    fn counting_is_bounded_and_invalidated() {
        let mut t = term(20, 5, &numbers(1500));
        let mut s = Search::new();
        s.set_query("line".into());
        s.find(&mut t, Direction::Left);
        assert!(s.counting());
        while s.counting() {
            s.advance_count(&t);
        }
        assert_eq!(s.count, Some((1, MAX_COUNT)));
        s.invalidate();
        assert!(s.starts.is_empty());
        assert!(!s.counting());
    }

    #[test]
    fn smart_case_and_bad_patterns() {
        let mut t = term(30, 4, "Hello there\nhello again\n");
        let mut s = Search::new();
        s.set_query("hello".into());
        s.find(&mut t, Direction::Left);
        assert_eq!(s.count.unwrap().1, 2, "lowercase ignores case");
        s.set_query("Hello".into());
        s.find(&mut t, Direction::Left);
        assert_eq!(s.count.unwrap().1, 1, "uppercase is exact");

        s.set_query("(unclosed".into());
        assert!(s.error);
        assert_eq!(s.status(), "bad pattern");
        s.find(&mut t, Direction::Left); // no panic, no match
        assert!(s.current.is_none());

        s.set_query("zzz".into());
        s.find(&mut t, Direction::Left);
        assert_eq!(s.status(), "no matches");
    }

    #[test]
    fn bar_text_fits_any_width() {
        let mut s = Search::new();
        s.set_query("needle".into());
        s.count = Some((3, 17));
        let wide = bar_text(&s, 100);
        assert_eq!(wide.chars().count(), 100);
        assert!(wide.starts_with(" Find: needle_"));
        assert!(wide.contains("3 of 17") && wide.contains("Esc close"));
        // Narrow: hints go, the status stays.
        let narrow = bar_text(&s, 30);
        assert_eq!(narrow.chars().count(), 30);
        assert!(narrow.contains("3 of 17") && !narrow.contains("Esc"));
        // A long query keeps its tail (where the cursor is) visible.
        s.set_query("x".repeat(50) + "END");
        let long = bar_text(&s, 30);
        assert_eq!(long.chars().count(), 30);
        assert!(long.contains("END_"));
        assert_eq!(bar_text(&s, 3).chars().count(), 3);
    }

    #[test]
    fn query_editing() {
        let mut s = Search::new();
        s.push('a');
        s.paste("b\nc");
        assert_eq!(s.query, "abc");
        s.backspace();
        assert_eq!(s.query, "ab");
        s.backspace();
        s.backspace();
        s.backspace();
        assert_eq!(s.query, "");
        assert_eq!(s.status(), "");
    }

    #[test]
    fn finish_selects_match_and_returns_to_bottom() {
        let mut t = term(20, 5, &numbers(200));
        let mut s = Search::new();
        s.set_query(r"line 42(?-u:\b)".into());
        s.find(&mut t, Direction::Left);
        finish(&mut t, s.current.as_ref());
        assert_eq!(t.grid().display_offset(), 0);
        assert_eq!(t.selection_to_string().as_deref(), Some("line 42"));
    }

    #[test]
    fn trims_url_punctuation() {
        assert_eq!(trim_url("https://a.org/x."), "https://a.org/x");
        assert_eq!(trim_url("https://a.org/x\"),"), "https://a.org/x");
        assert_eq!(
            trim_url("https://en.wikipedia.org/wiki/Foo_(bar)"),
            "https://en.wikipedia.org/wiki/Foo_(bar)"
        );
        assert_eq!(trim_url("https://a.org/x)"), "https://a.org/x");
        assert_eq!(trim_url("https://a.org/a_(b))."), "https://a.org/a_(b)");
    }

    #[test]
    fn finds_plain_url_under_point() {
        let mut t = term(40, 3, "see https://example.com/a_(b). ok\n");
        let mut f = LinkFinder::new();
        let row = Line(0);
        let (m, url) = f.link_at(&t, Point::new(row, Column(10))).unwrap();
        assert_eq!(url, "https://example.com/a_(b)");
        assert_eq!(*m.start(), Point::new(row, Column(4)));
        assert_eq!(*m.end(), Point::new(row, Column(28)));
        // The trimmed "." and the word before aren't links.
        assert!(f.link_at(&t, Point::new(row, Column(29))).is_none());
        assert!(f.link_at(&t, Point::new(row, Column(1))).is_none());
        // Off the grid is just nothing.
        assert!(f.link_at(&t, Point::new(Line(99), Column(0))).is_none());
        t.scroll_display(Scroll::Bottom);
    }

    #[test]
    fn finds_url_wrapped_across_rows() {
        // 20 columns: the URL wraps onto the second row.
        let t = term(20, 4, "go https://example.com/long/path\n");
        let mut f = LinkFinder::new();
        let (m, url) = f.link_at(&t, Point::new(Line(1), Column(2))).unwrap();
        assert_eq!(url, "https://example.com/long/path");
        assert_eq!(m.start().line, Line(0));
        assert_eq!(m.end().line, Line(1));
    }

    #[test]
    fn osc8_hyperlink_wins() {
        let t = term(
            40,
            3,
            "\x1b]8;;https://real.example/\x1b\\click here\x1b]8;;\x1b\\ plain\n",
        );
        let mut f = LinkFinder::new();
        let (m, url) = f.link_at(&t, Point::new(Line(0), Column(3))).unwrap();
        assert_eq!(url, "https://real.example/");
        assert_eq!(*m.start(), Point::new(Line(0), Column(0)));
        assert_eq!(*m.end(), Point::new(Line(0), Column(9)));
        assert!(f.link_at(&t, Point::new(Line(0), Column(12))).is_none());
    }
}
