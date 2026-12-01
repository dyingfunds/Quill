//! Pictures, sent with the Kitty graphics protocol or iTerm's inline images.
//!
//! Where a picture is shown is written into the terminal's own cells: each one it covers holds `MARK`, with
//! the placement's number as its text color, and its row and column within the picture as its underline
//! color. Scrolling, erasing, history and the alternate screen then need no help to get pictures right.

use crate::render::CellSize;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, GridCell};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, Handler, Rgb};
use base64::alphabet::STANDARD;
use base64::engine::{general_purpose::GeneralPurpose, general_purpose::GeneralPurposeConfig, DecodePaddingMode};
use base64::Engine;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::sync::{Arc, Mutex, MutexGuard};

/// Both are from Unicode's private area. The second is Kitty's, for programs that place pictures as text.
pub const MARK: char = '\u{10eeef}';
pub const PLACEHOLDER: char = '\u{10eeee}';

const MAX_SIDE: u32 = 10_000;
const MAX_PIXELS: usize = 25_000_000;
/// All pictures together, in pixels of four bytes each.
const QUOTA: usize = 16_000_000;
const MAX_DATA: usize = MAX_PIXELS * 4 + 1024;
const MAX_IMAGES: usize = 1024;
const MAX_PLACEMENTS: usize = 4096;
/// The longest single command. Programs split anything big into 4096 byte pieces.
const MAX_COMMAND: usize = 32 << 20;
const MAX_CELLS: u32 = 4000;

/// Forgiving, as Kitty is: chafa leaves stray bits at the end of every piece.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

// ---- finding commands in a program's output ----

#[derive(Default, Clone, Copy, PartialEq)]
enum At {
    #[default]
    Text,
    Escape,
    Start,
    /// How much of `INLINE` has matched.
    Inline(usize),
    Command,
    CommandEscape,
}

/// How an iTerm picture starts, after its `ESC ]`.
const INLINE: &[u8] = b"1337;File=";

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub enum Part {
    #[default]
    Text,
    Kitty,
    Inline,
}

/// Separates picture commands, `ESC _ G ... ESC \` and `ESC ] 1337 ; File= ... BEL`, from everything else.
#[derive(Default)]
pub struct Splitter {
    at: At,
    /// What kind of command is being read.
    kind: Part,
    command: Vec<u8>,
    too_long: bool,
}

impl Splitter {
    /// Calls `f` with each piece, and what it is.
    pub fn split(&mut self, bytes: &[u8], mut f: impl FnMut(&[u8], Part)) {
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            match self.at {
                At::Text => {
                    let end = text_end(bytes, i);
                    if end > i {
                        f(&bytes[i..end], Part::Text);
                    }
                    i = end;
                    if i < bytes.len() {
                        self.at = At::Escape;
                        i += 1;
                    }
                }
                At::Escape if b == b'_' => {
                    self.at = At::Start;
                    i += 1;
                }
                At::Escape if b == b']' => {
                    self.at = At::Inline(0);
                    i += 1;
                }
                At::Escape if b == 0x1b => i += 1,
                // Not for us after all, so hand over what was held back.
                At::Escape => {
                    f(b"\x1b", Part::Text);
                    self.at = At::Text;
                    i += self.one(bytes, i, &mut f);
                }
                At::Inline(n) if b == INLINE[n] => {
                    i += 1;
                    self.at = At::Inline(n + 1);
                    if n + 1 == INLINE.len() {
                        self.at = At::Command;
                        self.kind = Part::Inline;
                        self.command.clear();
                        self.too_long = false;
                    }
                }
                At::Inline(n) => {
                    f(b"\x1b]", Part::Text);
                    f(&INLINE[..n], Part::Text);
                    self.at = At::Text;
                }
                At::Start if b == b'G' => {
                    self.at = At::Command;
                    self.kind = Part::Kitty;
                    self.command.clear();
                    self.too_long = false;
                    i += 1;
                }
                At::Start => {
                    f(b"\x1b_", Part::Text);
                    self.at = At::Text;
                }
                At::Command => {
                    let inline = self.kind == Part::Inline;
                    let stop = |b: &u8| matches!(*b, 0x1b | 0x18 | 0x1a) || (inline && *b == 0x07);
                    let end = bytes[i..].iter().position(stop).map_or(bytes.len(), |n| i + n);
                    if self.command.len() + end - i > MAX_COMMAND {
                        self.too_long = true;
                        self.command = Vec::new();
                    }
                    if !self.too_long {
                        self.command.extend_from_slice(&bytes[i..end]);
                    }
                    i = end;
                    if i < bytes.len() {
                        match bytes[i] {
                            0x1b => self.at = At::CommandEscape,
                            0x07 => self.finish(&mut f),
                            // Cancelled.
                            _ => self.at = At::Text,
                        }
                        i += 1;
                    }
                }
                At::CommandEscape if b == b'\\' => {
                    self.finish(&mut f);
                    i += 1;
                }
                At::CommandEscape => self.at = At::Escape,
            }
        }
    }

    fn finish(&mut self, f: &mut impl FnMut(&[u8], Part)) {
        if !self.too_long {
            f(&self.command, self.kind);
        }
        if self.command.capacity() > 1 << 16 {
            self.command = Vec::new();
        }
        self.at = At::Text;
    }

    /// The byte after an escape that was not ours goes out with the text that follows it.
    fn one(&self, bytes: &[u8], i: usize, f: &mut impl FnMut(&[u8], Part)) -> usize {
        let end = text_end(bytes, i);
        f(&bytes[i..end], Part::Text);
        end - i
    }
}

/// Where to stop: at the escape of an `ESC _` or `ESC ]`, or at one that ends the piece and so may become one.
/// Text is not cut at other escapes, since that makes printing a lot of it noticeably slower.
fn text_end(bytes: &[u8], from: usize) -> usize {
    let mut i = from;
    while let Some(n) = memchr::memchr(0x1b, &bytes[i..]) {
        match bytes.get(i + n + 1) {
            None | Some(b'_' | b']') => return i + n,
            Some(0x1b) => i += n + 1,
            Some(_) => i += n + 2,
        }
    }
    bytes.len()
}

// ---- understanding them ----

/// The settings before the data. Names are the protocol's own letters.
#[derive(Clone, Default)]
struct Keys {
    values: HashMap<u8, u32>,
    z: i32,
}

impl Keys {
    fn parse(text: &[u8]) -> Keys {
        let mut keys = Keys::default();
        for pair in text.split(|b| *b == b',') {
            let [key, b'=', value @ ..] = pair else { continue };
            let text = std::str::from_utf8(value).unwrap_or("");
            match key {
                b'z' => keys.z = text.parse().unwrap_or(0),
                b'a' | b'd' | b't' | b'o' => drop(keys.values.insert(*key, value.first().copied().unwrap_or(0) as u32)),
                _ => drop(keys.values.insert(*key, text.parse().unwrap_or(0))),
            }
        }
        keys
    }
    fn get(&self, key: u8) -> u32 {
        self.values.get(&key).copied().unwrap_or(0)
    }
    fn letter(&self, key: u8, default: u8) -> u8 {
        self.values.get(&key).map_or(default, |v| *v as u8)
    }
}

pub struct Pixels {
    pub w: usize,
    pub h: usize,
    /// 0xAARRGGBB, not premultiplied.
    pub data: Vec<u32>,
}

/// A command whose data has all arrived and been read.
pub struct Ready {
    keys: Keys,
    pixels: Result<Option<Pixels>, &'static str>,
    inline: Option<Inline>,
}

/// A length iTerm's way.
#[derive(Clone, Copy, Default)]
enum Length {
    #[default]
    Auto,
    Cells(f32),
    Pixels(f32),
    Percent(f32),
}

impl Length {
    fn parse(text: &str) -> Length {
        let number = |t: &str| t.parse::<f32>().ok().filter(|n| *n > 0.0 && *n < 1e5);
        let found = match (text.strip_suffix("px"), text.strip_suffix('%')) {
            (Some(n), _) => number(n).map(Length::Pixels),
            (_, Some(n)) => number(n).map(Length::Percent),
            _ => number(text).map(Length::Cells),
        };
        found.unwrap_or_default()
    }

    fn pixels(self, cell: f32, cells: usize) -> Option<f32> {
        let whole = cell * cells as f32;
        let px = match self {
            Length::Auto => return None,
            Length::Cells(n) => n * cell,
            Length::Pixels(n) => n,
            Length::Percent(n) => n / 100.0 * whole,
        };
        Some(px.clamp(1.0, cell * MAX_CELLS as f32))
    }
}

/// How an iTerm picture wants to be shown.
#[derive(Clone, Copy)]
struct Inline {
    w: Length,
    h: Length,
    keep_shape: bool,
}

