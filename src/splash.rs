//! The opening animation. The shell starts behind it, so it never slows anything down.

use crate::canvas::{blend, ease_out, part, Canvas, Mix, Rect};
use crate::cursor::{Look, Trail};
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
        &mut self, canvas: &mut Canvas, base: &[u32], frame: &Frame, s: &Settings,
        nib: Option<(f32, f32)>, changed: &[Rect], now: Instant,
    ) -> Option<Rect> {
        let t = self.progress(s, now);
        if t >= 1.0 {
            return None;
        }
        Some(canvas.clipped(frame.inside(), |canvas| match s.int(Id::SplashStyle) {
            0 => self.quill(canvas, base, frame, s, nib, changed, t, now),
            style => {
                self.hidden = None;
                if style == 1 { self.slice(canvas, base, frame, s, t) } else { fade(canvas, base, frame, s, t) }
                frame.inside()
            }
        }))
    }

    /// The feather is drawn, then flies down and becomes the cursor.
    #[allow(clippy::too_many_arguments)]
    fn quill(
        &mut self, canvas: &mut Canvas, base: &[u32], frame: &Frame, s: &Settings,
        nib: Option<(f32, f32)>, changed: &[Rect], t: f32, now: Instant,
    ) -> Rect {
        let seen = ease_out(part(t, 0.84, 1.0));
        let little = seen == 0.0 && self.hidden == Some(*frame);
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
        let fly = ease_out(part(t, 0.66, 0.92));
        let gone = 1.0 - ease_out(part(t, 0.92, 1.0));
        if fly <= 0.0 {
            let shaft = ease_out(part(t, 0.0, 0.26));
            let vanes = ease_out(part(t, 0.16, 0.46));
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
    fn slice(&mut self, canvas: &mut Canvas, base: &[u32], frame: &Frame, s: &Settings, t: f32) {
        let l = Layout::new(frame, s);
        let (bg, ink) = (s.color(Id::Background), s.color(Id::Foreground));
        let cut = ease_out(part(t, 0.5, 0.6));
        let open = ease_out(part(t, 0.6, 1.0));
        if open <= 0.0 {
            canvas.fill(canvas.clip, bg);
            let appear = ease_out(part(t, 0.0, 0.28));
            logo::draw(canvas, logo::centered(l.x, l.y + (1.0 - appear) * 14.0, l.size), ink, appear);
        } else {
            if self.cover_for != Some((*frame, bg)) {
                self.cover = vec![bg; frame.w * frame.h];
                let mut cover = Canvas::new(&mut self.cover, frame.w, frame.h);
                logo::draw(&mut cover, logo::centered(l.x, l.y, l.size), ink, 1.0);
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
        let left = 1.0 - ease_out(part(t, 0.6, 0.74));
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

fn fade(canvas: &mut Canvas, base: &[u32], frame: &Frame, s: &Settings, t: f32) {
    reveal(canvas, base, s, ease_out(part(t, 0.72, 1.0)));
    let l = Layout::new(frame, s);
    let ink = s.color(Id::Foreground);
    let a = ease_out(part(t, 0.0, 0.3)) * (1.0 - ease_out(part(t, 0.68, 0.9)));
    logo::draw(canvas, logo::centered(l.x, l.y, l.size), ink, a);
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
}

impl Layout {
    fn new(frame: &Frame, s: &Settings) -> Layout {
        let small = frame.w.min(frame.h) as f32;
        let size = (small * 0.3).clamp(40.0 * s.scale, 260.0 * s.scale) * s.frac(Id::SplashSize);
        let size = size.min(small * 0.7).max(8.0);
        Layout { x: frame.w as f32 / 2.0, y: frame.h as f32 / 2.0, size }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Value;

    #[test]
    fn every_style_at_every_size_ends_on_time_and_respects_the_border() {
        for style in 0..3 {
            for (w, h) in [(400, 240), (120, 40), (30, 300), (3, 3)] {
                let mut s = Settings::default();
                s.set(Id::SplashStyle, Value::Int(style));
                s.set(Id::SplashTime, Value::Int(1500));
                s.set(Id::SplashSize, Value::Int(100));
                let frame = Frame { w, h, border: 2, padding: 10 };
                let base = vec![0x123456; w * h];
                let start = Instant::now();
                let mut splash = Splash::new();
                for ms in (0..1500).step_by(50) {
                    let mut buf = vec![0xabcdef; w * h];
                    let now = start + Duration::from_millis(ms);
                    assert!(splash.draw(&mut Canvas::new(&mut buf, w, h), &base, &frame, &s, Some((12.0, 30.0)), &[frame.inside()], now).is_some());
                    let inside = frame.inside();
                    for (i, p) in buf.iter().enumerate() {
                        let within = inside.contains((i % w) as i32, (i / w) as i32);
                        assert!(within || *p == 0xabcdef, "style {style} drew on the border");
                        assert!(!within || *p != 0xabcdef, "style {style} left a hole");
                    }
                }
                let mut buf = vec![0; w * h];
                assert!(splash.draw(&mut Canvas::new(&mut buf, w, h), &base, &frame, &s, None, &[], start + Duration::from_millis(1500)).is_none());
            }
        }
    }

    #[test]
    fn drawing_only_what_changed_looks_the_same() {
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
            whole.draw(&mut Canvas::new(&mut fresh, 400, 240), &base, &frame, &s, Some((12.0, 30.0)), &[], now);
            drawn = partial.draw(&mut Canvas::new(&mut kept, 400, 240), &base, &frame, &s, Some((12.0, 30.0)), &changed, now);
            small += drawn.is_some_and(|r| r.w < 300) as i32;
            let inside = frame.inside();
            for y in inside.y..inside.bottom() {
                for x in inside.x..inside.right() {
                    let i = (y * 400 + x) as usize;
                    assert_eq!(kept[i], fresh[i], "{ms} ms at {x},{y}");
                }
            }
        }
        assert!(small > 20);
    }
}
