//! The opening animation. The shell starts behind it, so it never slows anything down.

use crate::canvas::{blend, part, smooth, Canvas, Mix, Rect};
use crate::cursor::{Look, Trail};
use crate::font::UiFont;
use crate::logo;
use crate::render::Frame;
use crate::settings::{Id, Settings};
use std::time::{Duration, Instant};

pub struct Splash {
    start: Option<Instant>,
    trail: Trail,
    /// The picture that the Slice style cuts in half.
    cover: Vec<u32>,
    cover_for: Option<(Frame, u32)>,
    /// The last frame hid the whole window, so only what changed since needs hiding again.
    hidden: Option<Frame>,
}

impl Splash {
    pub fn new() -> Splash {
        Splash { start: None, trail: Trail::default(), cover: vec![], cover_for: None, hidden: None }
    }

    /// Progress from 0 to 1. The clock starts on the first frame that is drawn.
    fn progress(&mut self, s: &Settings, now: Instant) -> f32 {
        let start = *self.start.get_or_insert(now);
        now.saturating_duration_since(start).as_secs_f32() * 1000.0 / s.int(Id::SplashTime) as f32
    }

    /// Covers the window with the next frame, reading what is beneath from `base`.
    /// `nib` is where the cursor will be, and `changed` what may differ from the last frame. Returns the area
    /// it drew in, or nothing when the animation has ended.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self, canvas: &mut Canvas, base: &[u32], frame: &Frame, s: &Settings, ui: &mut Option<UiFont>,
        nib: Option<(f32, f32)>, changed: &[Rect], now: Instant,
    ) -> Option<Rect> {
        let t = self.progress(s, now);
        if t >= 1.0 {
            return None;
        }
        Some(canvas.clipped(frame.inside(), |canvas| match s.int(Id::SplashStyle) {
            0 => self.quill(canvas, base, frame, s, ui, nib, changed, t, now),
            style => {
                self.hidden = None;
                if style == 1 { self.slice(canvas, base, frame, s, ui, t) } else { fade(canvas, base, frame, s, ui, t) }
                frame.inside()
            }
        }))
    }

    /// The feather is drawn, writes its name, then flies down and becomes the cursor.
    #[allow(clippy::too_many_arguments)]
    fn quill(
        &mut self, canvas: &mut Canvas, base: &[u32], frame: &Frame, s: &Settings, ui: &mut Option<UiFont>,
        nib: Option<(f32, f32)>, changed: &[Rect], t: f32, now: Instant,
    ) -> Rect {
        let seen = smooth(part(t, 0.84, 1.0));
        let little = seen == 0.0 && self.hidden == Some(*frame) && !s.on(Id::SplashName);
        if little {
            for r in changed {
                canvas.fill(*r, s.color(Id::Background));
            }
        } else {
            reveal(canvas, base, s, seen);
        }
        self.hidden = (seen == 0.0).then_some(*frame);
        let whole = |r: Rect| if little { r } else { frame.inside() };
        let l = Layout::new(frame, s);
        let ink = s.color(Id::Foreground);
        let fly = smooth(part(t, 0.66, 0.92));
        let gone = 1.0 - part(t, 0.92, 1.0);
        if s.on(Id::SplashName) {
            let out = 1.0 - part(t, 0.64, 0.74);
            name(canvas, &l, ui, ink, |i, n| smooth(part(t, 0.36 + 0.14 * i / n, 0.46 + 0.14 * i / n)) * out);
        }
        if fly <= 0.0 {
            let shaft = smooth(part(t, 0.0, 0.26));
            let vanes = smooth(part(t, 0.16, 0.46));
            return whole(logo::draw_growing(canvas, logo::centered(l.x, l.y, l.size), ink, shaft, vanes));
        }
        let from = logo::nib_when_centered(l.x, l.y, l.size);
        let to = nib.unwrap_or(from);
        let size = l.size + (22.0 - l.size) * fly;
        // A slight arc looks like a hand moving.
        let lift = (fly * std::f32::consts::PI).sin() * -l.size * 0.25;
        let (x, y) = (from.0 + (to.0 - from.0) * fly, from.1 + (to.1 - from.1) * fly + lift);
        let mut area = Rect::default();
        if s.on(Id::Trail) {
            let mut look = Look::new(s, (5.0, 5.0));
            look.length = Duration::from_millis((s.int(Id::SplashTime) as u64 / 6).clamp(80, 400));
            look.style = 0;
            look.half = (3.5, 3.5);
            self.trail.push(x, y, now);
            self.trail.expire(look.length, now);
            area = self.trail.draw(canvas, &look, now);
        }
        whole(area.union(logo::draw(canvas, logo::nib_at(x, y, size), ink, gone)))
    }

    /// A blade cuts the cover in two and the halves slide apart.
    fn slice(&mut self, canvas: &mut Canvas, base: &[u32], frame: &Frame, s: &Settings, ui: &mut Option<UiFont>, t: f32) {
        let l = Layout::new(frame, s);
        let (bg, ink) = (s.color(Id::Background), s.color(Id::Foreground));
        let cut = smooth(part(t, 0.5, 0.6));
        let open = part(t, 0.6, 1.0);
        let open = open * open;
        if open <= 0.0 {
            canvas.fill(canvas.clip, bg);
            let appear = smooth(part(t, 0.0, 0.28));
            logo::draw(canvas, logo::centered(l.x, l.y + (1.0 - appear) * 14.0, l.size), ink, appear);
            if s.on(Id::SplashName) {
                name(canvas, &l, ui, ink, |i, n| smooth(part(t, 0.14 + 0.1 * i / n, 0.26 + 0.1 * i / n)));
            }
        } else {
            if self.cover_for != Some((*frame, bg)) {
                self.cover = vec![bg; frame.w * frame.h];
                let mut cover = Canvas::new(&mut self.cover, frame.w, frame.h);
                logo::draw(&mut cover, logo::centered(l.x, l.y, l.size), ink, 1.0);
                if s.on(Id::SplashName) {
                    name(&mut cover, &l, ui, ink, |_, _| 1.0);
                }
                self.cover_for = Some((*frame, bg));
            }
            let (w, h) = (frame.w as f32, frame.h as f32);
            // The cut runs from the bottom left to the top right, through the middle.
            let len = w.hypot(h);
            let (nx, ny) = (h / len, w / len);
            let shift = open * len * 0.55;
            let (sx, sy) = ((nx * shift) as i32, (ny * shift) as i32);
            let side = |x: i32, y: i32| (x as f32 - w / 2.0) * nx + (y as f32 - h / 2.0) * ny;
            let cover = &self.cover;
            canvas.each(canvas.clip, |p, x, y| {
                let (dx, dy) = if side(x, y) < 0.0 { (sx, sy) } else { (-sx, -sy) };
                let (cx, cy) = (x + dx, y + dy);
                let inside = cx >= 0 && cy >= 0 && (cx as usize) < frame.w && (cy as usize) < frame.h;
                // Each half keeps only its own side of the cut.
                let kept = inside && (side(cx, cy) < 0.0) == (side(x, y) < 0.0);
                *p = if kept { cover[cy as usize * frame.w + cx as usize] } else { base[y as usize * frame.w + x as usize] };
            });
        }
        // The blade itself, swept along the cut and gone soon after.
        let left = 1.0 - part(t, 0.6, 0.74);
        if cut > 0.0 && left > 0.0 {
            let (w, h) = (frame.w as f32, frame.h as f32);
            let at = |k: f32| (w * k, h * (1.0 - k));
            let now = Instant::now();
            let mut trail = Trail::default();
            let start = now.checked_sub(Duration::from_millis(60)).unwrap_or(now);
            let (a, b) = (at((cut - 0.7).max(0.0) * 1.2 - 0.05), at(cut * 1.1 - 0.05));
            trail.push(a.0, a.1, start);
            trail.push(b.0, b.1, now);
            let look = Look {
                style: 0,
                length: Duration::from_millis(400),
                color: s.trail_color(),
                opacity: left,
                glow: 0.5,
                half: (7.0 * left, 7.0 * left),
                mix: Mix::Over,
            };
            trail.draw(canvas, &look, now);
        }
    }
}