impl Inline {
    /// The size of the picture and of the space it gets, in pixels.
    fn size(&self, w: f32, h: f32, cell: (f32, f32), grid: (usize, usize)) -> (f32, f32, f32, f32) {
        let most = cell.0 * grid.0 as f32;
        match (self.w.pixels(cell.0, grid.0), self.h.pixels(cell.1, grid.1)) {
            (None, None) => {
                let scale = (most / w).min(1.0);
                (w * scale, h * scale, w * scale, h * scale)
            }
            (Some(bw), None) => (bw, bw * h / w, bw, bw * h / w),
            (None, Some(bh)) => (bh * w / h, bh, bh * w / h, bh),
            (Some(bw), Some(bh)) if self.keep_shape => {
                let scale = (bw / w).min(bh / h);
                (w * scale, h * scale, bw, bh)
            }
            (Some(bw), Some(bh)) => (bw, bh, bw, bh),
        }
    }
}

fn decode(keys: &Keys, data: Vec<u8>) -> Result<Pixels, &'static str> {
    if keys.letter(b't', b'd') != b'd' {
        // Reading files would let anything printed on screen open files on this computer.
        return Err("EINVAL:only direct transfers are supported");
    }
    let data = match keys.get(b'o') as u8 {
        0 => data,
        b'z' => {
            let mut out = vec![];
            flate2::read::ZlibDecoder::new(&data[..])
                .take(MAX_DATA as u64)
                .read_to_end(&mut out)
                .map_err(|_| "EINVAL:bad compressed data")?;
            out
        }
        _ => return Err("EINVAL:unknown compression"),
    };
    let (w, h) = (keys.get(b's'), keys.get(b'v'));
    let each = match keys.values.get(&b'f').copied().unwrap_or(32) {
        100 => return decode_png(&data).ok_or("EBADPNG:bad or too large"),
        24 => 3,
        32 => 4,
        _ => return Err("EINVAL:unknown format"),
    };
    check_size(w, h).ok_or("EINVAL:bad size")?;
    let data = data.get(..w as usize * h as usize * each).ok_or("ENODATA:not enough data")?;
    let pixel = |p: &[u8]| {
        let a = p.get(3).map_or(255, |a| *a as u32);
        a << 24 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32
    };
    Ok(Pixels { w: w as usize, h: h as usize, data: data.chunks_exact(each).map(pixel).collect() })
}

fn check_size(w: u32, h: u32) -> Option<()> {
    (w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE && w as usize * h as usize <= MAX_PIXELS).then_some(())
}

/// Recognized by how they start.
fn decode_file(data: &[u8]) -> Option<Pixels> {
    if data.starts_with(&[0xff, 0xd8]) { decode_jpeg(data) } else { decode_png(data) }
}

fn decode_jpeg(data: &[u8]) -> Option<Pixels> {
    use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), options);
    decoder.decode_headers().ok()?;
    let (w, h) = decoder.dimensions()?;
    check_size(w as u32, h as u32)?;
    let rgb = decoder.decode().ok()?;
    let color = |p: &[u8]| 0xff000000 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32;
    let data: Vec<u32> = rgb.chunks_exact(3).map(color).collect();
    (data.len() == w * h).then_some(Pixels { w, h, data })
}

fn decode_png(data: &[u8]) -> Option<Pixels> {
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(data), png::Limits { bytes: MAX_DATA });
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let (w, h) = (reader.info().width, reader.info().height);
    check_size(w, h)?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let buf = &buf[..info.buffer_size()];
    let (w, h) = (w as usize, h as usize);
    let rgb = |r: u8, g: u8, b: u8, a: u8| (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32;
    let data: Vec<u32> = match info.color_type {
        png::ColorType::Rgba => buf.chunks_exact(4).map(|p| rgb(p[0], p[1], p[2], p[3])).collect(),
        png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).map(|p| rgb(p[0], p[0], p[0], p[1])).collect(),
        png::ColorType::Rgb => buf.chunks_exact(3).map(|p| rgb(p[0], p[1], p[2], 255)).collect(),
        _ => return None,
    };
    (data.len() == w * h).then_some(Pixels { w, h, data })
}

// ---- keeping them ----

struct Image {
    /// What the program calls it. 0 when it gave no name.
    id: u32,
    number: u32,
    pixels: Arc<Pixels>,
}

/// One showing of a picture. Sizes are in cells, so that a new font size scales it.
#[derive(Clone)]
pub struct Placement {
    image: u64,
    id: u32,
    z: i32,
    /// Placed by the program's own text, not by marks.
    text: bool,
    /// The grid column it was put in.
    pub left: usize,
    pub cols: u32,
    rows: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// The part of the picture shown: x, y, width, height.
    pub part: [usize; 4],
    pub pixels: Arc<Pixels>,
}

/// One cell of a placement.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tile {
    pub key: u32,
    pub row: u32,
    pub col: u32,
}

#[derive(Default)]
pub struct Store {
    images: HashMap<u64, Image>,
    next_image: u64,
    placements: HashMap<u32, Arc<Placement>>,
    last_key: u32,
    /// Goes up whenever what is on screen may look different.
    pub version: u64,
    /// Placed by the last command, and maybe kept bigger than it needs to be.
    fresh: Option<u32>,
    cell: CellSize,
}

