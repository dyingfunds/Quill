//! Font loading, rasterizing and the glyph caches.

use crate::canvas::Canvas;
use crate::settings::{Id, Settings};
use std::collections::HashMap;
use std::process::Command;
use swash::scale::{image::Content, Render, ScaleContext, Source, StrikeWith};
use swash::{zeno::Format, FontRef};

/// Where the default font usually is: regular, bold, italic, bold italic.
/// Looking here first is quicker than asking fontconfig, so Quill opens sooner.
const DEFAULT_FONT: &str = "FreeMono";
const DEFAULT_FILES: [&str; 4] = [
    "/usr/share/fonts/truetype/freefont/FreeMono.ttf",
    "/usr/share/fonts/truetype/freefont/FreeMonoBold.ttf",
    "/usr/share/fonts/truetype/freefont/FreeMonoOblique.ttf",
    "/usr/share/fonts/truetype/freefont/FreeMonoBoldOblique.ttf",
];

pub struct Glyph {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub height: usize,
    pub color: bool,
    /// One coverage byte per pixel, or four RGBA bytes when `color`.
    pub data: Vec<u8>,
}

type Font = FontRef<'static>;

fn load(path: &str, index: usize) -> Option<Font> {
    let data = std::fs::read(path).ok()?;
    FontRef::from_index(&data, index)?;
    // Fonts live as long as the app does.
    FontRef::from_index(Box::leak(data.into_boxed_slice()), index)
}

fn fc_match(pattern: &str) -> Option<Font> {
    let out = Command::new("fc-match").args(["-f", "%{file}\n%{index}", pattern]).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let (path, index) = text.split_once('\n')?;
    load(path, index.trim().parse::<usize>().unwrap_or(0) & 0xffff)
}

/// Names go into fontconfig patterns, where these characters mean something.
fn escape(family: &str) -> String {
    family.chars().flat_map(|c| if "\\-:,".contains(c) { vec!['\\', c] } else { vec![c] }).collect()
}

fn load_style(family: &str, style: usize) -> Option<Font> {
    let names = ["", ":bold", ":italic", ":bold:italic"];
    if family == DEFAULT_FONT {
        if let Some(font) = load(DEFAULT_FILES[style], 0) {
            return Some(font);
        }
    }
    fc_match(&format!("{},monospace{}:scalable=true", escape(family), names[style]))
        .filter(|f| f.charmap().map('a') != 0)
        .or_else(|| fc_match(&format!("monospace{}:scalable=true", names[style])))
        .filter(|f| f.charmap().map('a') != 0)
}

/// Whether a font by this name is here. If not, another is shown in its place.
pub fn installed(family: &str) -> bool {
    if matches!(family, "monospace" | "mono" | "sans-serif" | "serif") {
        return true;
    }
    // Without fontconfig there is no telling, so nothing is said.
    let out = Command::new("fc-list").args([&escape(family), "family"]).output();
    out.map_or(true, |o| !o.status.success() || !o.stdout.is_empty())
}

/// Monospace fonts Quill can draw.
pub fn families() -> Vec<String> {
    let out = Command::new("fc-list")
        .args([":spacing=100:charset=41 61 30 7a", "-f", "%{fontformat}\t%{family[0]}\n"])
        .output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let mut names: Vec<String> = text
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(format, name)| matches!(*format, "TrueType" | "CFF") && !name.is_empty())
        .map(|(_, name)| name.to_string())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The terminal's font.
pub struct Fonts {
    pub cell_w: usize,
    pub cell_h: usize,
    pub ascent: i32,
    pub underline: usize,
    pub stroke: usize,
    family: String,
    px: f32,
    weight: f32,
    ctx: ScaleContext,
    styles: [Option<Font>; 4],
    tried_emoji: bool,
    fallbacks: Vec<Font>,
    ascii: Vec<Option<Option<Glyph>>>,
    cache: HashMap<(char, u8), Option<Glyph>>,
}

