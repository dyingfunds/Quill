//! The gliding cursor and the ninja trail behind it.

use crate::canvas::{ease_out, Canvas, Mix, Rect};
use crate::settings::{Id, Settings};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use swash::zeno::{Command, Fill, PathBuilder, Transform};

/// Longest piece of trail drawn in one go. Short pieces keep big jumps cheap.
const PIECE: f32 = 24.0;

#[derive(Clone, Copy)]
struct Sample {
    x: f32,
    y: f32,
    at: Instant,
}

#[derive(Clone, Copy)]
struct Spark {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    born: Instant,
}

/// A ribbon through recent positions.
#[derive(Default)]
pub struct Trail {
    samples: VecDeque<Sample>,
    sparks: Vec<Spark>,
    seed: u32,
}

/// How a trail looks, taken from the settings.
pub struct Look {
    pub style: i32,
    pub length: Duration,
    pub color: u32,
    pub opacity: f32,
    pub glow: f32,
    /// Half the size of the thing that leaves the trail.
    pub half: (f32, f32),
    pub mix: Mix,
}

impl Look {
    pub fn new(s: &Settings, half: (f32, f32)) -> Look {
        let width = s.frac(Id::TrailWidth);
        Look {
            style: s.int(Id::TrailStyle),
            length: Duration::from_millis(s.int(Id::TrailLength) as u64),
            color: s.trail_color(),
            opacity: s.frac(Id::TrailOpacity),
            glow: s.frac(Id::TrailGlow),
            half: (half.0 * width, half.1 * width),
            mix: Mix::Behind(s.color(Id::Background)),
        }
    }
}

const SPARK_LIFE: f32 = 0.35;

impl Trail {
    #[cfg(test)]
    pub fn positions(&self) -> Vec<(f32, f32, Instant)> {
        self.samples.iter().map(|s| (s.x, s.y, s.at)).collect()
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.sparks.clear();
    }

    pub fn push(&mut self, x: f32, y: f32, at: Instant) {
        // Long steps are cut up so that the ribbon stays smooth.
        if let Some(last) = self.samples.back().copied() {
            let gap = (x - last.x).hypot(y - last.y);
            if gap < 0.05 {
                return;
            }
            let n = (gap / PIECE).ceil().min(200.0);
            let span = at.saturating_duration_since(last.at);
            for i in 1..n as u32 {
                let k = i as f32 / n;
                self.samples.push_back(Sample {
                    x: last.x + (x - last.x) * k,
                    y: last.y + (y - last.y) * k,
                    at: last.at + span.mul_f32(k),
                });
            }
        }
        self.samples.push_back(Sample { x, y, at });
        while self.samples.len() > 600 {
            self.samples.pop_front();
        }
    }

    fn random(&mut self) -> f32 {
        // xorshift: plenty for decoration.
        let mut n = if self.seed == 0 { 0x9e3779b9 } else { self.seed };
        n ^= n << 13;
        n ^= n >> 17;
        n ^= n << 5;
        self.seed = n;
        (n >> 8) as f32 / (1 << 24) as f32
    }

    pub fn spark(&mut self, x: f32, y: f32, count: i32, size: f32, now: Instant) {
        for _ in 0..count {
            let angle = self.random() * std::f32::consts::TAU;
            let speed = (2.0 + 6.0 * self.random()) * size;
            let spark = Spark { x, y, vx: angle.cos() * speed, vy: angle.sin() * speed, born: now };
            self.sparks.push(spark);
        }
        let extra = self.sparks.len().saturating_sub(300);
        self.sparks.drain(..extra);
    }

    /// Forgets what has faded. Returns whether anything is left to draw.
    pub fn expire(&mut self, length: Duration, now: Instant) -> bool {
        while self.samples.front().is_some_and(|s| now.saturating_duration_since(s.at) >= length) {
            self.samples.pop_front();
        }
        self.sparks.retain(|s| now.saturating_duration_since(s.born).as_secs_f32() < SPARK_LIFE);
        self.samples.len() > 1 || !self.sparks.is_empty()
    }