#[derive(Default)]
pub struct Pictures {
    store: Mutex<Store>,
    /// A picture still arriving in pieces. Only the pty's thread uses it.
    arriving: Mutex<Option<(Keys, Vec<u8>, bool)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// If `cell` is a mark, the part of the placement it shows.
fn marked(cell: &Cell) -> Option<Tile> {
    if cell.c != MARK {
        return None;
    }
    let (Color::Spec(key), Some(Color::Spec(at))) = (cell.fg, cell.underline_color()) else { return None };
    let join = |c: Rgb| (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32;
    let (key, at) = (join(key), join(at));
    Some(Tile { key, row: at >> 12, col: at & 0xfff })
}

fn mark(t: Tile, bg: Color) -> Cell {
    let split = |n: u32| Color::Spec(Rgb { r: (n >> 16) as u8, g: (n >> 8) as u8, b: n as u8 });
    let mut cell = Cell { c: MARK, fg: split(t.key), bg, ..Cell::default() };
    cell.set_underline_color(Some(split(t.row << 12 | t.col)));
    cell
}

/// Puts marks in one line, without leaving half of a wide letter at either end.
fn put_marks<T>(term: &mut Term<T>, line: Line, left: usize, first: Tile, last_col: u32) {
    let cols = term.columns();
    let end = (left + (last_col - first.col) as usize).min(cols);
    let row = &mut term.grid_mut()[line];
    if left >= end {
        return;
    }
    if left > 0 && row[Column(left)].flags.contains(Flags::WIDE_CHAR_SPACER) {
        row[Column(left - 1)].clear_wide();
    }
    if row[Column(end - 1)].flags.contains(Flags::WIDE_CHAR) && end < cols {
        row[Column(end)].flags.remove(Flags::WIDE_CHAR_SPACER);
    }
    for (col, i) in (first.col..).zip(left..end) {
        let bg = row[Column(i)].bg;
        row[Column(i)] = mark(Tile { col, ..first }, bg);
    }
}

impl Store {
    pub fn get(&self, key: u32) -> Option<&Arc<Placement>> {
        self.placements.get(&key)
    }

    pub fn cell_tile(&self, cell: &Cell, col: usize) -> Option<Tile> {
        marked(cell).filter(|t| {
            // Lines that were wrapped by a narrower window would show pieces in the wrong place.
            self.placements.get(&t.key).is_some_and(|p| !p.text && p.left + t.col as usize == col)
        })
    }

    /// The placement a program's own text refers to.
    fn by_text(&self, id: u32, placement: u32) -> Option<u32> {
        let fits = |p: &Placement| {
            p.text && (placement == 0 || p.id == placement) && self.images.get(&p.image).is_some_and(|i| i.id == id)
        };
        self.placements.iter().filter(|(_, p)| fits(p)).map(|(k, _)| *k).max()
    }

    fn newest(&self, f: impl Fn(&Image) -> bool) -> Option<u64> {
        self.images.iter().filter(|(_, i)| f(i)).map(|(k, _)| *k).max()
    }

    fn find(&self, keys: &Keys) -> Option<u64> {
        let (id, number) = (keys.get(b'i'), keys.get(b'I'));
        match (id, number) {
            (0, 0) => None,
            (0, _) => self.newest(|i| i.number == number),
            _ => self.newest(|i| i.id == id),
        }
    }

    fn forget(&mut self, image: u64) {
        self.images.remove(&image);
        self.placements.retain(|_, p| p.image != image);
    }

    fn unused(&self, image: u64) -> bool {
        !self.placements.values().any(|p| p.image == image)
    }

    fn add(&mut self, id: u32, number: u32, pixels: Pixels) -> u64 {
        if id != 0 {
            if let Some(old) = self.newest(|i| i.id == id) {
                self.forget(old);
            }
        }
        let total = |s: &Store| s.images.values().map(|i| i.pixels.data.len()).sum::<usize>();
        let new = pixels.data.len();
        while !self.images.is_empty() && (total(self) + new > QUOTA || self.images.len() >= MAX_IMAGES) {
            // Pictures that are not shown anywhere go first, and then the oldest.
            let oldest = self.images.keys().copied().min_by_key(|k| (!self.unused(*k), *k));
            oldest.into_iter().for_each(|k| self.forget(k));
        }
        self.next_image += 1;
        self.images.insert(self.next_image, Image { id, number, pixels: Arc::new(pixels) });
        self.next_image
    }

    fn new_key(&mut self) -> u32 {
        if self.placements.len() >= MAX_PLACEMENTS {
            let oldest = self.placements.keys().copied().min_by_key(|k| k.wrapping_sub(self.last_key + 1) & 0xffffff);
            oldest.into_iter().for_each(|k| drop(self.placements.remove(&k)));
        }
        loop {
            self.last_key = (self.last_key + 1) & 0xffffff;
            if self.last_key != 0 && !self.placements.contains_key(&self.last_key) {
                return self.last_key;
            }
        }
    }

    fn place<T: EventListener>(
        &mut self, image: u64, keys: &Keys, inline: Option<Inline>, term: &mut Term<T>,
    ) -> Result<(), &'static str> {
        if keys.get(b'P') != 0 {
            return Err("EINVAL:relative placements are not supported");
        }
        let Some(Image { pixels, .. }) = self.images.get(&image) else { return Err("ENOENT:no such picture") };
        let pixels = pixels.clone();
        let (px, py) = ((keys.get(b'x') as usize).min(pixels.w), (keys.get(b'y') as usize).min(pixels.h));
        let side = |want: u32, room: usize| if want == 0 { room } else { (want as usize).min(room) };
        let (pw, ph) = (side(keys.get(b'w'), pixels.w - px), side(keys.get(b'h'), pixels.h - py));
        if pw == 0 || ph == 0 {
            return Err("EINVAL:nothing to show");
        }
        let (cw, ch) = (self.cell.w.max(1) as f32, self.cell.h.max(1) as f32);
        let text = keys.get(b'U') == 1;
        let offset = |v: u32, cell: f32| if text { 0.0 } else { (v as f32).min(cell - 1.0) / cell };
        let (mut x, mut y) = (offset(keys.get(b'X'), cw), offset(keys.get(b'Y'), ch));
        let (pw_f, ph_f) = (pw as f32, ph as f32);
        let (c, r) = (keys.get(b'c').min(MAX_CELLS), keys.get(b'r').min(MAX_CELLS));
        let (mut w, mut h) = match (c, r) {
            (0, 0) => (pw_f / cw, ph_f / ch),
            (c, 0) => (c as f32 - x, (c as f32 - x) * cw * ph_f / pw_f / ch),
            (0, r) => ((r as f32 - y) * ch * pw_f / ph_f / cw, r as f32 - y),
            (c, r) => (c as f32 - x, r as f32 - y),
        };
        // A hair less, so that rounding never adds a cell.
        let cells = |n: f32| ((n - 0.001).ceil() as u32).clamp(1, MAX_CELLS);
        let cols = if c > 0 { c } else { cells(x + w) };
        let rows = if r > 0 { r } else { cells(y + h) };
        if text {
            // Fitted inside the cells and centered, keeping its shape.
            let scale = (cols as f32 * cw / pw_f).min(rows as f32 * ch / ph_f);
            (w, h) = (pw_f * scale / cw, ph_f * scale / ch);
            (x, y) = ((cols as f32 - w) / 2.0, (rows as f32 - h) / 2.0);
        }
        let (mut cols, mut rows) = (cols, rows);
        if let Some(inline) = inline {
            let (sw, sh, bw, bh) = inline.size(pw_f, ph_f, (cw, ch), (term.columns(), term.screen_lines()));
            (w, h, cols, rows) = (sw / cw, sh / ch, cells(bw / cw), cells(bh / ch));
        }
        let id = keys.get(b'p');
        if id != 0 {
            self.placements.retain(|_, p| p.image != image || p.id != id);
        }
        if !text {
            self.drop_covered(term, cols, rows);
        }
        let key = self.new_key();
        let left = term.grid().cursor.point.column.0;
        let part = [px, py, pw, ph];
        let place = Placement { image, id, z: keys.z, text, left, cols, rows, x, y, w, h, part, pixels };
        self.placements.insert(key, Arc::new(place));
        self.fresh = Some(key);
        if !text {
            show(term, key, cols, rows, keys.get(b'C') == 1);
        }
        Ok(())
    }

    /// Frees a nameless picture about to be covered completely. Animations are often just that, over and over.
    fn drop_covered<T>(&mut self, term: &Term<T>, cols: u32, rows: u32) {
        let at = term.grid().cursor.point;
        let Some(t) = marked(&term.grid()[at]).filter(|t| (t.row, t.col) == (0, 0)) else { return };
        let Some(p) = self.get(t.key).filter(|p| p.cols <= cols && p.rows <= rows) else { return };
        let image = p.image;
        if self.nameless(image) {
            self.placements.remove(&t.key);
            if self.unused(image) {
                self.images.remove(&image);
            }
        }
    }

    fn nameless(&self, image: u64) -> bool {
        self.images.get(&image).is_some_and(|i| i.id == 0 && i.number == 0)
    }

    fn delete<T: EventListener>(&mut self, keys: &Keys, term: &Term<T>) {
        let what = keys.letter(b'd', b'a');
        let (x, y, z) = (keys.get(b'x') as usize, keys.get(b'y') as usize, keys.z);
        let (cols, lines) = (term.columns(), term.screen_lines());
        // The placements in some part of the screen.
        let within = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
            let mut found = vec![];
            for line in ys.start..ys.end.min(lines) {
                for col in xs.start..xs.end.min(cols) {
                    if let Some(t) = marked(&term.grid()[Line(line as i32)][Column(col)]) {
                        if found.last() != Some(&t.key) {
                            found.push(t.key);
                        }
                    }
                }
            }
            found
        };
        let one = |n: usize| n.saturating_sub(1)..n;
        let cursor = term.grid().cursor.point;
        let (cx, cy) = (cursor.column.0, cursor.line.0.max(0) as usize);
        let id = keys.get(b'p');
        let mut images: Vec<u64> = vec![];
        let doomed: Vec<u32> = match what.to_ascii_lowercase() {
            b'a' => within(0..cols, 0..lines),
            b'c' => within(cx..cx + 1, cy..cy + 1),
            b'p' => within(one(x), one(y)),
            b'q' => within(one(x), one(y)).into_iter().filter(|k| self.get(*k).is_some_and(|p| p.z == z)).collect(),
            b'x' => within(one(x), 0..lines),
            b'y' => within(0..cols, one(y)),
            b'z' => self.placements.iter().filter(|(_, p)| p.z == z).map(|(k, _)| *k).collect(),
            kind @ (b'i' | b'n' | b'r') => {
                let newest = self.newest(|i| keys.get(b'I') != 0 && i.number == keys.get(b'I'));
                let wanted = |key: u64, i: &Image| match kind {
                    b'i' => keys.get(b'i') != 0 && i.id == keys.get(b'i'),
                    b'n' => Some(key) == newest,
                    _ => i.id != 0 && (x as u32..=y as u32).contains(&i.id),
                };
                images = self.images.iter().filter(|(k, i)| wanted(**k, i)).map(|(k, _)| *k).collect();
                let id = if kind == b'r' { 0 } else { id };
                let fits = |p: &Placement| images.contains(&p.image) && (id == 0 || p.id == id);
                self.placements.iter().filter(|(_, p)| fits(p)).map(|(k, _)| *k).collect()
            }
            _ => return,
        };
        for key in doomed {
            if let Some(p) = self.placements.remove(&key) {
                images.push(p.image);
            }
        }
        for image in images {
            if (what.is_ascii_uppercase() || self.nameless(image)) && self.unused(image) {
                self.images.remove(&image);
            }
        }
    }
}

/// Writes a placement's marks at the cursor, scrolling to make room unless the cursor is to stay.
fn show<T: EventListener>(term: &mut Term<T>, key: u32, cols: u32, rows: u32, stay: bool) {
    let Point { line, column } = term.grid().cursor.point;
    let lines = term.screen_lines() as i32;
    for row in 0..rows {
        let line = if stay { line + row as i32 } else { term.grid().cursor.point.line };
        if line.0 >= lines {
            break;
        }
        put_marks(term, line, column.0, Tile { key, row, col: 0 }, cols);
        if !stay && row + 1 < rows {
            term.linefeed();
        }
    }
    if !stay {
        let at = column.0 + cols as usize;
        term.grid_mut().cursor.input_needs_wrap = false;
        if at < term.columns() {
            term.grid_mut().cursor.point.column = Column(at);
        } else {
            term.carriage_return();
            term.linefeed();
        }
    }
}

impl Pictures {
    pub fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    pub fn set_cell(&self, cell: CellSize) {
        self.store().cell = cell;
    }

