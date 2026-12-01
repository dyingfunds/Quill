//! Links in the terminal: finding the one under the pointer, and opening it.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;
use std::process::Command;

/// Only ever these. Opening files because of something printed on screen would not be safe.
const SCHEMES: [&str; 4] = ["https://", "http://", "ftp://", "mailto:"];
/// How many lines a wrapped address may take up in each direction.
const MOST_LINES: i32 = 30;
const MOST_LETTERS: usize = 4096;

#[derive(Clone, PartialEq, Debug)]
pub struct Link {
    pub url: String,
    /// What is on screen is not the address itself.
    pub hidden: bool,
    /// Row on screen, first column, and the one after the last.
    pub cells: Vec<(usize, usize, usize)>,
}

/// The link at a place in the grid, if there is one.
pub fn at<T>(term: &Term<T>, point: Point) -> Option<Link> {
    let grid = term.grid();
    let (cols, rows) = (term.columns(), term.screen_lines());
    let offset = grid.display_offset() as i32;
    if let Some(hyperlink) = grid[point].hyperlink() {
        let url = hyperlink.uri().to_string();
        if !safe(&url) {
            return None;
        }
        let mut cells = vec![];
        for row in 0..rows {
            let line = &grid[Line(row as i32 - offset)];
            let same = |c: usize| line[Column(c)].extra.is_some() && line[Column(c)].hyperlink().as_ref() == Some(&hyperlink);
            push_runs(&mut cells, row, cols, same);
        }
        return Some(Link { url, hidden: true, cells });
    }

    // The whole line, as it was before it was wrapped.
    let wraps = |line: i32| grid[Line(line)][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    let (mut first, mut last) = (point.line.0, point.line.0);
    while first > term.topmost_line().0 && point.line.0 - first < MOST_LINES && wraps(first - 1) {
        first -= 1;
    }
    while last < term.bottommost_line().0 && last - point.line.0 < MOST_LINES && wraps(last) {
        last += 1;
    }
    let mut letters: Vec<(char, Point)> = vec![];
    for line in first..=last {
        for col in 0..cols {
            let cell = &grid[Line(line)][Column(col)];
            if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                letters.push((cell.c, Point::new(Line(line), Column(col))));
            }
        }
    }
    let here = letters.iter().rposition(|l| l.1 <= point)?;
    let text: Vec<char> = letters.iter().map(|l| l.0).collect();
    let (from, to) = find(&text, here)?;
    let url: String = text[from..to].iter().collect();
    if !safe(&url) {
        return None;
    }
    let mut cells = vec![];
    for row in 0..rows {
        let line = Line(row as i32 - offset);
        let on = |c: usize| {
            let p = Point::new(line, Column(c));
            p >= letters[from].1 && p <= letters[to - 1].1
        };
        push_runs(&mut cells, row, cols, on);
    }
    Some(Link { url, hidden: false, cells })
}

fn push_runs(cells: &mut Vec<(usize, usize, usize)>, row: usize, cols: usize, on: impl Fn(usize) -> bool) {
    let mut start = None;
    for col in 0..=cols {
        let now = col < cols && on(col);
        match start {
            None if now => start = Some(col),
            Some(s) if !now => {
                cells.push((row, s, col));
                start = None;
            }
            _ => {}
        }
    }
}

/// The address that covers `here`: where it starts, and where the next letter after it is.
fn find(text: &[char], here: usize) -> Option<(usize, usize)> {
    // Addresses have no spaces, so only this much has to be looked at.
    let start = text[..=here].iter().rposition(|c| !belongs(*c)).map_or(0, |n| n + 1);
    let end = text[here..].iter().position(|c| !belongs(*c)).map_or(text.len(), |n| here + n);
    let mut from = None;
    for i in start..end {
        let begins = SCHEMES.iter().any(|s| s.chars().enumerate().all(|(k, c)| text.get(i + k).is_some_and(|t| t.eq_ignore_ascii_case(&c))));
        if begins && (i == 0 || !text[i - 1].is_alphanumeric()) && i <= here {
            from = Some(i);
        }
    }
    let from = from?;
    let mut to = end.min(from + MOST_LETTERS);
    // Punctuation after an address is the sentence's, and so is a bracket that was opened before it.
    while to > from {
        let count = |c: char| text[from..to].iter().filter(|t| **t == c).count();
        let drop = match text[to - 1] {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => true,
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            _ => false,
        };
        if !drop {
            break;
        }
        to -= 1;
    }
    let bare = SCHEMES.iter().any(|s| to - from <= s.len() && text[from..to].iter().collect::<String>().eq_ignore_ascii_case(s));
    (here < to && !bare).then_some((from, to))
}

