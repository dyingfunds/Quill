//! Paints the terminal's grid. Snapshots it, then repaints only the rows that changed.

use crate::canvas::{blend, luma, Rect};
use crate::font::Fonts;
use crate::pictures::{self, over, Pictures, Placement, Reader, Scaled, Tile};
use crate::settings::{Id, Settings};
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use std::collections::HashMap;
use std::sync::Arc;

/// Scaled pictures kept ready to draw, in pixels. Anything over this is scaled again when drawn.
const KEEP_SCALED: usize = 16_000_000;

#[derive(Clone, Copy, PartialEq)]
struct Cell {
    c: char,
    /// Combining marks drawn over `c`; '\0' when unused.
    marks: [char; 2],
    fg: u32,
    bg: u32,
    line: u32,
    flags: Flags,
    tile: Option<Tile>,
}

/// How big one cell is, in pixels.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct CellSize {
    pub w: usize,
    pub h: usize,
}

/// Every color the terminal can name, worked out once from the settings.
pub struct Palette {
    table: [u32; 269],
    saturation: u32,
    selection: u32,
    bold_bright: bool,
    bold: bool,
    italic: bool,
}

impl Palette {
    pub fn new(s: &Settings) -> Palette {
        let mut table = [0; 269];
        for (i, slot) in table.iter_mut().enumerate() {
            *slot = match i {
                0..=15 => s.ansi(i),
                16..=255 => cube(i),
                257 => s.color(Id::Background),
                258 => s.color(Id::CursorColor),
                259..=266 => dim(s.ansi(i - 259)),
                267 => s.ansi(15),
                268 => dim(s.color(Id::Foreground)),
                _ => s.color(Id::Foreground),
            };
        }
        Palette {
            table,
            saturation: (s.int(Id::Saturation) * 256 / 100) as u32,
            selection: s.color(Id::Selection),
            bold_bright: s.on(Id::BoldBright),
            bold: s.on(Id::Bold),
            italic: s.on(Id::Italic),
        }
    }

    pub fn get(&self, i: usize) -> u32 {
        self.table.get(i).copied().unwrap_or(0)
    }