    /// Takes one command. Gives it back, with its picture read, once all of it has arrived.
    pub fn receive(&self, command: &[u8]) -> Option<Ready> {
        let split = command.iter().position(|b| *b == b';').unwrap_or(command.len());
        let keys = Keys::parse(&command[..split]);
        let data = command.get(split + 1..).unwrap_or(&[]);
        let mut arriving = lock(&self.arriving);
        // A command that says what to do starts afresh, in case the last one was cut short.
        let continues = arriving.is_some() && matches!(keys.letter(b'a', 0), 0 | b'f');
        if !continues {
            *arriving = Some((keys.clone(), vec![], false));
        }
        let (first, all, bad) = arriving.as_mut()?;
        let quiet = first.get(b'q').max(keys.get(b'q'));
        first.values.insert(b'q', quiet);
        let keep = matches!(first.letter(b'a', b't'), b't' | b'T' | b'q');
        if keep && !*bad {
            *bad = all.len() + data.len() / 4 * 3 > MAX_DATA || BASE64.decode_vec(data, all).is_err();
            if *bad {
                *all = vec![];
            }
        }
        if keys.get(b'm') == 1 {
            return None;
        }
        let (keys, data, bad) = arriving.take()?;
        let pixels = match keep {
            _ if bad => Err("EINVAL:bad or too much data"),
            true => decode(&keys, data).map(Some),
            false => Ok(None),
        };
        Some(Ready { keys, pixels, inline: None })
    }

    /// Takes one of iTerm's pictures: what it says about itself, a colon, and the file's contents.
    pub fn receive_inline(&self, command: &[u8]) -> Option<Ready> {
        let split = command.iter().position(|b| *b == b':')?;
        let about = std::str::from_utf8(&command[..split]).ok()?;
        let get = |name: &str| about.split(';').filter_map(|p| p.split_once('=')).find(|p| p.0 == name).map(|p| p.1);
        // Without this it is a download, which Quill does not do.
        if get("inline") != Some("1") {
            return None;
        }
        let inline = Inline {
            w: Length::parse(get("width").unwrap_or("")),
            h: Length::parse(get("height").unwrap_or("")),
            keep_shape: get("preserveAspectRatio") != Some("0"),
        };
        let pixels = decode_file(&BASE64.decode(&command[split + 1..]).ok()?)?;
        Some(Ready { keys: Keys::parse(b"a=T,q=2"), pixels: Ok(Some(pixels)), inline: Some(inline) })
    }

    /// Does what the command asked. Returns what to answer the program, if anything.
    pub fn carry_out<T: EventListener>(&self, ready: Ready, term: &mut Term<T>) -> Option<String> {
        let Ready { mut keys, pixels, inline } = ready;
        let mut store = self.store();
        store.version += 1;
        let action = keys.letter(b'a', b't');
        let result = match (action, pixels) {
            (_, Err(e)) => Err(e),
            (b'q', _) => Ok(()),
            (b't' | b'T', Ok(Some(pixels))) if pixels.data.len() > QUOTA && (keys.get(b'i'), keys.get(b'I')) != (0, 0) => {
                Err("EFBIG:too large to keep")
            }
            (b't' | b'T', Ok(Some(pixels))) => {
                let (mut id, number) = (keys.get(b'i'), keys.get(b'I'));
                if id == 0 && number != 0 {
                    // Programs pick small numbers, so start high. Leaves room for text placements' 24 bits.
                    id = (0x800000..0xffffff).find(|n| !store.images.values().any(|i| i.id == *n)).unwrap_or(0);
                    keys.values.insert(b'i', id);
                }
                let image = store.add(id, number, pixels);
                if action == b'T' { store.place(image, &keys, inline, term) } else { Ok(()) }
            }
            (b'p', _) => match store.find(&keys) {
                Some(image) => {
                    let id = store.images[&image].id;
                    keys.values.insert(b'i', id);
                    store.place(image, &keys, None, term)
                }
                None => Err("ENOENT:no such picture"),
            },
            (b'd', _) => {
                store.delete(&keys, term);
                return None;
            }
            _ => Err("EINVAL:not supported"),
        };
        let quiet = keys.get(b'q');
        if (keys.get(b'i'), keys.get(b'I')) == (0, 0) || quiet >= 2 || (quiet == 1 && result.is_ok()) {
            return None;
        }
        let mut names = vec![];
        for key in [b'i', b'I', b'p'] {
            if keys.get(key) != 0 {
                names.push(format!("{}={}", key as char, keys.get(key)));
            }
        }
        Some(format!("\x1b_G{};{}\x1b\\", names.join(","), result.err().unwrap_or("OK")))
    }

    /// Whether there is anything a sweep could free.
    pub fn any(&self) -> bool {
        !self.store().placements.is_empty()
    }

    /// Forgets what is no longer on screen or in the history. Returns whether anything was.
    pub fn sweep<T>(&self, term: &Term<T>) -> bool {
        // The main screen cannot be seen from the alternate one, and may still hold pictures.
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let mut store = self.store();
        let shown = || store.placements.iter().filter(|(_, p)| !p.text);
        let mut missing: HashSet<u32> = shown().map(|(k, _)| *k).collect();
        let first = shown().map(|(_, p)| p.left).min().unwrap_or(0);
        let last = shown().map(|(_, p)| p.left + p.cols as usize).max().unwrap_or(0).min(term.columns());
        // Pictures are usually near the bottom, so most sweeps end early.
        for line in (term.topmost_line().0..term.screen_lines() as i32).rev() {
            if missing.is_empty() {
                return false;
            }
            let row = &term.grid()[Line(line)];
            for col in first..last {
                if row[Column(col)].c == MARK {
                    if let Some(t) = marked(&row[Column(col)]) {
                        missing.remove(&t.key);
                    }
                }
            }
        }
        store.version += 1;
        for key in &missing {
            if let Some(p) = store.placements.remove(key) {
                // Programs may show named pictures again, so those stay until there is no room.
                if store.nameless(p.image) && store.unused(p.image) {
                    store.images.remove(&p.image);
                }
            }
        }
        !missing.is_empty()
    }

    /// A nameless picture can only ever be shown once, so there is no need for much more detail than that
    /// takes. Twice the size leaves room for a bigger font. Slow, so the terminal should not be locked.
    pub fn shrink(&self) {
        let mut store = self.store();
        let Some(key) = store.fresh.take() else { return };
        let Some(p) = store.get(key).filter(|p| store.nameless(p.image)).cloned() else { return };
        let (_, _, w, h) = p.area(store.cell);
        drop(store);
        let (w, h) = (w * 2, h * 2);
        let [_, _, pw, ph] = p.part;
        if w > pw || h > ph || w * h * 4 > p.pixels.data.len() * 3 {
            return;
        }
        let plain = |c: u32| {
            let a = c >> 24;
            let f = |s: u32| ((c >> s & 255) * 255).checked_div(a).unwrap_or(0).min(255) << s;
            a << 24 | f(16) | f(8) | f(0)
        };
        let data = (0..w * h).map(|i| plain(p.sample(i % w, i / w, w, h))).collect();
        let pixels = Arc::new(Pixels { w, h, data });
        let small = Placement { part: [0, 0, w, h], pixels: pixels.clone(), ..Placement::clone(&p) };
        let mut store = self.store();
        if store.get(key).is_some_and(|now| Arc::ptr_eq(now, &p)) {
            store.version += 1;
            store.placements.insert(key, Arc::new(small));
            if let Some(image) = store.images.get_mut(&p.image) {
                image.pixels = pixels;
            }
        }
    }

    /// Resizes the terminal. Pictures are cut off at its edge instead of wrapping, and grow back with it.
    pub fn resize<T: EventListener, D: Dimensions>(&self, term: &mut Term<T>, size: D) {
        let mut store = self.store();
        store.version += 1;
        let (old, new) = (term.columns(), size.columns());
        // The alternate screen never wraps.
        let care = !store.placements.is_empty() && old != new && !term.mode().contains(TermMode::ALT_SCREEN);
        if care && new < old {
            for line in term.topmost_line().0..term.screen_lines() as i32 {
                for col in new..old {
                    if term.grid()[Line(line)][Column(col)].c == MARK {
                        term.grid_mut()[Line(line)][Column(col)] = Cell::default();
                    }
                }
            }
        }
        term.resize(size);
        if care && new > old {
            for line in term.topmost_line().0..term.screen_lines() as i32 {
                let row = &term.grid()[Line(line)];
                let Some(t) = marked(&row[Column(old - 1)]) else { continue };
                let Some(p) = store.get(t.key) else { continue };
                let room = (old..new).take_while(|c| row[Column(*c)].is_empty()).count() as u32;
                let last = (t.col + 1 + room).min(p.cols);
                if last > t.col + 1 {
                    put_marks(term, Line(line), old, Tile { col: t.col + 1, ..t }, last);
                }
            }
        }
    }
}

// ---- pictures as text ----

/// Reads `PLACEHOLDER` cells along a row. Each may leave out what follows from the one on its left.
#[derive(Default)]
pub struct Reader {
    last: Option<(Color, Option<Color>, u32, u32, u32)>,
    found: HashMap<(u32, u32), Option<u32>>,
}