    /// Draws the trail and returns the area it touched.
    pub fn draw(&self, canvas: &mut Canvas, look: &Look, now: Instant) -> Rect {
        let mut area = Rect::default();
        for s in &self.sparks {
            let t = now.saturating_duration_since(s.born).as_secs_f32();
            let left = 1.0 - ease_out(t / SPARK_LIFE);
            let drag = t * (1.0 - t);
            let (x, y) = (s.x + s.vx * drag, s.y + s.vy * drag + look.half.1 * 6.0 * t * t);
            let r = 0.6 + left;
            canvas.dot(x, y, r, look.color, left * look.opacity, look.mix);
            area = area.union(Rect::new((x - r) as i32 - 2, (y - r) as i32 - 2, 8, 8));
        }
        if self.samples.len() < 2 {
            return area.intersect(canvas.clip);
        }
        let points = self.outline(look, now);
        if points.len() >= 2 {
            area = area.union(match look.style {
                2 => ghosts(canvas, &points, look),
                _ => ribbon(canvas, &thin(points), look),
            });
        }
        area.intersect(canvas.clip)
    }

    /// Each sample with its direction, half width and brightness.
    fn outline(&self, look: &Look, now: Instant) -> Vec<Point> {
        let total: f32 =
            self.samples.iter().zip(self.samples.iter().skip(1)).map(|(a, b)| (b.x - a.x).hypot(b.y - a.y)).sum();
        if total < 0.5 {
            return vec![];
        }
        let n = self.samples.len();
        let mut walked = 0.0;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let s = self.samples[i];
            if i > 0 {
                let p = self.samples[i - 1];
                walked += (s.x - p.x).hypot(s.y - p.y);
            }
            let (a, b) = (self.samples[i.saturating_sub(1)], self.samples[(i + 1).min(n - 1)]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let len = dx.hypot(dy);
            let (nx, ny) = if len > 0.0 { (-dy / len, dx / len) } else { (0.0, 1.0) };
            // 0 at the tail, 1 at the cursor.
            let along = (walked / total).clamp(0.0, 1.0);
            let age = (now.saturating_duration_since(s.at).as_secs_f32() / look.length.as_secs_f32()).min(1.0);
            let left = 1.0 - ease_out(age);
            // As wide as the cursor looks from the direction it is moving in.
            let full = (nx.abs() * look.half.0 + ny.abs() * look.half.1).max(1.0);
            let (half, alpha) = match look.style {
                // The blade comes to a point at the tail and thins out as it fades.
                0 => (full * along.powf(0.8) * left.powf(0.6), along.sqrt() * left),
                _ => (full, along * left),
            };
            out.push(Point { x: s.x, y: s.y, nx, ny, half, alpha });
        }
        out
    }
}

#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
    nx: f32,
    ny: f32,
    half: f32,
    alpha: f32,
}

/// Drops points closer together than can be seen. A cursor coming to rest leaves dozens of them.
fn thin(points: Vec<Point>) -> Vec<Point> {
    let Some(last) = points.last().copied() else { return points };
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for p in &points[..points.len() - 1] {
        if out.last().is_none_or(|o| (p.x - o.x).hypot(p.y - o.y) >= 2.5) {
            out.push(*p);
        }
    }
    out.push(last);
    out
}

/// The area of one piece of ribbon, with `reach` pixels around it.
fn around(a: &Point, b: &Point, reach: f32) -> Rect {
    let (x0, y0) = (a.x.min(b.x) - reach, a.y.min(b.y) - reach);
    let (x1, y1) = (a.x.max(b.x) + reach, a.y.max(b.y) + reach);
    let (x, y) = (x0.floor() as i32, y0.floor() as i32);
    Rect::new(x, y, x1.ceil() as i32 - x, y1.ceil() as i32 - y)
}

