//! Remembers where Quill's windows were and how big.

use crate::canvas::Rect;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    pub rect: Rect,
    pub maximized: bool,
}

#[derive(Default)]
pub struct Places {
    dir: PathBuf,
    pub main: Option<Place>,
    pub settings: Option<Place>,
    /// Held while this is the only Quill, so that a second one does not open exactly on top.
    lock: Option<File>,
}

impl Places {
    pub fn load(dir: PathBuf) -> Places {
        let text = fs::read_to_string(dir.join("windows")).unwrap_or_default();
        let (main, settings) = parse(&text);
        let lock = fs::create_dir_all(&dir)
            .and_then(|()| File::create(dir.join("lock")))
            .ok()
            .filter(|f| f.try_lock().is_ok());
        Places { dir, main, settings, lock }
    }

    pub fn first(&self) -> bool {
        self.lock.is_some()
    }

    pub fn save(&self) -> std::io::Result<()> {
        write(&self.dir.join("windows"), &format(self.main, self.settings))
    }
}

/// Replaces a file in one step, so that it is never half written.
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

fn format(main: Option<Place>, settings: Option<Place>) -> String {
    let line = |name: &str, p: Option<Place>| {
        p.map_or(String::new(), |p| {
            let r = p.rect;
            format!("{name} {} {} {} {} {}\n", r.x, r.y, r.w, r.h, p.maximized as i32)
        })
    };
    line("main", main) + &line("settings", settings)
}

fn parse(text: &str) -> (Option<Place>, Option<Place>) {
    let find = |name: &str| {
        let line = text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' '))?;
        let n: Vec<i32> = line.split_whitespace().map(|w| w.parse().ok()).collect::<Option<_>>()?;
        let [x, y, w, h, maximized] = n[..] else { return None };
        let sane = (100..=32000).contains(&w) && (100..=32000).contains(&h) && x.abs() < 100_000 && y.abs() < 100_000;
        sane.then_some(Place { rect: Rect::new(x, y, w, h), maximized: maximized == 1 })
    };
    (find("main"), find("settings"))
}

/// Keeps a remembered window reachable, since screens come and go between runs.
pub fn fit(r: Rect, screens: &[Rect]) -> Rect {
    let overlap = |s: &Rect| {
        let o = s.intersect(r);
        o.w as i64 * o.h as i64
    };
    // A window across several screens is fine as long as its whole top edge can be seen.
    let top = Rect::new(r.x, r.y, r.w, 1);
    if screens.iter().map(|s| s.intersect(top)).filter(|o| !o.empty()).map(|o| o.w).sum::<i32>() >= r.w {
        return r;
    }
    let Some(s) = screens.iter().max_by_key(|s| overlap(s)) else { return r };
    let (w, h) = (r.w.min(s.w), r.h.min(s.h));
    // Pulled back onto the screen only as far as needed.
    let x = r.x.clamp(s.x, s.right() - w);
    let y = r.y.clamp(s.y, s.bottom() - h);
    Rect::new(x, y, w, h)
}

/// Beside the main window if there is room, otherwise wherever overlaps it least.
pub fn beside(main: Rect, size: (i32, i32), screens: &[Rect]) -> Rect {
    let (w, h) = size;
    let right = Rect::new(main.right() + 12, main.y, w, h);
    let left = Rect::new(main.x - w - 12, main.y, w, h);
    let free = |r: &Rect| screens.iter().any(|s| r.x >= s.x && r.right() <= s.right() && s.contains(main.x + main.w / 2, main.y + main.h / 2));
    let pick = if !free(&right) && free(&left) { left } else { right };
    let s = screens.iter().copied().find(|s| s.contains(main.x + main.w / 2, main.y + main.h / 2));
    match s.or(screens.first().copied()) {
        Some(s) => {
            let (w, h) = (w.min(s.w), h.min(s.h));
            Rect::new(pick.x.clamp(s.x, s.right() - w), pick.y.clamp(s.y, s.bottom() - h), w, h)
        }
        None => pick,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SCREEN: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn round_trips_and_ignores_nonsense() {
        let p = Some(Place { rect: Rect::new(-20, 45, 900, 500), maximized: true });
        assert_eq!(parse(&format(p, None)), (p, None));
        assert_eq!(parse(&format(p, p)), (p, p));
        for bad in ["", "main", "main 1 2 3", "main 0 0 5 5 0", "main a b c d e", "main 0 0 99999999999 500 0", "mainly 1 2 300 300 0"] {
            assert_eq!(parse(bad), (None, None), "{bad}");
        }
    }

    #[test]
    fn stays_put_when_visible_and_comes_back_when_not() {
        let r = Rect::new(100, 100, 800, 500);
        assert_eq!(fit(r, &[SCREEN]), r);
        let low = Rect::new(500, 900, 800, 500);
        assert_eq!(fit(low, &[SCREEN]), low, "hanging off the bottom is a choice");
        let gone = fit(Rect::new(2500, 300, 800, 500), &[SCREEN]);
        assert_eq!(gone, Rect::new(1120, 300, 800, 500));
        assert_eq!(fit(Rect::new(-700, -300, 800, 500), &[SCREEN]), Rect::new(0, 0, 800, 500));
        assert_eq!(fit(Rect::new(3000, 0, 4000, 3000), &[SCREEN]), SCREEN);
        let two = [SCREEN, Rect::new(1920, 0, 1920, 1080)];
        let across = Rect::new(1500, 10, 800, 500);
        assert_eq!(fit(across, &two), across);
        assert_eq!(fit(r, &[]), r);
    }

    #[test]
    fn settings_open_beside() {
        assert_eq!(beside(Rect::new(0, 50, 1088, 605), (560, 680), &[SCREEN]).x, 1100);
        assert_eq!(beside(Rect::new(800, 50, 1088, 605), (560, 680), &[SCREEN]).x, 228);
        let full = beside(SCREEN, (560, 680), &[SCREEN]);
        assert!(SCREEN.intersect(full) == full);
        let small = Rect::new(0, 0, 400, 300);
        assert_eq!(beside(small, (560, 680), &[small]), small);
    }

    #[test]
    fn only_one_is_first() {
        let dir = std::env::temp_dir().join(format!("quill-place-{}", std::process::id()));
        let mut a = Places::load(dir.clone());
        assert!(a.first());
        assert!(!Places::load(dir.clone()).first());
        a.main = Some(Place { rect: Rect::new(1, 2, 300, 400), maximized: false });
        a.save().unwrap();
        let main = a.main;
        drop(a);
        let b = Places::load(dir.clone());
        assert!(b.first() && b.main == main);
        fs::remove_dir_all(dir).unwrap();
    }
}