impl Reader {
    pub fn new_row(&mut self) {
        self.last = None;
    }

    pub fn read(&mut self, cell: &Cell, store: &Store) -> Option<Tile> {
        let number = |c: Color| match c {
            Color::Spec(c) => (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32,
            Color::Indexed(i) => i as u32,
            Color::Named(n) if (n as u32) < 16 => n as u32,
            Color::Named(_) => 0,
        };
        let line = cell.underline_color();
        let marks = cell.zerowidth().unwrap_or(&[]);
        let given = |i: usize| marks.get(i).and_then(|c| DIACRITICS.binary_search(&(*c as u32)).ok()).map(|n| n as u32);
        let left = self.last.filter(|l| l.0 == cell.fg && l.1 == line);
        let row = given(0).or(left.map(|l| l.2)).unwrap_or(0);
        let left = left.filter(|l| l.2 == row);
        let col = given(1).or(left.map(|l| l.3 + 1)).unwrap_or(0);
        let left = left.filter(|l| l.3 + 1 == col);
        let high = given(2).or(left.map(|l| l.4)).unwrap_or(0);
        self.last = Some((cell.fg, line, row, col, high));
        let name = ((high & 255) << 24 | number(cell.fg), line.map_or(0, number));
        let key = (*self.found.entry(name).or_insert_with(|| store.by_text(name.0, name.1)))?;
        let p = store.get(key)?;
        (col < p.cols && row < p.rows).then_some(Tile { key, row, col })
    }
}

/// Copied text has spaces where pictures were.
pub fn strip(text: String) -> String {
    if !text.contains([MARK, PLACEHOLDER]) {
        return text;
    }
    let mut out = String::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let mut clean = String::new();
        let mut after = false;
        for c in line.chars() {
            match c {
                MARK | PLACEHOLDER => {
                    clean.push(' ');
                    after = c == PLACEHOLDER;
                }
                c if after && DIACRITICS.binary_search(&(c as u32)).is_ok() => {}
                c => {
                    clean.push(c);
                    after = false;
                }
            }
        }
        out.push_str(if clean == line { &clean } else { clean.trim_end() });
    }
    out
}

/// The combining marks that stand for 0, 1, 2 and so on, as the protocol lists them.
#[rustfmt::skip]
const DIACRITICS: [u32; 297] = [
    0x0305, 0x030d, 0x030e, 0x0310, 0x0312, 0x033d, 0x033e, 0x033f, 0x0346, 0x034a, 0x034b, 0x034c, 0x0350, 0x0351,
    0x0352, 0x0357, 0x035b, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369, 0x036a, 0x036b, 0x036c, 0x036d,
    0x036e, 0x036f, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592, 0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599,
    0x059c, 0x059d, 0x059e, 0x059f, 0x05a0, 0x05a1, 0x05a8, 0x05a9, 0x05ab, 0x05ac, 0x05af, 0x05c4, 0x0610, 0x0611,
    0x0612, 0x0613, 0x0614, 0x0615, 0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065a, 0x065b, 0x065d, 0x065e, 0x06d6,
    0x06d7, 0x06d8, 0x06d9, 0x06da, 0x06db, 0x06dc, 0x06df, 0x06e0, 0x06e1, 0x06e2, 0x06e4, 0x06e7, 0x06e8, 0x06eb,
    0x06ec, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073a, 0x073d, 0x073f, 0x0740, 0x0741, 0x0743, 0x0745, 0x0747,
    0x0749, 0x074a, 0x07eb, 0x07ec, 0x07ed, 0x07ee, 0x07ef, 0x07f0, 0x07f1, 0x07f3, 0x0816, 0x0817, 0x0818, 0x0819,
    0x081b, 0x081c, 0x081d, 0x081e, 0x081f, 0x0820, 0x0821, 0x0822, 0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082a,
    0x082b, 0x082c, 0x082d, 0x0951, 0x0953, 0x0954, 0x0f82, 0x0f83, 0x0f86, 0x0f87, 0x135d, 0x135e, 0x135f, 0x17dd,
    0x193a, 0x1a17, 0x1a75, 0x1a76, 0x1a77, 0x1a78, 0x1a79, 0x1a7a, 0x1a7b, 0x1a7c, 0x1b6b, 0x1b6d, 0x1b6e, 0x1b6f,
    0x1b70, 0x1b71, 0x1b72, 0x1b73, 0x1cd0, 0x1cd1, 0x1cd2, 0x1cda, 0x1cdb, 0x1ce0, 0x1dc0, 0x1dc1, 0x1dc3, 0x1dc4,
    0x1dc5, 0x1dc6, 0x1dc7, 0x1dc8, 0x1dc9, 0x1dcb, 0x1dcc, 0x1dd1, 0x1dd2, 0x1dd3, 0x1dd4, 0x1dd5, 0x1dd6, 0x1dd7,
    0x1dd8, 0x1dd9, 0x1dda, 0x1ddb, 0x1ddc, 0x1ddd, 0x1dde, 0x1ddf, 0x1de0, 0x1de1, 0x1de2, 0x1de3, 0x1de4, 0x1de5,
    0x1de6, 0x1dfe, 0x20d0, 0x20d1, 0x20d4, 0x20d5, 0x20d6, 0x20d7, 0x20db, 0x20dc, 0x20e1, 0x20e7, 0x20e9, 0x20f0,
    0x2cef, 0x2cf0, 0x2cf1, 0x2de0, 0x2de1, 0x2de2, 0x2de3, 0x2de4, 0x2de5, 0x2de6, 0x2de7, 0x2de8, 0x2de9, 0x2dea,
    0x2deb, 0x2dec, 0x2ded, 0x2dee, 0x2def, 0x2df0, 0x2df1, 0x2df2, 0x2df3, 0x2df4, 0x2df5, 0x2df6, 0x2df7, 0x2df8,
    0x2df9, 0x2dfa, 0x2dfb, 0x2dfc, 0x2dfd, 0x2dfe, 0x2dff, 0xa66f, 0xa67c, 0xa67d, 0xa6f0, 0xa6f1, 0xa8e0, 0xa8e1,
    0xa8e2, 0xa8e3, 0xa8e4, 0xa8e5, 0xa8e6, 0xa8e7, 0xa8e8, 0xa8e9, 0xa8ea, 0xa8eb, 0xa8ec, 0xa8ed, 0xa8ee, 0xa8ef,
    0xa8f0, 0xa8f1, 0xaab0, 0xaab2, 0xaab3, 0xaab7, 0xaab8, 0xaabe, 0xaabf, 0xaac1, 0xfe20, 0xfe21, 0xfe22, 0xfe23,
    0xfe24, 0xfe25, 0xfe26, 0x10a0f, 0x10a38, 0x1d185, 0x1d186, 0x1d187, 0x1d188, 0x1d189, 0x1d1aa, 0x1d1ab, 0x1d1ac, 0x1d1ad,
    0x1d242, 0x1d243, 0x1d244,
];

// ---- drawing them ----

/// A placement at the size it is drawn. Premultiplied.
pub struct Scaled {
    pub data: Vec<u32>,
}

impl Placement {
    /// Where it goes, in pixels from its top left cell.
    pub fn area(&self, cell: CellSize) -> (i32, i32, usize, usize) {
        let px = |v: f32, n: usize| (v * n as f32).round();
        let size = |v: f32, n: usize| (px(v, n) as usize).max(1);
        (px(self.x, cell.w) as i32, px(self.y, cell.h) as i32, size(self.w, cell.w), size(self.h, cell.h))
    }

    /// The color of one pixel of the picture when drawn `w` by `h`, premultiplied.
    pub fn sample(&self, x: usize, y: usize, w: usize, h: usize) -> u32 {
        let [px, py, pw, ph] = self.part;
        let at = |x: usize, y: usize| self.pixels.data[(py + y) * self.pixels.w + px + x];
        let (x0, y0) = (x * pw / w, y * ph / h);
        let (x1, y1) = (((x + 1) * pw).div_ceil(w).min(pw), ((y + 1) * ph).div_ceil(h).min(ph));
        let mut sum = [0u64; 4];
        let mut add = |p: u32, n: u64| {
            let a = (p >> 24) as u64 * n;
            sum[0] += a;
            for (i, shift) in [16, 8, 0].into_iter().enumerate() {
                sum[i + 1] += (p >> shift & 255) as u64 * a;
            }
        };
        let total = if pw < w || ph < h {
            // Enlarging: blend the four nearest.
            let near = |i: usize, from: usize, to: usize| {
                let v = ((i * 2 + 1) * from * 128 / to).saturating_sub(128);
                ((v >> 8).min(from - 1), ((v >> 8) + 1).min(from - 1), (v & 255) as u64)
            };
            let ((ax, bx, fx), (ay, by, fy)) = (near(x, pw, w), near(y, ph, h));
            add(at(ax, ay), (256 - fx) * (256 - fy));
            add(at(bx, ay), fx * (256 - fy));
            add(at(ax, by), (256 - fx) * fy);
            add(at(bx, by), fx * fy);
            65536
        } else {
            for y in y0..y1 {
                for x in x0..x1 {
                    add(at(x, y), 1);
                }
            }
            ((x1 - x0) * (y1 - y0)) as u64
        };
        let c = |i: usize| (sum[i] / (total * 255)) as u32;
        ((sum[0] / total) as u32) << 24 | c(1) << 16 | c(2) << 8 | c(3)
    }