fn ribbon(canvas: &mut Canvas, points: &[Point], look: &Look) -> Rect {
    let glow = |half: f32| 3.0 + half * 1.4;
    let reach = |a: &Point, b: &Point| {
        let half = a.half.max(b.half);
        half + 2.0 + if look.glow > 0.0 { glow(half) } else { 0.0 }
    };
    let pieces = || points.iter().zip(&points[1..]);
    let area = pieces()
        .fold(Rect::default(), |area, (a, b)| area.union(around(a, b, reach(a, b))))
        .intersect(canvas.clip);
    if area.empty() {
        return area;
    }

    // Brightness at every pixel, kept apart from the shape so that pieces leave no seams.
    let (w, h) = (area.w as usize, area.h as usize);
    // Each pixel takes its brightness from the nearest piece, which keeps the fade even.
    let mut light = vec![0f32; w * h];
    let mut nearest = vec![f32::MAX; w * h];
    let mut halo = vec![0f32; if look.glow > 0.0 { w * h } else { 0 }];
    for (a, b) in pieces() {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let far = reach(a, b) * reach(a, b);
        let r = around(a, b, reach(a, b)).intersect(area);
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                let (px, py) = (x as f32 + 0.5 - a.x, y as f32 + 0.5 - a.y);
                let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
                let alpha = a.alpha + (b.alpha - a.alpha) * t;
                let i = (y - area.y) as usize * w + (x - area.x) as usize;
                let (ex, ey) = (px - dx * t, py - dy * t);
                let d2 = ex * ex + ey * ey;
                // Past the glow, and well past the shape, there is nothing to light.
                if d2 > far {
                    continue;
                }
                let d = d2.sqrt();
                if d <= nearest[i] {
                    (nearest[i], light[i]) = (d, alpha);
                }
                if look.glow > 0.0 {
                    let half = a.half + (b.half - a.half) * t;
                    let k = (1.0 - (d - half).max(0.0) / glow(half)).max(0.0);
                    halo[i] = halo[i].max(k * k * alpha);
                }
            }
        }
    }
    if look.glow > 0.0 {
        let strength = look.glow * look.opacity * 0.5 * 255.0;
        canvas.each(area, |p, x, y| {
            let k = halo[(y - area.y) as usize * w + (x - area.x) as usize];
            if k > 0.0 {
                *p = look.mix.apply(*p, look.color, (k * strength) as u32);
            }
        });
    }
    // The soft edge first, then (for the blade) a brighter core.
    let layers: &[(f32, f32)] = if look.style == 0 { &[(1.0, 0.6), (0.5, 1.0)] } else { &[(1.0, 0.8)] };
    for &(width, strength) in layers {
        let mut shape: Vec<Command> = Vec::with_capacity(points.len() * 2 + 2);
        let side = |p: &Point, s: f32| [p.x + p.nx * p.half * width * s, p.y + p.ny * p.half * width * s];
        shape.move_to(side(&points[0], 1.0));
        for p in &points[1..] {
            shape.line_to(side(p, 1.0));
        }
        for p in points.iter().rev() {
            shape.line_to(side(p, -1.0));
        }
        shape.close();
        canvas.path(&shape, Fill::NonZero, Transform::IDENTITY, look.color, look.mix, |x, y| {
            if !area.contains(x, y) {
                return 0.0;
            }
            light[(y - area.y) as usize * w + (x - area.x) as usize] * strength * look.opacity
        });
    }
    area
}

fn ghosts(canvas: &mut Canvas, points: &[Point], look: &Look) -> Rect {
    let (hw, hh) = (look.half.0.max(1.0), look.half.1.max(1.0));
    let step = (hw * 1.5).max(4.0);
    let mut area = Rect::default();
    let mut walked = step;
    for (i, p) in points.iter().enumerate() {
        if i > 0 {
            walked += (p.x - points[i - 1].x).hypot(p.y - points[i - 1].y);
        }
        if walked < step {
            continue;
        }
        walked = 0.0;
        let r = Rect::new((p.x - hw).round() as i32, (p.y - hh).round() as i32, (hw * 2.0).ceil() as i32, (hh * 2.0).ceil() as i32);
        let a = (p.alpha * look.opacity * 255.0) as u32;
        canvas.each(r, |px, _, _| *px = look.mix.apply(*px, look.color, a));
        area = area.union(r);
        if look.glow > 0.0 {
            let g = r.inset(-2);
            canvas.each(g, |px, _, _| *px = look.mix.apply(*px, look.color, (a as f32 * look.glow * 0.4) as u32));
            area = area.union(g);
        }
    }
    area
}

/// Where the cursor is drawn, as it travels towards where it really is.
#[derive(Default)]
pub struct Motion {
    pos: Option<(f32, f32)>,
    target: (f32, f32),
    last: Option<Instant>,
    pub trail: Trail,
}

impl Motion {
    pub fn pos(&self) -> Option<(f32, f32)> {
        self.pos
    }