impl Fonts {
    pub fn new(settings: &Settings) -> Fonts {
        let mut fonts = Fonts {
            cell_w: 1,
            cell_h: 1,
            ascent: 0,
            underline: 0,
            stroke: 1,
            family: String::new(),
            px: 16.0,
            weight: 0.0,
            ctx: ScaleContext::new(),
            styles: [None; 4],
            tried_emoji: false,
            fallbacks: Vec::new(),
            ascii: Vec::new(),
            cache: HashMap::new(),
        };
        fonts.update(settings);
        fonts
    }

    /// Picks up changed settings. Font files are only read again when the family changes.
    pub fn update(&mut self, settings: &Settings) {
        let family = settings.text(Id::Font);
        if self.styles[0].is_none() || self.family != family {
            self.family = family.to_string();
            self.styles = [load_style(family, 0), None, None, None];
        }
        // 12pt is 16 pixels.
        self.px = settings.int(Id::FontSize) as f32 * 96.0 / 72.0 * settings.scale;
        self.weight = settings.int(Id::FontWeight) as f32 * self.px / 16.0 * 0.1;
        self.ascii = (0..512).map(|_| None).collect();
        self.cache.clear();

        let Some(regular) = self.styles[0] else {
            eprintln!("quill: no usable monospace font was found; please install one");
            std::process::exit(1);
        };
        let m = regular.metrics(&[]).scale(self.px);
        let advance = regular.glyph_metrics(&[]).scale(self.px).advance_width(regular.charmap().map('0'));
        self.cell_w = (advance.ceil() as i32).max(2) as usize;

        // Extra line height goes evenly above and below the text.
        let natural = m.ascent.ceil() + m.descent.ceil() + m.leading.max(0.0).round();
        let height = (natural * settings.frac(Id::LineHeight)).round().max(2.0);
        let spare = height - m.ascent.ceil() - m.descent.ceil();
        self.cell_h = height as usize;
        self.ascent = m.ascent.ceil() as i32 + (spare / 2.0).floor() as i32;
        self.stroke = (m.stroke_size.round().max(1.0) as usize).min(self.cell_h);
        let underline = (self.ascent as f32 - m.underline_offset).round().max(0.0) as usize;
        self.underline = underline.min(self.cell_h - 1);
    }

    /// `style` is bold (1) | italic (2).
    pub fn glyph(&mut self, c: char, style: u8, wide: bool) -> Option<&Glyph> {
        let code = c as usize;
        if code < 128 {
            let slot = style as usize * 128 + code;
            if self.ascii[slot].is_none() {
                self.ascii[slot] = Some(self.rasterize(c, style, false));
            }
            return self.ascii[slot].as_ref().and_then(|g| g.as_ref());
        }
        let key = (c, style | (wide as u8) << 2);
        if !self.cache.contains_key(&key) {
            let glyph = self.rasterize(c, style, wide);
            self.cache.insert(key, glyph);
        }
        self.cache[&key].as_ref()
    }