    pub fn scale(&self, cell: CellSize) -> Scaled {
        let (_, _, w, h) = self.area(cell);
        let data = (0..w * h).map(|i| self.sample(i % w, i / w, w, h)).collect();
        Scaled { data }
    }
}

/// Draws a premultiplied color over another.
#[inline]
pub fn over(under: u32, p: u32) -> u32 {
    let keep = 256 - ((p >> 24) + (p >> 31));
    let rb = ((under & 0xff00ff) * keep >> 8) & 0xff00ff;
    let g = ((under & 0x00ff00) * keep >> 8) & 0x00ff00;
    let sum = |a: u32, b: u32, s: u32| ((a >> s & 255) + (b >> s & 255)).min(255) << s;
    sum(rb, p, 16) | sum(g, p, 8) | sum(rb, p, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::sync::FairMutex;
    use alacritty_terminal::term::{test::TermSize, Config};
    use alacritty_terminal::vte::ansi::Processor;

    /// A 20 by 5 terminal with cells of 10 by 20 pixels.
    struct Bench {
        term: FairMutex<Term<VoidListener>>,
        parser: Processor,
        splitter: Splitter,
        pictures: Pictures,
    }

    impl Bench {
        fn new() -> Bench {
            let term = FairMutex::new(Term::new(Config::default(), &TermSize::new(20, 5), VoidListener));
            let pictures = Pictures::default();
            pictures.set_cell(CellSize { w: 10, h: 20 });
            Bench { term, parser: Processor::new(), splitter: Splitter::default(), pictures }
        }
        fn feed(&mut self, bytes: &[u8]) {
            crate::pty::feed(bytes, &mut self.splitter, &mut self.parser, &self.term, &self.pictures, &VoidListener);
        }
        /// A command with this much data, and the answer to it.
        fn ask(&self, keys: &str, data: &[u8]) -> Option<String> {
            let command = format!("{keys};{}", BASE64.encode(data));
            let ready = self.pictures.receive(command.as_bytes())?;
            self.pictures.carry_out(ready, &mut self.term.lock())
        }
        /// Shows a picture this big.
        fn show(&self, keys: &str, w: usize, h: usize) -> Option<String> {
            self.ask(&format!("a=T,f=24,s={w},v={h},{keys}"), &vec![200; w * h * 3])
        }
        fn tile(&self, line: i32, col: usize) -> Option<(u32, u32)> {
            let term = self.term.lock();
            let tile = self.pictures.store().cell_tile(&term.grid()[Line(line)][Column(col)], col);
            tile.map(|t| (t.row, t.col))
        }
        fn cursor(&self) -> (i32, usize) {
            let p = self.term.lock().grid().cursor.point;
            (p.line.0, p.column.0)
        }
        fn resize(&self, cols: usize) {
            self.pictures.resize(&mut *self.term.lock(), TermSize::new(cols, 5));
        }
        fn count(&self) -> (usize, usize) {
            let s = self.pictures.store();
            (s.images.len(), s.placements.len())
        }
    }

    fn png(w: u32, h: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(color);
        e.set_depth(depth);
        e.set_palette(vec![255, 0, 0, 0, 255, 0]);
        e.write_header().unwrap().write_image_data(data).unwrap();
        out
    }

    #[test]
    fn commands_are_found_however_the_output_is_cut_up() {
        let all = b"a\x1b[1mb\x1b_Ga=q;AAAA\x1b\\c\x1b_other\x1b\\\x1b]0;t\x07\x1b]1337;Fi\x07\x1b_Gx\x1b\\\x1b]1337;File=a:b\x07\x1b]1337;File=c\x1b\\\x1b_Gcut\x18d\x1b_Gcut\x1b[2mz";
        let run = |size: usize| {
            let (mut text, mut commands) = (vec![], vec![]);
            let mut s = Splitter::default();
            for piece in all.chunks(size) {
                s.split(piece, |b, part| if part != Part::Text { commands.push(b.to_vec()) } else { text.extend_from_slice(b) });
            }
            (text, commands)
        };
        let whole = run(all.len());
        assert_eq!(whole.1, [b"a=q;AAAA".to_vec(), b"x".to_vec(), b"a:b".to_vec(), b"c".to_vec()]);
        assert_eq!(whole.0, b"a\x1b[1mbc\x1b_other\x1b\\\x1b]0;t\x07\x1b]1337;Fi\x07d\x1b[2mz");
        for size in 1..all.len() {
            assert!(run(size) == whole, "pieces of {size}");
        }
        let mut found = vec![];
        Splitter::default().split(b"\x1b\x1b_Gx\x1b\\", |b, part| found.extend((part == Part::Kitty).then(|| b.to_vec())));
        assert_eq!(found, [b"x"], "an escape before it makes no difference");
    }

    #[test]
    fn a_picture_covers_its_cells_and_moves_the_cursor_past_them() {
        let mut b = Bench::new();
        b.feed(b"hi");
        assert_eq!(b.show("i=1", 25, 41).as_deref(), Some("\x1b_Gi=1;OK\x1b\\"));
        assert_eq!(b.cursor(), (2, 5));
        assert_eq!((b.tile(0, 1), b.tile(0, 2), b.tile(2, 4), b.tile(2, 5)), (None, Some((0, 0)), Some((2, 2)), None));
        let b = Bench::new();
        b.show("C=1", 30, 400);
        assert_eq!(b.cursor(), (0, 0));
        assert_eq!(b.tile(4, 2), Some((4, 2)));
        let b = Bench::new();
        b.show("", 200, 20);
        assert_eq!(b.cursor(), (1, 0), "a full row goes to the next line");
    }

    #[test]
    fn pictures_scroll_into_history_and_text_covers_them() {
        let mut b = Bench::new();
        b.show("", 20, 60);
        b.feed(b"\r\n\n\n\n");
        assert_eq!(b.tile(-1, 1), Some((1, 1)));
        assert_eq!(b.tile(0, 1), Some((2, 1)));
        b.feed(b"\x1b[Hx");
        assert_eq!((b.tile(0, 0), b.tile(0, 1)), (None, Some((2, 1))));
        b.feed(b"\x1b[2J\x1b[?1049h");
        assert_eq!(b.tile(0, 1), None);
    }

    #[test]
    fn a_tall_picture_scrolls_to_make_room() {
        let b = Bench::new();
        b.show("", 10, 160);
        assert_eq!((b.tile(4, 0), b.tile(0, 0), b.tile(-3, 0)), (Some((7, 0)), Some((3, 0)), Some((0, 0))));
    }

    #[test]
    fn sizes_can_be_asked_for() {
        for (keys, cols, rows) in [("c=4,r=2", 4, 2), ("c=4", 4, 2), ("r=3", 6, 3), ("X=5", 3, 1), ("x=10,w=5,h=1", 1, 1)] {
            let b = Bench::new();
            b.show(keys, 20, 20);
            let s = b.pictures.store();
            let p = s.placements.values().next().unwrap();
            assert_eq!((p.cols, p.rows), (cols, rows), "{keys}");
        }
    }

    #[test]
    fn pictures_in_pieces() {
        let b = Bench::new();
        assert!(b.ask("a=T,f=24,s=2,v=2,i=7,m=1", &[1; 6]).is_none());
        assert!(b.ask("m=1", &[2; 3]).is_none());
        assert_eq!(b.ask("m=0", &[3; 3]).as_deref(), Some("\x1b_Gi=7;OK\x1b\\"));
        let px = b.pictures.store().images.values().next().unwrap().pixels.data.clone();
        assert_eq!(px, [0xff010101, 0xff010101, 0xff020202, 0xff030303]);
        // One that is cut short does not ruin the next.
        b.ask("a=T,f=24,s=2,v=2,i=8,m=1", &[1; 6]);
        assert_eq!(b.show("i=9", 1, 1).as_deref(), Some("\x1b_Gi=9;OK\x1b\\"));
    }

    #[test]
    fn pieces_the_way_chafa_sends_them() {
        // No data with the first or last command, and padding and stray bits ("P=" for "M=") in between.
        let mut b = Bench::new();
        b.feed(b"\x1b_Ga=T,f=24,s=1,v=2,c=1,r=1,m=1\x1b\\\x1b_Gm=1;AQIDBP==\x1b\\\x1b_Gm=1;BQP=\x1b\\\x1b_Gm=0\x1b\\");
        let s = b.pictures.store();
        assert_eq!(s.images.values().next().unwrap().pixels.data, [0xff010203, 0xff040503]);
    }

    #[test]
    fn animations_made_of_pictures_do_not_pile_up() {
        let mut b = Bench::new();
        for _ in 0..50 {
            b.feed(b"\x1b[H");
            b.show("", 40, 40);
        }
        assert_eq!(b.count(), (1, 1));
        b.feed(b"\x1b[H");
        b.show("", 10, 20);
        assert_eq!((b.count(), b.tile(1, 1)), ((2, 2), Some((1, 1))), "one that still shows is kept");
    }

    #[test]
    fn inline_pictures() {
        let file = png(40, 40, png::ColorType::Grayscale, png::BitDepth::Eight, &[9; 1600]);
        for (about, cols, rows, w, h) in [
            ("inline=1", 4, 2, 4.0, 2.0),
            ("inline=1;width=8", 8, 4, 8.0, 4.0),
            ("inline=1;height=1", 2, 1, 2.0, 1.0),
            ("inline=1;width=20px;height=auto", 2, 1, 2.0, 1.0),
            ("inline=1;width=50%", 10, 5, 10.0, 5.0),
            ("inline=1;width=8;height=2", 8, 2, 4.0, 2.0),
            ("inline=1;width=8;height=2;preserveAspectRatio=0", 8, 2, 8.0, 2.0),
            ("name=eA==;size=9;inline=1;width=-3;height=nan", 4, 2, 4.0, 2.0),
        ] {
            let mut b = Bench::new();
            b.feed(format!("\x1b]1337;File={about}:{}\x07", BASE64.encode(&file)).as_bytes());
            let s = b.pictures.store();
            let p = s.placements.values().next().unwrap();
            assert_eq!((p.cols, p.rows, p.w, p.h), (cols, rows, w, h), "{about}");
            drop(s);
            assert_eq!(b.cursor(), (rows as i32 - 1, cols as usize), "{about}");
        }
        for text in ["", ":", "inline=1", "inline=1:", "inline=1:!!", "inline=1:AAAA", "inline=0:AAAA"] {
            assert!(Bench::new().pictures.receive_inline(text.as_bytes()).is_none());
        }
        let download = format!("name=eA==:{}", BASE64.encode(&file));
        assert!(Bench::new().pictures.receive_inline(download.as_bytes()).is_none());
    }

    #[test]
    fn a_picture_wider_than_the_window_is_shrunk() {
        let mut b = Bench::new();
        let file = png(400, 40, png::ColorType::Grayscale, png::BitDepth::Eight, &[9; 16000]);
        b.feed(format!("\x1b]1337;File=inline=1:{}\x1b\\", BASE64.encode(&file)).as_bytes());
        assert_eq!(b.tile(0, 19), Some((0, 19)));
        assert_eq!(b.cursor(), (1, 0));
    }

    #[test]
    fn jpegs() {
        let file = BASE64.decode(include_str!("../assets/test.jpg.txt").trim()).unwrap();
        let p = decode_file(&file).unwrap();
        assert_eq!((p.w, p.h), (16, 8));
        let (r, g, b) = (p.data[0] >> 16 & 255, p.data[0] >> 8 & 255, p.data[0] & 255);
        assert!(r > 180 && g < 60 && b < 60, "{r} {g} {b}");
        // Damaged ones may be refused or look wrong, but nothing worse.
        for n in 0..file.len() {
            let _ = decode_file(&file[..n]);
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = file.clone();
                bad[n] ^= flip;
                let _ = decode_file(&bad);
            }
        }
    }

    #[test]
    fn answers() {
        let b = Bench::new();
        assert_eq!(b.ask("a=q,i=31,s=1,v=1,f=24", &[0; 3]).as_deref(), Some("\x1b_Gi=31;OK\x1b\\"));
        assert_eq!(b.count(), (0, 0), "asking keeps nothing");
        assert!(b.show("", 1, 1).is_none(), "no name, no answer");
        assert!(b.show("i=1,q=1", 1, 1).is_none());
        assert!(b.ask("a=p,i=99", b"").unwrap().contains("ENOENT"));
        assert!(b.ask("a=p,i=99,q=1", b"").is_some());
        assert!(b.ask("a=p,i=99,q=2", b"").is_none());
        assert!(b.ask("a=f,i=1", b"").unwrap().contains("EINVAL"));
        assert!(b.show("I=5,p=3", 1, 1).unwrap().contains("I=5,p=3;OK"));
        assert_eq!(b.ask("a=p,I=5", b"").unwrap(), "\x1b_Gi=8388608,I=5;OK\x1b\\");
    }

    #[test]
    fn files_are_never_opened() {
        let b = Bench::new();
        for t in ["f", "t", "s"] {
            assert!(b.ask(&format!("a=T,i=1,f=100,t={t}"), b"/etc/passwd").unwrap().contains("EINVAL"));
        }
        assert_eq!(b.count(), (0, 0));
    }

    #[test]
    fn formats() {
        use png::{BitDepth, ColorType};
        let first = |keys: &str, data: &[u8]| decode(&Keys::parse(keys.as_bytes()), data.to_vec()).map(|p| p.data[0]);
        assert_eq!(first("f=32,s=1,v=1", &[1, 2, 3, 4]), Ok(0x04010203));
        let e = BitDepth::Eight;
        assert_eq!(first("f=100", &png(1, 1, ColorType::Rgb, e, &[1, 2, 3])), Ok(0xff010203));
        assert_eq!(first("f=100", &png(1, 1, ColorType::Rgba, e, &[1, 2, 3, 4])), Ok(0x04010203));
        assert_eq!(first("f=100", &png(1, 1, ColorType::Grayscale, e, &[9])), Ok(0xff090909));
        assert_eq!(first("f=100", &png(1, 1, ColorType::Grayscale, BitDepth::One, &[0x80])), Ok(0xffffffff));
        assert_eq!(first("f=100", &png(1, 1, ColorType::Indexed, BitDepth::One, &[0x80])), Ok(0xff00ff00));
        assert_eq!(first("f=100", &png(1, 1, ColorType::Rgb, BitDepth::Sixteen, &[1, 0, 2, 0, 3, 0])), Ok(0xff010203));
        let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
        std::io::Write::write_all(&mut z, &[5, 6, 7]).unwrap();
        assert_eq!(first("f=24,s=1,v=1,o=z", &z.finish().unwrap()), Ok(0xff050607));
    }

    #[test]
    fn bad_and_huge_pictures_are_refused() {
        let bad = |keys: &str, data: &[u8]| assert!(decode(&Keys::parse(keys.as_bytes()), data.to_vec()).is_err(), "{keys}");
        bad("f=24,s=2,v=2", &[0; 11]);
        bad("f=24,s=0,v=2", &[0; 11]);
        bad("f=24,s=4294967295,v=4294967295", &[0; 11]);
        bad("f=24,s=10000,v=10000", &[0; 11]);
        bad("f=7,s=1,v=1", &[0; 11]);
        bad("f=100", b"not a png");
        bad("f=24,s=1,v=1,o=z", b"not compressed");
        // A PNG whose header claims to be enormous.
        let mut big = png(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3]);
        big[16..24].copy_from_slice(&[0, 0, 0x27, 0x10, 0, 0, 0x27, 0x10]);
        let mut crc = flate2::Crc::new();
        crc.update(&big[12..29]);
        big[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        bad("f=100", &big);
        let whole = png(50, 50, png::ColorType::Rgb, png::BitDepth::Eight, &[7; 7500]);
        for n in 0..whole.len() {
            let _ = decode_png(&whole[..n]);
        }
        let b = Bench::new();
        let ready = b.pictures.receive(b"a=T,f=24,s=1,v=1,i=1;!!!!").unwrap();
        assert!(b.pictures.carry_out(ready, &mut b.term.lock()).unwrap().contains("EINVAL"));
    }

    #[test]
    fn memory_is_limited() {
        let b = Bench::new();
        for i in 1..60 {
            b.ask(&format!("a=t,f=24,s=1000,v=1000,i={i}"), &vec![0; 3_000_000]);
        }
        let s = b.pictures.store();
        assert!(s.images.values().map(|i| i.pixels.data.len()).sum::<usize>() <= QUOTA);
        assert!(s.images.values().any(|i| i.id == 59) && !s.images.values().any(|i| i.id == 1));
        drop(s);
        for _ in 0..MAX_PLACEMENTS + 50 {
            b.ask("a=p,i=59,c=1,r=1,C=1", b"");
        }
        assert!(b.count().1 <= MAX_PLACEMENTS);
        assert_eq!(b.tile(0, 0), Some((0, 0)), "the newest is kept");
    }

    #[test]
    fn pictures_that_are_gone_are_freed() {
        let sweep = |b: &Bench| b.pictures.sweep(&b.term.lock());
        let mut b = Bench::new();
        b.show("", 20, 40);
        assert!(!sweep(&b));
        b.feed(b"\r\n\n\n\n\n\n\n\n");
        assert!(!sweep(&b), "still in the history");
        b.feed(b"\x1b[?1049h\x1b[2J");
        assert!(!sweep(&b), "still on the main screen");
        assert_eq!(b.count(), (1, 1));
        b.feed(b"\x1b[?1049l\x1b[2J\x1b[3J");
        assert!(sweep(&b));
        assert_eq!(b.count(), (0, 0));
        b.show("i=4", 20, 20);
        b.show("U=1,i=5", 20, 20);
        b.feed(b"\x1b[H\x1b[0J");
        assert!(sweep(&b));
        assert_eq!(b.count(), (2, 1), "named pictures and ones placed as text are kept");
        // One that is only partly covered stays.
        let mut b = Bench::new();
        b.show("", 30, 60);
        b.feed(b"\x1b[Hxxx\x1b[2;1Hxxx\x1b[3;2Hxx");
        assert!(!sweep(&b));
        b.feed(b"\x1b[3;1Hx");
        assert!(sweep(&b));
    }

    #[test]
    fn nameless_pictures_are_kept_no_bigger_than_needed() {
        let size = |b: &Bench| b.pictures.store().images.values().next().unwrap().pixels.data.len();
        let mut b = Bench::new();
        let half = BASE64.encode([255, 0, 0, 128].repeat(400 * 400));
        b.feed(format!("\x1b_Ga=T,f=32,s=400,v=400,c=4,r=2;{half}\x1b\\").as_bytes());
        assert_eq!(size(&b), 80 * 80, "twice what is shown");
        let s = b.pictures.store();
        let p = s.placements.values().next().unwrap();
        assert!(Arc::ptr_eq(&p.pixels, &s.images.values().next().unwrap().pixels));
        assert_eq!((p.pixels.data[0], p.sample(5, 5, 40, 40)), (0x80ff0000, 0x80800000));
        drop(s);
        let mut b = Bench::new();
        b.feed(format!("\x1b_Ga=T,f=32,s=400,v=400,c=4,r=2,i=3;{half}\x1b\\").as_bytes());
        assert_eq!(size(&b), 400 * 400, "a named one may be shown again at another size");
        let mut b = Bench::new();
        b.feed(format!("\x1b_Ga=T,f=32,s=40,v=40;{}\x1b\\", BASE64.encode([9; 6400])).as_bytes());
        assert_eq!(size(&b), 1600);
    }

    #[test]
    fn deleting() {
        for (keys, left) in [
            ("a=d", (2, 0)), ("a=d,d=A", (0, 0)), ("a=d,d=i,i=1", (2, 1)), ("a=d,d=I,i=1", (1, 1)), ("a=d,d=i,i=1,p=9", (2, 2)),
            ("a=d,d=p,x=1,y=1", (2, 1)), ("a=d,d=P,x=20,y=5", (2, 2)), ("a=d,d=X,x=1", (0, 0)), ("a=d,d=Y,y=3", (1, 1)),
            ("a=d,d=z,z=-4", (2, 1)), ("a=d,d=R,x=2,y=9", (1, 1)), ("a=d,d=c", (2, 2)), ("a=d,d=?", (2, 2)),
        ] {
            let mut b = Bench::new();
            b.show("i=1,z=-4", 20, 20);
            b.feed(b"\x1b[3;1H");
            b.show("i=2", 20, 20);
            b.ask(keys, b"");
            assert_eq!(b.count(), left, "{keys}");
        }
    }

    #[test]
    fn showing_again_replaces() {
        let mut b = Bench::new();
        b.show("i=1,p=1", 20, 20);
        b.feed(b"\x1b[3;1H");
        b.ask("a=p,i=1,p=1", b"");
        assert_eq!((b.tile(0, 0), b.tile(2, 0)), (None, Some((0, 0))));
        b.show("i=1", 20, 20);
        assert_eq!(b.count(), (1, 1), "a new picture by the same name takes the old one's place");
    }

    #[test]
    fn narrow_windows_cut_pictures_off_instead_of_wrapping_them() {
        let mut b = Bench::new();
        b.show("", 150, 60);
        b.feed(b"\r\n");
        b.resize(8);
        for row in 0..3 {
            assert_eq!((b.tile(row, 0), b.tile(row, 7)), (Some((row as u32, 0)), Some((row as u32, 7))));
        }
        b.resize(20);
        assert_eq!((b.tile(2, 14), b.tile(2, 15)), (Some((2, 14)), None), "and they come back");
    }

    #[test]
    fn held_back_text_still_comes_before_the_picture() {
        let mut b = Bench::new();
        b.feed(b"\x1b[?2026hab\x1b_Ga=T,f=24,s=10,v=20;");
        b.feed(BASE64.encode([1; 600]).as_bytes());
        b.feed(b"\x1b\\c\x1b[?2026l");
        assert_eq!(b.tile(0, 2), Some((0, 0)));
        assert_eq!(b.term.lock().grid()[Line(0)][Column(3)].c, 'c');
    }

    #[test]
    fn an_interrupted_sequence_does_not_swallow_what_follows() {
        let mut b = Bench::new();
        b.feed(b"\x1b[3\x1b_Ga=d\x1b\\hi");
        assert_eq!(b.term.lock().grid()[Line(0)][Column(0)].c, 'h');
    }

    #[test]
    fn wide_letters_are_never_left_in_half() {
        let mut b = Bench::new();
        b.feed("日本語\x1b[1;2H".as_bytes());
        b.show("C=1", 20, 20);
        let term = b.term.lock();
        let row = &term.grid()[Line(0)];
        assert!(!row[Column(0)].flags.contains(Flags::WIDE_CHAR));
        assert!(!row[Column(3)].flags.contains(Flags::WIDE_CHAR_SPACER));
        assert!(row[Column(4)].flags.contains(Flags::WIDE_CHAR));
    }

    #[test]
    fn pictures_placed_as_text() {
        let mut b = Bench::new();
        b.show("i=66,U=1,c=3,r=2", 30, 40);
        assert_eq!(b.cursor(), (0, 0));
        b.feed("\x1b[38;5;66m\u{10eeee}\u{305}\u{305}\u{10eeee}\u{10eeee}\u{10eeee}\r\n\u{10eeee}\u{30d}\u{30e}\x1b[38;5;9m\u{10eeee}".as_bytes());
        let (term, store) = (b.term.lock(), b.pictures.store());
        let mut reader = Reader::default();
        let mut at = |line, col| reader.read(&term.grid()[Line(line)][Column(col)], &store).map(|t| (t.row, t.col));
        assert_eq!([at(0, 0), at(0, 1), at(0, 2), at(0, 3)], [Some((0, 0)), Some((0, 1)), Some((0, 2)), None]);
        assert_eq!((at(1, 0), at(1, 1)), (Some((1, 2)), None));
    }

    #[test]
    fn copying_leaves_pictures_out() {
        assert_eq!(strip("a  \nb".into()), "a  \nb");
        assert_eq!(strip(format!("x{MARK}{MARK}\n{MARK}y\n{PLACEHOLDER}\u{305}\u{30d}z")), "x\n y\n z");
    }

    #[test]
    fn scaling() {
        let mut b = Bench::new();
        b.feed(b"\x1b_Ga=T,f=32,s=2,v=1,c=1,r=1;");
        b.feed(BASE64.encode([255, 255, 255, 255, 0, 0, 0, 255]).as_bytes());
        b.feed(b"\x1b\\");
        let s = b.pictures.store();
        let p = s.placements.values().next().unwrap();
        assert_eq!(p.sample(0, 0, 1, 1), 0xff7f7f7f, "shrinking averages");
        let big = p.scale(CellSize { w: 10, h: 20 });
        assert_eq!((big.data.len(), big.data[0], big.data[9]), (200, 0xffffffff, 0xff000000));
        assert_eq!(over(0x123456, 0), 0x123456);
        assert_eq!(over(0x123456, 0xffabcdef), 0xabcdef);
    }

    #[test]
    fn nonsense_never_panics() {
        let mut seed = 1u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut b = Bench::new();
        for _ in 0..4000 {
            let mut text = String::from("\x1b_G");
            for _ in 0..next(8) {
                let key = b"atfsvioIpxywhXYcrCUzdmqP"[next(24) as usize] as char;
                let value = match next(5) {
                    0 => u32::MAX.to_string(),
                    1 => (b"tTpdqfAaIizXYcrn"[next(16) as usize] as char).to_string(),
                    2 => format!("-{}", next(50)),
                    _ => next(40).to_string(),
                };
                text += &format!("{key}={value},");
            }
            text += &format!(";{}\x1b\\", BASE64.encode(vec![9; next(200) as usize]));
            text += ["", "\x1b[H", "\n\n\n", "日", "\x1b[2J", "\x1b[?1049h", "\x1b[?1049l", "\x1b[2;4r", "\x1b[r"][next(9) as usize];
            b.feed(text.as_bytes());
            if next(20) == 0 {
                b.resize(2 + next(40) as usize);
            }
        }
    }
}