    /// The cursor is gone; the next place it appears will not be animated to.
    pub fn hide(&mut self) {
        self.pos = None;
    }

    /// Jump there with no animation.
    pub fn place(&mut self, x: f32, y: f32) {
        self.pos = Some((x, y));
        self.target = (x, y);
    }

    /// `half` is half the cursor's size, so trails run through its middle.
    pub fn go(&mut self, x: f32, y: f32, half: (f32, f32), animate: bool, s: &Settings, now: Instant) {
        let Some(from) = self.pos else { return self.place(x, y) };
        if self.target == (x, y) {
            return;
        }
        self.target = (x, y);
        if !animate {
            self.pos = Some((x, y));
            self.trail.samples.clear();
            return;
        }
        let mid = |p: (f32, f32)| (p.0 + half.0, p.1 + half.1);
        if s.on(Id::Trail) {
            let (mx, my) = mid(from);
            self.trail.spark(mx, my, s.int(Id::Sparks), half.1.max(4.0), now);
            // Start the trail where the cursor is right now, even after it has been resting.
            let start = now.checked_sub(Duration::from_millis(if s.on(Id::Glide) { 0 } else { 40 })).unwrap_or(now);
            let rested = self.trail.samples.back().is_none_or(|l| (l.x - mx).hypot(l.y - my) > 0.5);
            if rested {
                self.trail.samples.clear();
            }
            match self.trail.samples.back_mut() {
                Some(last) => last.at = last.at.max(start),
                None => self.trail.push(mx, my, start),
            }
        }
        if !s.on(Id::Glide) {
            self.pos = Some((x, y));
            if s.on(Id::Trail) {
                let (mx, my) = mid((x, y));
                self.trail.push(mx, my, now);
            }
        }
        if self.last.is_none() {
            self.last = Some(now);
        }
    }

    /// Move along. Returns true while there is still something to animate.
    pub fn step(&mut self, half: (f32, f32), s: &Settings, now: Instant) -> bool {
        let before = self.last.replace(now).unwrap_or(now);
        let mut moving = false;
        if let Some(pos) = self.pos {
            if pos != self.target {
                // Reaches 95% of the way in the chosen time, whatever the frame rate.
                let tau = s.int(Id::GlideSpeed) as f32 / 3000.0;
                let dt = now.saturating_duration_since(before).as_secs_f32().min(0.1);
                let steps = (dt / 0.004).ceil().max(1.0) as u32;
                let mut p = pos;
                for i in 1..=steps {
                    let k = 1.0 - (-(dt / steps as f32) / tau).exp();
                    p.0 += (self.target.0 - p.0) * k;
                    p.1 += (self.target.1 - p.1) * k;
                    if (self.target.0 - p.0).hypot(self.target.1 - p.1) < 0.4 {
                        p = self.target;
                    }
                    if s.on(Id::Trail) && !self.trail.samples.is_empty() {
                        let at = before + (now.saturating_duration_since(before)).mul_f32(i as f32 / steps as f32);
                        self.trail.push(p.0 + half.0, p.1 + half.1, at);
                    }
                }
                self.pos = Some(p);
                moving = p != self.target;
            }
        }
        if !s.on(Id::Trail) {
            self.trail.clear();
        }
        let trailing = self.trail.expire(Duration::from_millis(s.int(Id::TrailLength) as u64), now);
        if !moving && !trailing {
            self.last = None;
        }
        moving || trailing
    }
}