    fn indexed(&self, i: usize, colors: &Colors) -> u32 {
        match colors[i] {
            Some(c) => self.fade((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32),
            // The theme's own background, text and cursor are left exactly as chosen.
            None if i >= 256 && !(259..=266).contains(&i) => self.get(i),
            None => self.fade(self.get(i)),
        }
    }

    fn resolve(&self, color: Color, bold: bool, colors: &Colors) -> u32 {
        match color {
            Color::Spec(c) => self.fade((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32),
            Color::Indexed(i) => self.indexed(i as usize, colors),
            Color::Named(n) if bold && self.bold_bright && (n as usize) < 8 => self.indexed(n as usize + 8, colors),
            Color::Named(n) => self.indexed(n as usize, colors),
        }
    }

    /// Moves a color towards grey by however much the settings ask for.
    fn fade(&self, c: u32) -> u32 {
        if self.saturation >= 256 {
            return c;
        }
        let grey = luma(c);
        let f = |s: u32| ((c >> s & 255) * self.saturation + grey * (256 - self.saturation)) >> 8;
        f(16) << 16 | f(8) << 8 | f(0)
    }
}

fn cube(i: usize) -> u32 {
    match i {
        16..=231 => {
            let level = |v: usize| if v == 0 { 0 } else { 55 + 40 * v as u32 };
            let n = i - 16;
            level(n / 36) << 16 | level(n / 6 % 6) << 8 | level(n % 6)
        }
        _ => (8 + 10 * (i as u32 - 232)) * 0x010101,
    }
}

fn dim(c: u32) -> u32 {
    let f = |s: u32| (c >> s & 0xff) * 2 / 3;
    f(16) << 16 | f(8) << 8 | f(0)
}

/// Where things are in the window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub border: usize,
    pub padding: usize,
}

impl Frame {
    /// Top left corner of the grid.
    pub fn origin(&self) -> usize {
        self.border + self.padding
    }
    /// Everything within the border.
    pub fn inside(&self) -> Rect {
        Rect::new(0, 0, self.w as i32, self.h as i32).inset(self.border as i32)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct CursorCell {
    pub col: usize,
    pub row: usize,
    pub shape: CursorShape,
    pub wide: bool,
}

#[derive(Default)]
pub struct Renderer {
    cols: usize,
    rows: usize,
    now: Vec<Cell>,
    shown: Vec<Cell>,
    /// The pictures on screen.
    placements: HashMap<u32, Arc<Placement>>,
    scaled: HashMap<u32, Scaled>,
    /// The cell size and saturation they were scaled for.
    scaled_for: (CellSize, u32),
}

impl Renderer {
    /// Copy what is on screen. Runs with the terminal locked, so it only copies.
    pub fn snapshot<T: EventListener>(&mut self, term: &Term<T>, palette: &Palette, pictures: &Pictures) -> Option<CursorCell> {
        let (cols, rows) = (term.columns(), term.screen_lines());
        if (cols, rows) != (self.cols, self.rows) {
            (self.cols, self.rows) = (cols, rows);
            self.shown.clear();
        }
        self.now.clear();
        self.now.reserve(cols * rows);
        let content = term.renderable_content();
        let colors = content.colors;
        let offset = content.display_offset as i32;
        let grid = term.grid();
        let store = pictures.store();
        let mut reader = Reader::default();
        self.placements.clear();
        for row in 0..rows {
            let line = Line(row as i32 - offset);
            let src = &grid[line];
            reader.new_row();
            for col in 0..cols {
                let cell = &src[Column(col)];
                let flags = cell.flags;
                let mut fg = palette.resolve(cell.fg, flags.contains(Flags::BOLD), colors);
                let mut bg = palette.resolve(cell.bg, false, colors);
                if flags.contains(Flags::DIM) && !matches!(cell.fg, Color::Named(NamedColor::DimForeground)) {
                    fg = dim(fg);
                }
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if let Some(range) = &content.selection {
                    if range.contains(Point::new(line, Column(col))) {
                        bg = palette.selection;
                    }
                }
                let mut marks = ['\0'; 2];
                let mut underline = fg;
                if cell.extra.is_some() {
                    if let Some(zw) = cell.zerowidth() {
                        for (to, from) in marks.iter_mut().zip(zw) {
                            *to = *from;
                        }
                    }
                    if let Some(c) = cell.underline_color() {
                        underline = palette.resolve(c, false, colors);
                    }
                }
                let hidden = Flags::HIDDEN | Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
                let tile = match cell.c {
                    pictures::MARK => store.cell_tile(cell, col),
                    pictures::PLACEHOLDER => reader.read(cell, &store),
                    _ => {
                        reader.new_row();
                        None
                    }
                };
                let picture = matches!(cell.c, pictures::MARK | pictures::PLACEHOLDER);
                if let Some(t) = tile {
                    if let Some(p) = store.get(t.key) {
                        self.placements.entry(t.key).or_insert_with(|| p.clone());
                    }
                }
                if picture {
                    // What the cell says is for finding the picture. None of it is to be drawn.
                    self.now.push(Cell { c: ' ', marks: ['\0'; 2], fg: 0, bg, line: 0, flags: Flags::empty(), tile });
                    continue;
                }
                let c = if flags.intersects(hidden) { ' ' } else { cell.c };
                self.now.push(Cell { c, marks, fg, bg, line: underline, flags, tile: None });
            }
        }
        let cursor = content.cursor;
        let row = cursor.point.line.0 + offset;
        let visible = cursor.shape != CursorShape::Hidden
            && content.mode.contains(TermMode::SHOW_CURSOR)
            && (0..rows as i32).contains(&row)
            && cursor.point.column.0 < cols;
        visible.then(|| CursorCell {
            col: cursor.point.column.0,
            row: row as usize,
            shape: cursor.shape,
            wide: grid[cursor.point].flags.contains(Flags::WIDE_CHAR),
        })
    }

    /// Paint into `buf` and return the areas that were touched.
    pub fn paint(
        &mut self, buf: &mut [u32], frame: &Frame, fonts: &mut Fonts, palette: &Palette, border: u32, full: bool,
    ) -> Vec<Rect> {
        let full = full || self.shown.len() != self.now.len();
        let (w, h, left) = (frame.w, frame.h, frame.origin());
        let background = palette.get(NamedColor::Background as usize);
        let mut areas: Vec<Rect> = Vec::new();
        if full {
            let mut canvas = crate::canvas::Canvas::new(buf, w, h);
            canvas.fill(Rect::new(0, 0, w as i32, h as i32), border);
            canvas.fill(frame.inside(), background);
            areas.push(Rect::new(0, 0, w as i32, h as i32));
        }
        let cell = CellSize { w: fonts.cell_w, h: fonts.cell_h };
        if self.scaled_for != (cell, palette.saturation) {
            self.scaled.clear();
            self.scaled_for = (cell, palette.saturation);
        }
        // Pictures that went away are not worth keeping ready.
        self.scaled.retain(|key, _| self.placements.contains_key(key));
        let mut pen = Pen { w, left, background, border: frame.border, palette, fonts };
        for row in 0..self.rows {
            let range = row * self.cols..(row + 1) * self.cols;
            if !full && self.now[range.clone()] == self.shown[range.clone()] {
                continue;
            }
            let ch = pen.fonts.cell_h;
            let y = left + row * ch;
            if y + ch + frame.border > h || left + self.cols * pen.fonts.cell_w + frame.border > w {
                continue; // The window shrank and the grid has not caught up yet.
            }
            let buf = &mut buf[y * w..(y + ch) * w];
            pen.row(&self.now[range.clone()], buf);
            for (col, cell) in self.now[range].iter().enumerate() {
                if let Some(t) = cell.tile {
                    let Some(p) = self.placements.get(&t.key) else { continue };
                    pen.tile(buf, col, t, p, &mut self.scaled);
                }
            }
            if !full {
                match areas.last_mut() {
                    Some(r) if r.bottom() == y as i32 => r.h += ch as i32,
                    _ => areas.push(Rect::new(0, y as i32, w as i32, ch as i32)),
                }
            }
        }
        std::mem::swap(&mut self.now, &mut self.shown);
        areas
    }
}

struct Pen<'a> {
    w: usize,
    left: usize,
    background: u32,
    border: usize,
    palette: &'a Palette,
    fonts: &'a mut Fonts,
}

impl Pen<'_> {
    /// `buf` is just this row's pixels, so nothing can spill into its neighbours.
    fn row(&mut self, cells: &[Cell], buf: &mut [u32]) {
        let (w, left) = (self.w, self.left);
        let (cw, ch) = (self.fonts.cell_w, self.fonts.cell_h);
        // Clear the padding too: letters may lean into it.
        for line in buf.chunks_mut(w) {
            line[self.border..left].fill(self.background);
            line[left + cells.len() * cw..w - self.border].fill(self.background);
        }
        let mut start = 0;
        while start < cells.len() {
            let bg = cells[start].bg;
            let end = cells[start..].iter().position(|c| c.bg != bg).map_or(cells.len(), |n| start + n);
            for y in 0..ch {
                buf[y * w + left + start * cw..y * w + left + end * cw].fill(bg);
            }
            start = end;
        }
        for (i, cell) in cells.iter().enumerate() {
            let x = left + i * cw;
            let bold = self.palette.bold && cell.flags.contains(Flags::BOLD);
            let italic = self.palette.italic && cell.flags.contains(Flags::ITALIC);
            let style = bold as u8 | (italic as u8) << 1;
            let wide = cell.flags.contains(Flags::WIDE_CHAR);
            if cell.c != ' ' && cell.c != '\t' {
                self.letter(buf, x, cell.c, style, wide, cell.fg);
            }
            for mark in cell.marks {
                if mark != '\0' && !('\u{fe00}'..='\u{fe0f}').contains(&mark) && mark != '\u{200d}' {
                    self.letter(buf, x, mark, style, false, cell.fg);
                }
            }
            if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                decorate(buf, w, x, cell, self.fonts);
            }
            if cell.flags.contains(Flags::STRIKEOUT) {
                let y = (self.fonts.ascent.max(0) as usize * 2 / 3).min(ch - 1);
                for y in y..(y + self.fonts.stroke).min(ch) {
                    buf[y * w + x..y * w + x + cw].fill(cell.fg);
                }
            }
        }
    }

