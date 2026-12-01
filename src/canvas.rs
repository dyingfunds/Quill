//! Drawing primitives on a plain pixel buffer. Colors are 0xRRGGBB.

use crate::font::Glyph;
use swash::zeno::{Command, Mask, Placement, Style, Transform};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn intersect(&self, o: Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect::new(x, y, (self.right().min(o.right()) - x).max(0), (self.bottom().min(o.bottom()) - y).max(0))
    }
    pub fn union(&self, o: Rect) -> Rect {
        if self.empty() {
            return o;
        }
        if o.empty() {
            return *self;
        }
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }
    pub fn inset(&self, n: i32) -> Rect {
        Rect::new(self.x + n, self.y + n, self.w - 2 * n, self.h - 2 * n)
    }
}

/// `a` is 0 to 255. Blends red+blue and green in one go each.
#[inline]
pub fn blend(bg: u32, fg: u32, a: u32) -> u32 {
    let a = a + (a >> 7);
    let rb = (((fg & 0xff00ff) * a + (bg & 0xff00ff) * (256 - a)) >> 8) & 0xff00ff;
    let g = (((fg & 0x00ff00) * a + (bg & 0x00ff00) * (256 - a)) >> 8) & 0x00ff00;
    rb | g
}

/// 0 to 255, weighted the way eyes are.
pub fn luma(c: u32) -> u32 {
    ((c >> 16 & 255) * 77 + (c >> 8 & 255) * 150 + (c & 255) * 29) >> 8
}

fn per_channel(a: u32, b: u32, f: impl Fn(u32, u32) -> u32) -> u32 {
    let ch = |s: u32| f(a >> s & 255, b >> s & 255) << s;
    ch(16) | ch(8) | ch(0)
}

pub fn lighten(a: u32, b: u32) -> u32 {
    per_channel(a, b, u32::max)
}

pub fn darken(a: u32, b: u32) -> u32 {
    per_channel(a, b, u32::min)
}

/// How translucent drawing treats what is already there.
#[derive(Clone, Copy, PartialEq)]
pub enum Mix {
    Over,
    /// Looks like it is underneath the text, given this background color.
    Behind(u32),
}

impl Mix {
    #[inline]
    pub fn apply(self, under: u32, color: u32, a: u32) -> u32 {
        match self {
            Mix::Over => blend(under, color, a),
            Mix::Behind(bg) if luma(bg) < 128 => lighten(under, blend(bg, color, a)),
            Mix::Behind(bg) => darken(under, blend(bg, color, a)),
        }
    }
}

pub struct Canvas<'a> {
    pub buf: &'a mut [u32],
    pub w: i32,
    pub clip: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(buf: &'a mut [u32], w: usize, h: usize) -> Canvas<'a> {
        assert!(buf.len() >= w * h);
        let (w, h) = (w as i32, h as i32);
        Canvas { buf, w, clip: Rect::new(0, 0, w, h) }
    }

    /// Run `f` with drawing limited to `r` as well.
    pub fn clipped<T>(&mut self, r: Rect, f: impl FnOnce(&mut Canvas) -> T) -> T {
        let old = self.clip;
        self.clip = old.intersect(r);
        let out = f(self);
        self.clip = old;
        out
    }

    /// Calls `f(pixel, x, y)` for everything inside both `r` and the clip.
    #[inline]
    pub fn each(&mut self, r: Rect, mut f: impl FnMut(&mut u32, i32, i32)) {
        let r = r.intersect(self.clip);
        if r.empty() {
            return;
        }
        for y in r.y..r.bottom() {
            let row = (y * self.w) as usize;
            let line = &mut self.buf[row + r.x as usize..row + r.right() as usize];
            for (x, p) in (r.x..).zip(line) {
                f(p, x, y);
            }
        }
    }

    pub fn fill(&mut self, r: Rect, color: u32) {
        let r = r.intersect(self.clip);
        for y in r.y..r.bottom() {
            let row = (y * self.w) as usize;
            if !r.empty() {
                self.buf[row + r.x as usize..row + r.right() as usize].fill(color);
            }
        }
    }

    pub fn tint(&mut self, r: Rect, color: u32, a: u32) {
        self.each(r, |p, _, _| *p = blend(*p, color, a));
    }

    pub fn round(&mut self, r: Rect, radius: i32, color: u32, a: u32) {
        let radius = radius.min(r.w / 2).min(r.h / 2).max(0) as f32;
        self.each(r, |p, x, y| {
            let cover = coverage(r, radius, x, y);
            if cover > 0.0 {
                *p = blend(*p, color, (cover * a as f32) as u32);
            }
        });
    }

    pub fn outline(&mut self, r: Rect, radius: i32, color: u32, a: u32) {
        let radius = radius.min(r.w / 2).min(r.h / 2).max(0) as f32;
        let inner = r.inset(1);
        self.each(r, |p, x, y| {
            let cover = coverage(r, radius, x, y) - coverage(inner, (radius - 1.0).max(0.0), x, y);
            if cover > 0.0 {
                *p = blend(*p, color, (cover * a as f32) as u32);
            }
        });
    }

    pub fn dot(&mut self, cx: f32, cy: f32, r: f32, color: u32, a: f32, mix: Mix) {
        let area = Rect::new((cx - r) as i32 - 1, (cy - r) as i32 - 1, (2.0 * r) as i32 + 4, (2.0 * r) as i32 + 4);
        self.each(area, |p, x, y| {
            let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            if cover > 0.0 {
                *p = mix.apply(*p, color, (cover * a * 255.0) as u32);
            }
        });
    }

    /// Draws a path; `shade` can fade individual pixels from 0 to 1.
    pub fn path<'s>(
        &mut self, commands: &Vec<Command>, style: impl Into<Style<'s>>, at: Transform, color: u32,
        mix: Mix, shade: impl Fn(i32, i32) -> f32,
    ) -> Rect {
        let (mask, p) = Mask::new(commands).style(style).transform(Some(at)).render();
        self.mask(&mask, p, color, mix, shade)
    }

    fn mask(&mut self, mask: &[u8], p: Placement, color: u32, mix: Mix, shade: impl Fn(i32, i32) -> f32) -> Rect {
        let r = Rect::new(p.left, p.top, p.width as i32, p.height as i32);
        self.each(r, |px, x, y| {
            let m = mask[((y - r.y) * r.w + x - r.x) as usize];
            if m != 0 {
                let a = (m as f32 * shade(x, y).clamp(0.0, 1.0)) as u32;
                if a != 0 {
                    *px = mix.apply(*px, color, a);
                }
            }
        });
        r
    }

    /// Draws a glyph with its origin at `x` on the baseline `y`.
    pub fn glyph(&mut self, g: &Glyph, x: i32, y: i32, color: u32, a: u32) {
        let r = Rect::new(x + g.left, y - g.top, g.width as i32, g.height as i32);
        self.each(r, |p, px, py| {
            let i = ((py - r.y) * r.w + px - r.x) as usize;
            if g.color {
                let s = &g.data[i * 4..i * 4 + 4];
                let rgb = (s[0] as u32) << 16 | (s[1] as u32) << 8 | s[2] as u32;
                *p = blend(*p, rgb, s[3] as u32 * a / 255);
            } else if g.data[i] != 0 {
                *p = blend(*p, color, g.data[i] as u32 * a / 255);
            }
        });
    }
}