fn belongs(c: char) -> bool {
    !(c.is_whitespace() || c.is_control() || "<>\"`{}|\\^".contains(c) || ('\u{2500}'..='\u{259f}').contains(&c))
}

fn safe(url: &str) -> bool {
    let known = SCHEMES.iter().any(|s| url.get(..s.len()).is_some_and(|u| u.eq_ignore_ascii_case(s)));
    known && url.len() <= MOST_LETTERS && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub fn open(url: &str) {
    if !safe(url) {
        return;
    }
    match Command::new("xdg-open").arg(url).spawn() {
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => eprintln!("quill: the link could not be opened: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::{test::TermSize, Config};
    use alacritty_terminal::vte::ansi::Processor;

    fn term(text: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(20, 5), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, text.as_bytes());
        term
    }

    fn url(text: &str, line: i32, col: usize) -> Option<String> {
        at(&term(text), Point::new(Line(line), Column(col))).map(|l| l.url)
    }

    #[test]
    fn addresses_are_found_wherever_they_are_pointed_at() {
        for (text, wanted) in [
            ("see https://a.b/c?d=e now", Some("https://a.b/c?d=e")),
            ("(https://a.b/c).", Some("https://a.b/c")),
            ("https://a.b/(c)", Some("https://a.b/(c)")),
            ("<HTTP://a.b>, x", Some("HTTP://a.b")),
            ("mailto:me@a.b", Some("mailto:me@a.b")),
            ("x=https://a.b!", Some("https://a.b")),
            ("a https:// b", None),
            ("xhttps://a.b", None),
            ("file:///etc/passwd", None),
            ("javascript:alert(1)", None),
            ("plain words", None),
        ] {
            let letters: Vec<char> = text.chars().collect();
            let found: Vec<(usize, usize)> = (0..letters.len()).filter_map(|i| find(&letters, i)).collect();
            assert!(found.windows(2).all(|w| w[0] == w[1]), "{text}");
            let got = found.first().map(|(a, b)| letters[*a..*b].iter().collect::<String>());
            assert_eq!(got.as_deref(), wanted, "{text}");
            if let Some((a, b)) = found.first() {
                assert_eq!(found.len(), b - a, "{text}");
            }
        }
    }

    #[test]
    fn wrapped_addresses_are_whole() {
        let text = "go https://example.com/a/long/path end";
        let t = term(text);
        for p in [Point::new(Line(0), Column(5)), Point::new(Line(1), Column(0))] {
            let link = at(&t, p).unwrap();
            assert_eq!(link.url, "https://example.com/a/long/path");
            assert_eq!(link.cells, [(0, 3, 20), (1, 0, 14)]);
            assert!(!link.hidden);
        }
        assert_eq!(url(text, 1, 15), None);
        assert_eq!(url("https://a.b\r\nnext", 1, 0), None, "a new line is not a wrapped one");
    }

    #[test]
    fn wide_letters_do_not_shift_it() {
        assert_eq!(at(&term("日本 http://a.b x"), Point::new(Line(0), Column(5))).unwrap().cells, [(0, 5, 15)]);
    }

    #[test]
    fn hyperlinks() {
        let link = |u: &str| format!("a \x1b]8;;{u}\x1b\\text\x1b]8;;\x1b\\ b");
        let t = term(&link("https://a.b"));
        let found = at(&t, Point::new(Line(0), Column(3))).unwrap();
        assert_eq!((found.url.as_str(), found.hidden, found.cells.as_slice()), ("https://a.b", true, &[(0, 2, 6)][..]));
        assert!(at(&t, Point::new(Line(0), Column(7))).is_none());
        for bad in ["file:///bin/sh", "-x", "https://a b", "smb://x", ""] {
            assert_eq!(url(&link(bad), 0, 3), None, "{bad}");
        }
    }

    #[test]
    fn links_in_the_history() {
        let mut t = term("https://a.b\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6");
        t.scroll_display(alacritty_terminal::grid::Scroll::Top);
        let link = at(&t, Point::new(Line(-2), Column(0))).unwrap();
        assert_eq!(link.cells, [(0, 0, 11)]);
    }

    #[test]
    fn never_panics() {
        for text in ["", "日", "https://", "\x1b]8;;https://a.b\x07x", "https://日本", "xxxxxxxxxxxxxxxxxxxhttps://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"] {
            let t = term(text);
            for line in 0..5 {
                for col in 0..20 {
                    at(&t, Point::new(Line(line), Column(col)));
                }
            }
        }
    }
}