    /// One cell's worth of a picture.
    fn tile(&mut self, buf: &mut [u32], col: usize, t: Tile, p: &Placement, scaled: &mut HashMap<u32, Scaled>) {
        let cell = CellSize { w: self.fonts.cell_w, h: self.fonts.cell_h };
        let (x, y, w, h) = p.area(cell);
        let kept: usize = scaled.values().map(|s| s.data.len()).sum();
        if !scaled.contains_key(&t.key) && w.saturating_mul(h) <= KEEP_SCALED.saturating_sub(kept) {
            let mut s = p.scale(cell);
            s.data.iter_mut().for_each(|c| *c = *c & 0xff000000 | self.palette.fade(*c & 0xffffff));
            scaled.insert(t.key, s);
        }
        let ready = scaled.get(&t.key);
        for row in 0..cell.h {
            let py = (t.row as usize * cell.h + row) as i32 - y;
            if py < 0 || py >= h as i32 {
                continue;
            }
            for i in 0..cell.w {
                let px = (t.col as usize * cell.w + i) as i32 - x;
                if px < 0 || px >= w as i32 {
                    continue;
                }
                let color = match ready {
                    Some(s) => s.data[py as usize * w + px as usize],
                    None => {
                        let c = p.sample(px as usize, py as usize, w, h);
                        c & 0xff000000 | self.palette.fade(c & 0xffffff)
                    }
                };
                let under = &mut buf[row * self.w + self.left + col * cell.w + i];
                *under = over(*under, color);
            }
        }
    }