fn fade(canvas: &mut Canvas, base: &[u32], frame: &Frame, s: &Settings, ui: &mut Option<UiFont>, t: f32) {
    reveal(canvas, base, s, smooth(part(t, 0.72, 1.0)));
    let l = Layout::new(frame, s);
    let ink = s.color(Id::Foreground);
    let a = smooth(part(t, 0.0, 0.3)) * (1.0 - smooth(part(t, 0.68, 0.9)));
    logo::draw(canvas, logo::centered(l.x, l.y, l.size), ink, a);
    if s.on(Id::SplashName) {
        name(canvas, &l, ui, ink, |_, _| a);
    }
}

/// Background color, turning into the terminal as `k` goes from 0 to 1.
fn reveal(canvas: &mut Canvas, base: &[u32], s: &Settings, k: f32) {
    let bg = s.color(Id::Background);
    let a = (k * 255.0) as u32;
    let w = canvas.w;
    if a == 0 {
        canvas.fill(canvas.clip, bg);
    } else {
        canvas.each(canvas.clip, |p, x, y| *p = blend(bg, base[(y * w + x) as usize], a));
    }
}

struct Layout {
    x: f32,
    y: f32,
    size: f32,
    text_px: f32,
    text_y: f32,
}

impl Layout {
    fn new(frame: &Frame, s: &Settings) -> Layout {
        let small = frame.w.min(frame.h) as f32;
        let size = (small * 0.3).clamp(40.0, 260.0) * s.frac(Id::SplashSize);
        let size = size.min(small * 0.7).max(8.0);
        let text_px = (size * 0.16).max(9.0);
        let named = s.on(Id::SplashName);
        let y = frame.h as f32 / 2.0 - if named { text_px * 0.9 } else { 0.0 };
        Layout { x: frame.w as f32 / 2.0, y, size, text_px, text_y: y + size / 2.0 + text_px * 1.3 }
    }
}

