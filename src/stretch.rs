//! Keeps the border off the very edge of a window that is being resized on X11. Some desktops (KDE) fill the new
//! part with copies of the old picture's outermost pixels for a moment, and a border there becomes a thick block.

use crate::canvas::{Canvas, Rect};
use std::time::{Duration, Instant};

/// How long a window sits still before its resize counts as over.
const STILL: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct Stretch {
    /// When it last changed size, if it is being resized.
    at: Option<Instant>,
    /// Quill started it. The desktop has the pointer until it ends, so hearing from the pointer is how we know.
    ours: bool,
}

impl Stretch {
    pub fn start(&mut self, now: Instant) {
        *self = Stretch { at: Some(now), ours: true };
    }

    pub fn resized(&mut self, now: Instant) {
        self.at = Some(now);
    }

    pub fn active(&self) -> bool {
        self.at.is_some()
    }

    fn still(&self, now: Instant) -> bool {
        self.at.is_some_and(|at| now.saturating_duration_since(at) >= STILL)
    }

    /// The pointer is ours again. Returns whether that ended it.
    pub fn pointer(&mut self, now: Instant) -> bool {
        // Moves from just before the desktop took the pointer do not count.
        let over = self.still(now);
        if over {
            *self = Stretch::default();
        }
        over
    }

    /// Ends a resize that the desktop started, once it has been still. Returns whether it did.
    pub fn tick(&mut self, now: Instant) -> bool {
        !self.ours && self.pointer(now)
    }

    /// When to call `tick`.
    pub fn wake(&self) -> Option<Instant> {
        self.at.filter(|_| !self.ours).map(|at| at + STILL)
    }
}

/// Moves a border one pixel inward. Returns the areas it drew on.
pub fn inset(canvas: &mut Canvas, w: i32, h: i32, border: i32, color: u32, around: u32) -> [Rect; 4] {
    for (i, c) in std::iter::once(around).chain((0..border).map(|_| color)).enumerate() {
        for r in ring(w, h, i as i32, 1) {
            canvas.fill(r, c);
        }
    }
    ring(w, h, 0, border + 1)
}

/// The four sides of a frame this far in and this thick.
fn ring(w: i32, h: i32, at: i32, thick: i32) -> [Rect; 4] {
    let all = Rect::new(0, 0, w, h);
    let (iw, ih) = (w - 2 * at, h - 2 * at);
    [
        Rect::new(at, at, iw, thick),
        Rect::new(at, h - at - thick, iw, thick),
        Rect::new(at, at, thick, ih),
        Rect::new(w - at - thick, at, thick, ih),
    ]
    .map(|r| if iw <= 0 || ih <= 0 { Rect::default() } else { r.intersect(all) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outermost_pixels_are_never_the_border_and_only_reported_areas_change() {
        for (w, h) in [(40, 30), (1, 1), (2, 5), (3, 3), (30, 2)] {
            for border in [1, 2, 12] {
                let mut buf = vec![7; (w * h) as usize];
                let areas = inset(&mut Canvas::new(&mut buf, w as usize, h as usize), w, h, border, 9, 5);
                for (i, p) in buf.iter().enumerate() {
                    let (x, y) = (i as i32 % w, i as i32 / w);
                    let edge = x == 0 || y == 0 || x == w - 1 || y == h - 1;
                    assert!(!edge || *p == 5, "{w}x{h} at {x},{y}");
                    assert!(*p == 7 || areas.iter().any(|r| r.contains(x, y)), "{w}x{h} drew outside");
                }
                if (w, h, border) == (40, 30, 2) {
                    assert_eq!([buf[40 * 15 + 1], buf[40 * 15 + 2], buf[40 * 15 + 3]], [9, 9, 7]);
                }
            }
        }
    }

    #[test]
    fn ends_when_the_pointer_is_back_or_the_desktop_is_done() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut s = Stretch::default();
        assert!(!s.active() && !s.tick(ms(0)) && s.wake().is_none());
        s.start(t);
        assert!(!s.pointer(ms(20)), "a late move does not end it");
        s.resized(ms(300));
        assert!(!s.tick(ms(5000)) && s.wake().is_none() && s.active(), "holding still with the button down");
        assert!(s.pointer(ms(5001)) && !s.active());
        s.resized(ms(6000));
        assert_eq!(s.wake(), Some(ms(6500)));
        assert!(!s.tick(ms(6400)) && s.tick(ms(6500)) && !s.active() && s.wake().is_none(), "so Quill can sleep");
    }
}