    fn letter(&mut self, buf: &mut [u32], x: usize, c: char, style: u8, wide: bool, fg: u32) {
        let (w, ch, ascent) = (self.w, self.fonts.cell_h, self.fonts.ascent);
        let (lo, hi) = (self.border as i32, (w - self.border) as i32);
        let Some(g) = self.fonts.glyph(c, style, wide) else { return };
        let gx = x as i32 + g.left;
        let gy = ascent - g.top;
        let y0 = (-gy).max(0) as usize;
        let y1 = (g.height as i32).min(ch as i32 - gy).max(0) as usize;
        let x0 = (lo - gx).max(0) as usize;
        let x1 = (g.width as i32).min(hi - gx).max(0) as usize;
        for y in y0..y1 {
            let at = (gy + y as i32) as usize * w;
            for col in x0..x1 {
                let p = &mut buf[at + (gx + col as i32) as usize];
                let i = y * g.width + col;
                if g.color {
                    let s = &g.data[i * 4..i * 4 + 4];
                    let rgb = (s[0] as u32) << 16 | (s[1] as u32) << 8 | s[2] as u32;
                    *p = blend(*p, rgb, s[3] as u32);
                } else {
                    match g.data[i] {
                        0 => {}
                        255 => *p = fg,
                        a => *p = blend(*p, fg, a as u32),
                    }
                }
            }
        }
    }
}