    fn find_font(&mut self, c: char, style: u8) -> Option<FontRef<'static>> {
        let emoji = matches!(c as u32, 0x1f300..=0x1faff);
        if emoji && !self.tried_emoji {
            self.tried_emoji = true;
            self.fallbacks.extend(fc_match("emoji"));
        }
        for s in [style as usize, 0] {
            if self.styles[s].is_none() {
                self.styles[s] = load_style(&self.family, s).or(self.styles[0]);
            }
            if let Some(font) = self.styles[s].filter(|f| f.charmap().map(c) != 0) {
                return Some(font);
            }
        }
        if let Some(font) = self.fallbacks.iter().find(|f| f.charmap().map(c) != 0) {
            return Some(*font);
        }
        let font = fc_match(&format!("monospace:charset={:x}", c as u32))?;
        if font.charmap().map(c) == 0 {
            return None;
        }
        self.fallbacks.push(font);
        Some(font)
    }

    fn rasterize(&mut self, c: char, style: u8, wide: bool) -> Option<Glyph> {
        let width = self.cell_w * (1 + wide as usize);
        if let Some(data) = builtin(c, width, self.cell_h, self.stroke) {
            let (height, top) = (self.cell_h, self.ascent);
            return Some(Glyph { left: 0, top, width, height, color: false, data });
        }
        let font = self.find_font(c, style)?;
        let id = font.charmap().map(c);
        let mut px = self.px;
        let advance = font.glyph_metrics(&[]).scale(px).advance_width(id);
        if advance > width as f32 * 1.05 {
            px *= width as f32 / advance;
        }
        let mut scaler = self.ctx.builder(font).size(px).hint(true).build();
        let sources = [
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ];
        let image = Render::new(&sources).format(Format::Alpha).embolden(self.weight).render(&mut scaler, id)?;
        let p = image.placement;
        let color = image.content == Content::Color;
        let (w, h) = (p.width as usize, p.height as usize);
        if w == 0 || h == 0 {
            return None;
        }
        if color {
            if w > width || h > self.cell_h {
                return Some(self.shrink(&image.data, w, h, width));
            }
            let (left, top) = ((width - w) / 2, self.ascent - ((self.cell_h - h) / 2) as i32);
            return Some(Glyph { left: left as i32, top, width: w, height: h, color, data: image.data });
        }
        // Keep tall glyphs from fallback fonts inside the row.
        let mut top = p.top;
        let main = self.styles.iter().flatten().any(|f| f.key == font.key);
        if !main && h <= self.cell_h {
            top = top.min(self.ascent).max(self.ascent - (self.cell_h - h) as i32);
        }
        Some(Glyph { left: p.left, top, width: w, height: h, color, data: image.data })
    }

    /// Box-filter an oversized color bitmap (emoji) down to the cell.
    fn shrink(&self, src: &[u8], w: usize, h: usize, width: usize) -> Glyph {
        let scale = (width as f32 / w as f32).min(self.cell_h as f32 / h as f32);
        let nw = ((w as f32 * scale) as usize).max(1);
        let nh = ((h as f32 * scale) as usize).max(1);
        let mut data = Vec::with_capacity(nw * nh * 4);
        for y in 0..nh {
            let (y0, y1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
            for x in 0..nw {
                let (x0, x1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
                let n = ((y1 - y0) * (x1 - x0)) as u32;
                for ch in 0..4 {
                    let sum: u32 = (y0..y1)
                        .flat_map(|yy| (x0..x1).map(move |xx| src[(yy * w + xx) * 4 + ch] as u32))
                        .sum();
                    data.push((sum / n) as u8);
                }
            }
        }
        let top = self.ascent - ((self.cell_h - nh) / 2) as i32;
        Glyph { left: ((width - nw) / 2) as i32, top, width: nw, height: nh, color: true, data }
    }
}

/// The menu's font, at any size.
pub struct UiFont {
    faces: [Option<Font>; 2],
    ctx: ScaleContext,
    cache: HashMap<(char, u16, bool), (f32, Option<Glyph>)>,
}

impl UiFont {
    pub fn new() -> UiFont {
        let regular = fc_match("sans-serif:scalable=true").or_else(|| load_style(DEFAULT_FONT, 0));
        let bold = fc_match("sans-serif:bold:scalable=true").or(regular);
        UiFont { faces: [regular, bold], ctx: ScaleContext::new(), cache: HashMap::new() }
    }

    fn get(&mut self, c: char, px: f32, bold: bool) -> &(f32, Option<Glyph>) {
        let key = (c, (px * 8.0) as u16, bold);
        if self.cache.len() > 8192 {
            self.cache.clear();
        }
        let (faces, ctx) = (&self.faces, &mut self.ctx);
        self.cache.entry(key).or_insert_with(|| {
            let Some(font) = faces[bold as usize] else { return (px * 0.5, None) };
            let id = font.charmap().map(c);
            let advance = font.glyph_metrics(&[]).scale(px).advance_width(id);
            let mut scaler = ctx.builder(font).size(px).hint(true).build();
            let image = Render::new(&[Source::Outline]).format(Format::Alpha).render(&mut scaler, id);
            let glyph = image.filter(|i| i.placement.width > 0).map(|i| Glyph {
                left: i.placement.left,
                top: i.placement.top,
                width: i.placement.width as usize,
                height: i.placement.height as usize,
                color: false,
                data: i.data,
            });
            (advance, glyph)
        })
    }

    pub fn width(&mut self, text: &str, px: f32, bold: bool) -> i32 {
        text.chars().map(|c| self.get(c, px, bold).0).sum::<f32>().ceil() as i32
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, canvas: &mut Canvas, text: &str, x: i32, baseline: i32, px: f32, bold: bool, color: u32, a: u32) -> i32 {
        let mut at = x as f32;
        for c in text.chars() {
            let (advance, glyph) = self.get(c, px, bold);
            if let Some(g) = glyph {
                canvas.glyph(g, at.round() as i32, baseline, color, a);
            }
            at += advance;
        }
        at.ceil() as i32
    }

    /// Shortens text with an ellipsis until it fits.
    pub fn fit(&mut self, text: &str, px: f32, bold: bool, max: i32) -> String {
        if self.width(text, px, bold) <= max {
            return text.to_string();
        }
        let mut chars: Vec<char> = text.chars().collect();
        while chars.pop().is_some() {
            let short: String = chars.iter().collect::<String>() + "…";
            if self.width(&short, px, bold) <= max {
                return short;
            }
        }
        String::new()
    }

    /// Breaks text into lines no wider than `max`.
    pub fn wrap(&mut self, text: &str, px: f32, max: i32) -> Vec<String> {
        let mut lines: Vec<String> = vec![];
        for word in text.split_whitespace() {
            let joined = lines.last().map(|l| format!("{l} {word}"));
            match joined.filter(|l| self.width(l, px, false) <= max) {
                Some(l) => *lines.last_mut().unwrap() = l,
                None => lines.push(word.to_string()),
            }
        }
        lines
    }
}

/// Box drawing, blocks and braille are drawn by hand so that they join up between cells.
fn builtin(c: char, w: usize, h: usize, stroke: usize) -> Option<Vec<u8>> {
    let code = c as u32;
    let mut d = vec![0u8; w * h];
    let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize, v: u8| {
        for y in y0..y1.min(h) {
            for x in x0..x1.min(w) {
                d[y * w + x] = v;
            }
        }
    };
    let (hw, hh) = (w / 2, h / 2);
    match code {
        0x2580 => fill(0, 0, w, hh, 255),
        0x2581..=0x2588 => {
            let n = (code - 0x2580) as usize;
            fill(0, h - (h * n + 4) / 8, w, h, 255)
        }
        0x2589..=0x258f => fill(0, 0, (w * (0x2590 - code) as usize + 4) / 8, h, 255),
        0x2590 => fill(hw, 0, w, h, 255),
        0x2591..=0x2593 => fill(0, 0, w, h, ((code - 0x2590) * 64) as u8),
        0x2594 => fill(0, 0, w, (h / 8).max(1), 255),
        0x2595 => fill(w - (w / 8).max(1), 0, w, h, 255),
        0x2596..=0x259f => {
            // Bits: upper left, upper right, lower left, lower right.
            let q = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14][(code - 0x2596) as usize];
            if q & 1 != 0 { fill(0, 0, hw, hh, 255) }
            if q & 2 != 0 { fill(hw, 0, w, hh, 255) }
            if q & 4 != 0 { fill(0, hh, hw, h, 255) }
            if q & 8 != 0 { fill(hw, hh, w, h, 255) }
        }
        0x2800..=0x28ff => {
            let dot = (w / 5).max(1);
            for (bit, (col, row)) in
                [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)].into_iter().enumerate()
            {
                if (code - 0x2800) >> bit & 1 != 0 {
                    let x = (w * (2 * col + 1) / 4).saturating_sub(dot / 2);
                    let y = (h * (2 * row + 1) / 8).saturating_sub(dot / 2);
                    fill(x, y, x + dot, y + dot, 255);
                }
            }
        }
        // Rounded corners.
        0x256d..=0x2570 => {
            let (x0, y0) = ((w - stroke.min(w)) / 2, (h - stroke.min(h)) / 2);
            let (cx, cy) = (x0 as f32 + stroke as f32 / 2.0, y0 as f32 + stroke as f32 / 2.0);
            let r = cx.min(cy);
            let right = code == 0x256d || code == 0x2570;
            let down = code == 0x256d || code == 0x256e;
            let (sx, sy) = (if right { 1.0 } else { -1.0 }, if down { 1.0 } else { -1.0 });
            for y in 0..h {
                for x in 0..w {
                    let dx = (x as f32 + 0.5 - cx) * sx;
                    let dy = (y as f32 + 0.5 - cy) * sy;
                    let dist = if dx >= r && dy >= r {
                        f32::INFINITY
                    } else if dx >= r {
                        dy.abs()
                    } else if dy >= r {
                        dx.abs()
                    } else {
                        ((r - dx).hypot(r - dy) - r).abs()
                    };
                    let a = (stroke as f32 / 2.0 + 0.5 - dist).clamp(0.0, 1.0);
                    d[y * w + x] = (a * 255.0) as u8;
                }
            }
        }
        _ => {
            // Arms left, up, right, down: 0 none, 1 light, 2 heavy, 3 double.
            let a: [u8; 4] = match c {
                '─' => [1, 0, 1, 0], '━' => [2, 0, 2, 0], '│' => [0, 1, 0, 1], '┃' => [0, 2, 0, 2],
                '┌' => [0, 0, 1, 1], '┐' => [1, 0, 0, 1], '└' => [0, 1, 1, 0], '┘' => [1, 1, 0, 0],
                '├' => [0, 1, 1, 1], '┤' => [1, 1, 0, 1], '┬' => [1, 0, 1, 1], '┴' => [1, 1, 1, 0],
                '┼' => [1, 1, 1, 1], '┏' => [0, 0, 2, 2], '┓' => [2, 0, 0, 2], '┗' => [0, 2, 2, 0],
                '┛' => [2, 2, 0, 0], '┣' => [0, 2, 2, 2], '┫' => [2, 2, 0, 2], '┳' => [2, 0, 2, 2],
                '┻' => [2, 2, 2, 0], '╋' => [2, 2, 2, 2], '═' => [3, 0, 3, 0], '║' => [0, 3, 0, 3],
                '╔' => [0, 0, 3, 3], '╗' => [3, 0, 0, 3], '╚' => [0, 3, 3, 0], '╝' => [3, 3, 0, 0],
                '╠' => [0, 3, 3, 3], '╣' => [3, 3, 0, 3], '╦' => [3, 0, 3, 3], '╩' => [3, 3, 3, 0],
                '╬' => [3, 3, 3, 3], '╴' => [1, 0, 0, 0], '╵' => [0, 1, 0, 0], '╶' => [0, 0, 1, 0],
                '╷' => [0, 0, 0, 1],
                _ => return None,
            };
            let kind = a[0].max(a[1]).max(a[2]).max(a[3]);
            let t = match kind { 2 => stroke * 2, 3 => stroke * 3, _ => stroke };
            let (x0, y0) = (w.saturating_sub(t) / 2, h.saturating_sub(t) / 2);
            if a[0] != 0 { fill(0, y0, x0 + t, y0 + t, 255) }
            if a[2] != 0 { fill(x0, y0, w, y0 + t, 255) }
            if a[1] != 0 { fill(x0, 0, x0 + t, y0 + t, 255) }
            if a[3] != 0 { fill(x0, y0, x0 + t, h, 255) }
            if kind == 3 {
                // Hollow out the middle, which leaves two parallel strokes.
                let (x1, y1, s) = (x0 + stroke, y0 + stroke, stroke);
                if a[0] != 0 { fill(0, y1, x1 + s, y1 + s, 0) }
                if a[2] != 0 { fill(x1, y1, w, y1 + s, 0) }
                if a[1] != 0 { fill(x1, 0, x1 + s, y1 + s, 0) }
                if a[3] != 0 { fill(x1, y1, x1 + s, h, 0) }
            }
        }
    }
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_never_go_out_of_bounds() {
        for (w, h, s) in [(1, 1, 1), (2, 3, 1), (10, 20, 1), (19, 41, 3)] {
            for c in (0x2500..=0x28ff).filter_map(char::from_u32) {
                if let Some(d) = builtin(c, w, h, s) {
                    assert_eq!(d.len(), w * h);
                }
            }
        }
    }

    #[test]
    fn lines_reach_the_cell_edges() {
        let d = builtin('┼', 10, 20, 1).unwrap();
        assert!((0..20).all(|y| d[y * 10 + 4] == 255));
        assert!((0..10).all(|x| d[9 * 10 + x] == 255));
    }
}