/// Writes the name letter by letter. `alpha(i, n)` is how visible letter i of n is.
fn name(canvas: &mut Canvas, l: &Layout, ui: &mut Option<UiFont>, ink: u32, alpha: impl Fn(f32, f32) -> f32) {
    // Finding the font takes a moment, so it is left until it is needed.
    let ui = ui.get_or_insert_with(UiFont::new);
    let letters = ["q", "u", "i", "l", "l"];
    let gap = (l.text_px * 0.42) as i32;
    let widths = letters.map(|c| ui.width(c, l.text_px, false));
    let total: i32 = widths.iter().sum::<i32>() + gap * 4;
    let mut x = l.x as i32 - total / 2;
    for (i, (c, w)) in letters.iter().zip(widths).enumerate() {
        let a = alpha(i as f32, letters.len() as f32).clamp(0.0, 1.0);
        let rise = ((1.0 - a) * l.text_px * 0.25) as i32;
        ui.draw(canvas, c, x, l.text_y as i32 + rise, l.text_px, false, ink, (a * 255.0) as u32);
        x += w + gap;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Value;

    #[test]
    fn every_style_at_every_size_ends_on_time_and_respects_the_border() {
        let mut ui = None;
        for style in 0..3 {
            for (w, h) in [(400, 240), (120, 40), (30, 300), (3, 3)] {
                let mut s = Settings::default();
                s.set(Id::SplashStyle, Value::Int(style));
                s.set(Id::SplashTime, Value::Int(1500));
                s.set(Id::SplashName, Value::Bool(true));
                s.set(Id::SplashSize, Value::Int(100));
                let frame = Frame { w, h, border: 2, padding: 10 };
                let base = vec![0x123456; w * h];
                let start = Instant::now();
                let mut splash = Splash::new();
                for ms in (0..1500).step_by(50) {
                    let mut buf = vec![0xabcdef; w * h];
                    let now = start + Duration::from_millis(ms);
                    assert!(splash.draw(&mut Canvas::new(&mut buf, w, h), &base, &frame, &s, &mut ui, Some((12.0, 30.0)), &[], now).is_some());
                    let inside = frame.inside();
                    for (i, p) in buf.iter().enumerate() {
                        let within = inside.contains((i % w) as i32, (i / w) as i32);
                        assert!(within || *p == 0xabcdef, "style {style} drew on the border");
                        assert!(!within || *p != 0xabcdef, "style {style} left a hole");
                    }
                }
                let mut buf = vec![0; w * h];
                assert!(splash.draw(&mut Canvas::new(&mut buf, w, h), &base, &frame, &s, &mut ui, None, &[], start + Duration::from_millis(1500)).is_none());
            }
        }
    }

    #[test]
    fn drawing_only_what_changed_looks_the_same() {
        let mut ui = None;
        let s = Settings::default();
        let frame = Frame { w: 400, h: 240, border: 2, padding: 10 };
        let base = vec![0x123456; 400 * 240];
        let (mut kept, mut partial, start) = (vec![0xabcdef; 400 * 240], Splash::new(), Instant::now());
        let mut drawn: Option<Rect> = None;
        let mut small = 0;
        for ms in (0..1000).step_by(20) {
            let now = start + Duration::from_millis(ms);
            let mut fresh = vec![0xabcdef; 400 * 240];
            // As the app does: put back what was drawn over, then draw again.
            let mut changed = vec![drawn.unwrap_or(frame.inside()), Rect::new(30, 30, 50, 9)];
            for r in &changed {
                Canvas::new(&mut kept, 400, 240).fill(*r, 0x123456);
            }
            changed.push(Rect::new(0, 0, 5, 5));
            // One that never had a frame before has to cover everything, but needs the same trail.
            partial.hidden = None;
            let trail = std::mem::take(&mut partial.trail);
            let copy = || { let mut t = Trail::default(); for (x, y, at) in trail.positions() { t.push(x, y, at); } t };
            let mut whole = Splash { start: Some(start), trail: copy(), ..Splash::new() };
            partial.trail = copy();
            partial.start = Some(start);
            partial.hidden = drawn.map(|_| frame);
            whole.draw(&mut Canvas::new(&mut fresh, 400, 240), &base, &frame, &s, &mut ui, Some((12.0, 30.0)), &[], now);
            drawn = partial.draw(&mut Canvas::new(&mut kept, 400, 240), &base, &frame, &s, &mut ui, Some((12.0, 30.0)), &changed, now);
            small += drawn.is_some_and(|r| r.w < 300) as i32;
            let inside = frame.inside();
            for y in inside.y..inside.bottom() {
                for x in inside.x..inside.right() {
                    let i = (y * 400 + x) as usize;
                    assert_eq!(kept[i], fresh[i], "{ms} ms at {x},{y}");
                }
            }
        }
        assert!(small > 20 && ui.is_none());
    }
}