fn decorate(buf: &mut [u32], w: usize, x: usize, cell: &Cell, fonts: &Fonts) {
    let (cw, ch) = (fonts.cell_w, fonts.cell_h);
    let y = fonts.underline;
    for i in 0..cw {
        let offset = if cell.flags.contains(Flags::UNDERCURL) {
            (((i as f32 / cw as f32) * std::f32::consts::TAU).sin() * 1.5).round() as isize
        } else {
            0
        };
        let on = if cell.flags.contains(Flags::DOTTED_UNDERLINE) {
            i % 2 == 0
        } else if cell.flags.contains(Flags::DASHED_UNDERLINE) {
            i < cw * 2 / 3
        } else {
            true
        };
        if !on {
            continue;
        }
        for s in 0..fonts.stroke {
            let yy = (y as isize + s as isize + offset).clamp(0, ch as isize - 1) as usize;
            buf[yy * w + x + i] = cell.line;
        }
        if cell.flags.contains(Flags::DOUBLE_UNDERLINE) {
            buf[(y + 2).min(ch - 1) * w + x + i] = cell.line;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Value;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::sync::FairMutex;
    use alacritty_terminal::term::{test::TermSize, Config};
    use alacritty_terminal::vte::ansi::Processor;

    struct Screen {
        term: FairMutex<Term<VoidListener>>,
        parser: Processor,
        pictures: Pictures,
        splitter: pictures::Splitter,
        renderer: Renderer,
        fonts: Fonts,
        palette: Palette,
        frame: Frame,
        buf: Vec<u32>,
    }

    impl Screen {
        fn new(s: &Settings) -> Screen {
            let fonts = Fonts::new(s);
            let frame = Frame { w: 20 * fonts.cell_w + 24, h: 5 * fonts.cell_h + 24, border: 2, padding: 10 };
            let term = Term::new(Config::default(), &TermSize::new(20, 5), VoidListener);
            let buf = vec![0; frame.w * frame.h];
            let pictures = Pictures::default();
            pictures.set_cell(CellSize { w: fonts.cell_w, h: fonts.cell_h });
            Screen { term: FairMutex::new(term), pictures, splitter: Default::default(), parser: Processor::new(), renderer: Renderer::default(), fonts, palette: Palette::new(s), frame, buf }
        }
        fn feed(&mut self, text: &str) -> (Option<CursorCell>, Vec<Rect>) {
            crate::pty::feed(text.as_bytes(), &mut self.splitter, &mut self.parser, &self.term, &self.pictures, &VoidListener);
            let cursor = self.renderer.snapshot(&self.term.lock(), &self.palette, &self.pictures);
            let areas = self.renderer.paint(&mut self.buf, &self.frame, &mut self.fonts, &self.palette, 0xff00ff, false);
            (cursor, areas)
        }
        fn cell(&self, col: usize, row: usize) -> Vec<u32> {
            let (cw, ch, o) = (self.fonts.cell_w, self.fonts.cell_h, self.frame.origin());
            let at = |x: usize, y: usize| self.buf[(o + row * ch + y) * self.frame.w + o + col * cw + x];
            (0..ch).flat_map(|y| (0..cw).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect()
        }
    }

    #[test]
    fn repaints_only_rows_that_changed() {
        let mut s = Screen::new(&Settings::default());
        assert_eq!(s.feed("").1, [Rect::new(0, 0, s.frame.w as i32, s.frame.h as i32)]);
        let (cursor, areas) = s.feed("hi");
        assert_eq!((cursor.unwrap().col, cursor.unwrap().row), (2, 0));
        assert_eq!(areas.len(), 1);
        assert_eq!(areas[0].h, s.fonts.cell_h as i32);
        assert!(s.feed("").1.is_empty(), "nothing changed, nothing painted");
        assert!(s.cell(0, 0).iter().any(|p| luma(*p) > 150), "the letter is there");
        let background = Settings::default().color(Id::Background);
        assert!(s.cell(5, 0).iter().all(|p| *p == background));
    }

    #[test]
    fn partial_painting_matches_full_painting() {
        let mut s = Screen::new(&Settings::default());
        for text in ["plain \x1b[1mbold\x1b[0m", "\r\n\x1b[44m日本\x1b[0m e\u{301}", "\x1b[H\x1b[Kjjj", "\r\n\r\n\x1b[4;31mx\x1b[7m y"] {
            s.feed(text);
        }
        let partial = s.buf.clone();
        s.renderer.snapshot(&s.term.lock(), &s.palette, &s.pictures);
        s.renderer.paint(&mut s.buf, &s.frame, &mut s.fonts, &s.palette, 0xff00ff, true);
        assert!(partial == s.buf);
    }

    #[test]
    fn border_is_never_drawn_over() {
        let mut s = Screen::new(&Settings::default());
        for _ in 0..6 {
            s.feed("\x1b[41mWWWWWWWWWWWWWWWWWWWW████████████████████");
        }
        let (w, h) = (s.frame.w, s.frame.h);
        for (i, p) in s.buf.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let edge = x < 2 || y < 2 || x >= w - 2 || y >= h - 2;
            assert_eq!(edge, *p == 0xff00ff);
        }
    }

    #[test]
    fn zero_saturation_is_black_and_white() {
        let mut set = Settings::default();
        set.set(Id::Saturation, Value::Int(0));
        let mut s = Screen::new(&set);
        s.feed("\x1b[31ma\x1b[48;2;255;0;0mb\x1b[38;5;46mc");
        for col in 0..3 {
            for p in s.cell(col, 0) {
                assert!((p >> 16) == (p >> 8 & 255) && (p & 255) == (p >> 16), "{p:06x}");
            }
        }
    }

    #[test]
    fn every_text_setting_at_its_extremes() {
        for (id, values) in [
            (Id::FontSize, [6, 48]), (Id::LineHeight, [80, 200]), (Id::LetterSpacing, [-3, 12]), (Id::FontWeight, [0, 10]),
        ] {
            for v in values {
                let mut set = Settings::default();
                set.set(id, Value::Int(v));
                let mut s = Screen::new(&set);
                s.feed("gjQ\x1b[1;3;4;9mW┼█é日😀\x1b[4:3mx");
            }
        }
    }

    /// A picture of one color, `cols` by `rows` cells.
    fn picture(s: &Screen, keys: &str, cols: usize, rows: usize) -> String {
        use base64::Engine;
        let (w, h) = (cols * s.fonts.cell_w, rows * s.fonts.cell_h);
        let data = base64::engine::general_purpose::STANDARD.encode([255, 0, 0].repeat(w * h));
        format!("\x1b_Ga=T,f=24,s={w},v={h},{keys};{data}\x1b\\")
    }

    #[test]
    fn pictures_are_drawn_and_put_away() {
        let mut s = Screen::new(&Settings::default());
        s.feed("ab");
        let p = picture(&s, "i=1", 2, 2);
        s.feed(&p);
        for (col, row) in [(2, 0), (3, 0), (2, 1), (3, 1)] {
            assert!(s.cell(col, row).iter().all(|p| *p == 0xff0000), "{col} {row}");
        }
        assert!(s.cell(4, 0).iter().all(|p| *p != 0xff0000));
        assert!(s.feed("").1.is_empty(), "a picture at rest is not painted again");
        let partial = s.buf.clone();
        s.renderer.snapshot(&s.term.lock(), &s.palette, &s.pictures);
        s.renderer.paint(&mut s.buf, &s.frame, &mut s.fonts, &s.palette, 0xff00ff, true);
        assert!(partial == s.buf);
        s.feed("\x1b_Ga=d\x1b\\");
        assert!(s.cell(2, 0).iter().all(|p| *p != 0xff0000));
        assert!(s.renderer.scaled.is_empty());
    }

    #[test]
    fn pictures_fade_with_everything_else() {
        let mut set = Settings::default();
        set.set(Id::Saturation, Value::Int(0));
        let mut s = Screen::new(&set);
        let p = picture(&s, "", 1, 1);
        s.feed(&p);
        assert!(s.cell(0, 0).iter().all(|p| *p == luma(0xff0000) * 0x010101));
    }

    #[test]
    fn a_picture_too_big_to_keep_scaled_is_still_drawn() {
        let mut s = Screen::new(&Settings::default());
        s.feed("\x1b_Ga=T,f=24,s=1,v=1,c=4000,r=4000,C=1;/wAA\x1b\\");
        assert!(s.cell(19, 4).iter().all(|p| *p == 0xff0000));
        assert!(s.renderer.scaled.is_empty());
    }

    #[test]
    fn hidden_cursor_is_hidden() {
        let mut s = Screen::new(&Settings::default());
        assert!(s.feed("\x1b[?25l").0.is_none());
        assert!(s.feed("\x1b[?25h").0.is_some());
        assert!(s.feed("日").0.is_some_and(|c| c.col == 2 && !c.wide));
        assert!(s.feed("\x1b[1;1H").0.is_some_and(|c| c.wide));
    }

    #[test]
    fn color_cube() {
        assert_eq!(cube(16), 0);
        assert_eq!(cube(196), 0xff0000);
        assert_eq!(cube(231), 0xffffff);
        assert_eq!(cube(232), 0x080808);
    }

    #[test]
    fn a_window_too_small_for_the_grid_is_fine() {
        let mut s = Screen::new(&Settings::default());
        s.frame = Frame { w: 40, h: 30, border: 2, padding: 10 };
        s.buf = vec![0; 40 * 30];
        s.feed("hello");
        s.frame = Frame { w: 3, h: 2, border: 12, padding: 120 };
        s.buf = vec![0; 6];
        s.feed("\x1b[2Jmore");
    }
}