/// How much of the pixel at x, y a rounded rectangle covers.
#[inline]
fn coverage(r: Rect, radius: f32, x: i32, y: i32) -> f32 {
    if !r.contains(x, y) {
        return 0.0;
    }
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    let dx = (r.x as f32 + radius - px).max(px - (r.right() as f32 - radius));
    let dy = (r.y as f32 + radius - py).max(py - (r.bottom() as f32 - radius));
    if dx <= 0.0 || dy <= 0.0 {
        return 1.0;
    }
    (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)
}

/// Starts fast and settles gently. For everything that enters or leaves the screen.
pub fn ease_out(t: f32) -> f32 {
    let left = 1.0 - t.clamp(0.0, 1.0);
    1.0 - left * left
}

/// How far `t` is through `from..to`, from 0 to 1.
pub fn part(t: f32, from: f32, to: f32) -> f32 {
    ((t - from) / (to - from)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_out_starts_fast_and_slows_down_all_the_way() {
        assert_eq!([ease_out(-1.0), ease_out(0.0), ease_out(1.0), ease_out(2.0)], [0.0, 0.0, 1.0, 1.0]);
        let steps: Vec<f32> = (0..20).map(|i| ease_out((i + 1) as f32 / 20.0) - ease_out(i as f32 / 20.0)).collect();
        assert!(steps.windows(2).all(|w| w[0] > w[1] && w[1] > 0.0));
        assert!(ease_out(0.5) > 0.7);
    }

    #[test]
    fn blending_hits_both_ends() {
        assert_eq!(blend(0x0a0909, 0xe2dfdd, 0), 0x0a0909);
        assert_eq!(blend(0x0a0909, 0xe2dfdd, 255), 0xe2dfdd);
    }

    #[test]
    fn nothing_draws_outside_the_buffer() {
        let mut buf = vec![0; 100];
        let mut c = Canvas::new(&mut buf, 10, 10);
        for r in [Rect::new(-5, -5, 30, 30), Rect::new(20, 20, 5, 5), Rect::new(3, 3, -4, 2), Rect::new(-9, 4, 3, 3)] {
            c.fill(r, 1);
            c.round(r, 4, 0xffffff, 255);
            c.outline(r, 4, 0xffffff, 255);
            c.tint(r, 5, 100);
        }
        c.dot(-3.0, 12.0, 6.0, 0xffffff, 1.0, Mix::Over);
    }

    #[test]
    fn behind_keeps_text_readable() {
        let m = Mix::Behind(0x0a0a0a);
        assert_eq!(m.apply(0xf2f2f2, 0xffffff, 100), 0xf2f2f2);
        assert!(luma(m.apply(0x0a0a0a, 0xffffff, 100)) > 80);
        assert_eq!(Mix::Behind(0xffffff).apply(0x111111, 0, 100), 0x111111);
    }
}