/// The cursor's rectangle inside a cell at x, y.
pub fn shape_rect(shape: Shape, x: f32, y: f32, cell: (usize, usize), size: i32) -> Rect {
    let (x, y, w, h) = (x.round() as i32, y.round() as i32, cell.0 as i32, cell.1 as i32);
    match shape {
        Shape::Beam => Rect::new(x, y, size.min(w), h),
        Shape::Underline => Rect::new(x, y + h - size.min(h), w, size.min(h)),
        Shape::Block | Shape::Hollow => Rect::new(x, y, w, h),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Beam,
    Block,
    Underline,
    Hollow,
}

/// Half the size of the cursor, and so of what leaves a trail.
pub fn half(shape: Shape, cell: (usize, usize), size: i32) -> (f32, f32) {
    let r = shape_rect(shape, 0.0, 0.0, cell, size);
    (r.w as f32 / 2.0, r.h as f32 / 2.0)
}

/// Draws the cursor. `alpha` is how far through a flash it is, and `text` is the window
/// without any trail, which is where letters under the cursor are looked for.
pub fn draw(canvas: &mut Canvas, text: &[u32], shape: Shape, r: Rect, s: &Settings, alpha: f32) {
    let color = s.color(Id::CursorColor);
    let a = (alpha.clamp(0.0, 1.0) * 255.0) as u32;
    match shape {
        Shape::Hollow => canvas.outline(r, 0, color, a),
        Shape::Block => {
            // Letters under the block turn into the background color.
            let (bg, fg) = (s.color(Id::Background), s.color(Id::Foreground));
            let (lb, lf) = (crate::canvas::luma(bg) as f32, crate::canvas::luma(fg) as f32);
            let w = canvas.w;
            canvas.each(r, |p, x, y| {
                let letter = text.get((y * w + x) as usize).copied().unwrap_or(bg);
                let ink = ((crate::canvas::luma(letter) as f32 - lb) / (lf - lb)).clamp(0.0, 1.0);
                let ink = if ink.is_nan() { 0.0 } else { ink };
                let block = crate::canvas::blend(color, bg, (ink * 255.0) as u32);
                *p = crate::canvas::blend(*p, block, a);
            });
        }
        _ => canvas.tint(r, color, a),
    }
}

/// Milliseconds between flashes.
const FLASH: u64 = 530;

/// How visible a flashing cursor is, and when that next changes.
pub fn blink(s: &Settings, since: Duration) -> (f32, Option<Duration>) {
    let half = FLASH;
    let ms = since.as_millis() as u64;
    match s.int(Id::Blink) {
        0 => (1.0, None),
        1 => {
            let next = Duration::from_millis((ms / half + 1) * half);
            ((ms / half).is_multiple_of(2) as u8 as f32, Some(next - since))
        }
        _ => {
            let phase = ms as f32 / half as f32 * std::f32::consts::PI;
            (0.5 + 0.5 * phase.cos(), Some(Duration::from_millis(33)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Value;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn glides_there_and_then_rests() {
        let (s, t) = (Settings::default(), Instant::now());
        let mut m = Motion::default();
        m.go(10.0, 10.0, (1.0, 10.0), true, &s, t);
        assert_eq!(m.pos(), Some((10.0, 10.0)), "first appearance is not animated");
        m.go(110.0, 10.0, (1.0, 10.0), true, &s, t);
        assert!(m.step((1.0, 10.0), &s, t + ms(16)));
        let x = m.pos().unwrap().0;
        assert!(x > 10.0 && x < 110.0);
        let mut now = t;
        for _ in 0..60 {
            now += ms(16);
            m.step((1.0, 10.0), &s, now);
        }
        assert_eq!(m.pos(), Some((110.0, 10.0)));
        assert!(!m.step((1.0, 10.0), &s, now), "animation must end so Quill can sleep");
    }

    #[test]
    fn frame_rate_does_not_change_the_speed() {
        let s = Settings::default();
        let run = |step: u64| {
            let t = Instant::now();
            let mut m = Motion::default();
            m.place(0.0, 0.0);
            m.go(1000.0, 0.0, (1.0, 10.0), true, &s, t);
            for i in 1..=48 / step {
                m.step((1.0, 10.0), &s, t + ms(i * step));
            }
            m.pos().unwrap().0
        };
        assert!((run(16) - run(4)).abs() < 5.0);
    }

    #[test]
    fn no_animation_when_not_asked() {
        let (s, t) = (Settings::default(), Instant::now());
        let mut m = Motion::default();
        m.place(0.0, 0.0);
        m.go(500.0, 0.0, (1.0, 10.0), false, &s, t);
        assert_eq!(m.pos(), Some((500.0, 0.0)));
        assert!(!m.step((1.0, 10.0), &s, t));
    }

    /// Rows lit up in a column of pixels.
    fn height(buf: &[u32], w: usize, x: usize) -> usize {
        buf.chunks(w).filter(|row| row[x] > 0x202020).count()
    }

    #[test]
    fn the_blade_is_thick_at_the_cursor_and_sharp_at_the_tail() {
        let mut s = Settings::default();
        s.set(Id::TrailGlow, Value::Int(0));
        let t = Instant::now();
        let mut trail = Trail::default();
        trail.push(20.0, 30.0, t);
        trail.push(180.0, 30.0, t + ms(60));
        let mut buf = vec![0x0a0a0a; 200 * 60];
        let mut canvas = Canvas::new(&mut buf, 200, 60);
        let look = Look::new(&s, (1.0, 10.0));
        let area = trail.draw(&mut canvas, &look, t + ms(60));
        let h: Vec<usize> = [40, 100, 170].map(|x| height(&buf, 200, x)).into();
        assert!(h[0] < h[1] && h[1] < h[2] && h[2] >= 10, "{h:?}");
        assert_eq!(height(&buf, 200, 184), 0, "nothing pokes out ahead of the cursor");
        for (i, p) in buf.iter().enumerate() {
            assert!(*p == 0x0a0a0a || area.contains((i % 200) as i32, (i / 200) as i32), "drew outside its area");
        }
    }

    #[test]
    fn every_style_reports_what_it_touched_and_fades_away() {
        for style in 0..3 {
            let mut s = Settings::default();
            s.set(Id::TrailStyle, Value::Int(style));
            s.set(Id::TrailGlow, Value::Int(100));
            s.set(Id::TrailWidth, Value::Int(200));
            let t = Instant::now();
            let mut trail = Trail::default();
            trail.push(150.0, 20.0, t);
            trail.push(60.0, 90.0, t + ms(50));
            trail.spark(100.0, 50.0, 12, 10.0, t);
            let mut buf = vec![0x0a0a0a; 200 * 120];
            let area = trail.draw(&mut Canvas::new(&mut buf, 200, 120), &Look::new(&s, (1.0, 10.0)), t + ms(50));
            assert!(buf.iter().any(|p| *p != 0x0a0a0a));
            for (i, p) in buf.iter().enumerate() {
                assert!(*p == 0x0a0a0a || area.contains((i % 200) as i32, (i / 200) as i32), "style {style}");
            }
            assert!(!trail.expire(ms(260), t + ms(500)));
        }
    }

    #[test]
    fn the_fade_has_no_bands() {
        let mut s = Settings::default();
        s.set(Id::TrailStyle, Value::Int(1));
        s.set(Id::TrailGlow, Value::Int(0));
        let t = Instant::now();
        let mut trail = Trail::default();
        trail.push(10.0, 30.0, t);
        trail.push(290.0, 30.0, t + ms(60));
        let mut buf = vec![0x0a0a0a; 300 * 60];
        trail.draw(&mut Canvas::new(&mut buf, 300, 60), &Look::new(&s, (1.0, 10.0)), t + ms(60));
        let line: Vec<i32> = (12..288).map(|x| (buf[30 * 300 + x] & 255) as i32).collect();
        for pair in line.windows(2) {
            assert!((0..=3).contains(&(pair[1] - pair[0])), "{line:?}");
        }
    }

    #[test]
    fn trail_length_is_bounded() {
        let t = Instant::now();
        let mut trail = Trail::default();
        for i in 0..5000 {
            trail.push((i * 37 % 4000) as f32, (i * 91 % 2000) as f32, t);
        }
        assert!(trail.samples.len() <= 600);
    }

    #[test]
    fn flashing() {
        let mut s = Settings::default();
        s.set(Id::Blink, Value::Int(1));
        assert_eq!(blink(&s, ms(0)).0, 1.0);
        assert_eq!(blink(&s, ms(600)).0, 0.0);
        assert_eq!(blink(&s, ms(0)).1, Some(ms(530)));
        assert_eq!(blink(&s, ms(1100)).0, 1.0);
    }

    #[test]
    fn block_cursor_swaps_the_letter_under_it() {
        let s = Settings::default();
        let mut buf = vec![s.color(Id::Background), s.color(Id::Foreground)];
        // A bright trail behind it must not be mistaken for a letter.
        let text = buf.clone();
        buf[0] = 0xc0c0c0;
        draw(&mut Canvas::new(&mut buf, 2, 1), &text, Shape::Block, Rect::new(0, 0, 2, 1), &s, 1.0);
        assert_eq!(buf[0], 0xffffff);
        assert_eq!(buf[1], s.color(Id::Background));
    }
}
