//! The feather, drawn straight from assets/logo.svg.

use crate::canvas::{part, Canvas, Mix, Rect};
use std::sync::OnceLock;
use swash::zeno::{Cap, Command, Fill, PathBuilder, PathData, Stroke, Transform};

const SVG: &str = include_str!("../assets/logo.svg");
/// The curve down the middle, from the nib to the tip, in the logo's 512x512 space.
const SPINE: [(f32, f32); 4] = [(60.0, 474.0), (128.0, 338.0), (226.0, 196.0), (446.0, 44.0)];

/// Upper vane, lower vane, shaft.
fn paths() -> &'static [Vec<Command>] {
    static PATHS: OnceLock<Vec<Vec<Command>>> = OnceLock::new();
    PATHS.get_or_init(|| {
        SVG.split(" d=\"").skip(1).filter_map(|s| s.split('"').next()).map(|d| d.commands().collect()).collect()
    })
}

/// Maps logo space so that the nib lands on x, y at this size.
pub fn nib_at(x: f32, y: f32, size: f32) -> Transform {
    let s = size / 512.0;
    Transform::translation(-SPINE[0].0, -SPINE[0].1).then_scale(s, s).then_translate(x, y)
}

/// Where the nib is when the logo is centered on cx, cy.
pub fn nib_when_centered(cx: f32, cy: f32, size: f32) -> (f32, f32) {
    let s = size / 512.0;
    (cx + (SPINE[0].0 - 256.0) * s, cy + (SPINE[0].1 - 256.0) * s)
}

pub fn centered(cx: f32, cy: f32, size: f32) -> Transform {
    let (x, y) = nib_when_centered(cx, cy, size);
    nib_at(x, y, size)
}

pub fn draw(canvas: &mut Canvas, at: Transform, color: u32, alpha: f32) -> Rect {
    paths().iter().fold(Rect::default(), |area, path| {
        area.union(canvas.path(path, Fill::NonZero, at, color, Mix::Over, |_, _| alpha))
    })
}

/// Draws the feather partly: first the shaft is written, then the vanes grow along it.
pub fn draw_growing(canvas: &mut Canvas, at: Transform, color: u32, shaft: f32, vanes: f32) -> Rect {
    let mut area = Rect::default();
    let [a, b, c, d] = SPINE;
    if shaft > 0.0 && shaft < 1.0 {
        let mut curve: Vec<Command> = Vec::new();
        curve.move_to([a.0, a.1]).curve_to([b.0, b.1], [c.0, c.1], [d.0, d.1]);
        let length = swash::zeno::length(&curve, None);
        let dashes = [length * shaft, length * 2.0];
        let mut stroke = Stroke::new(11.0);
        stroke.cap(Cap::Round).dash(&dashes, 0.0);
        area = canvas.path(&curve, stroke, at, color, Mix::Over, |_, _| 1.0);
    } else if shaft >= 1.0 {
        area = canvas.path(&paths()[2], Fill::NonZero, at, color, Mix::Over, |_, _| 1.0);
    }
    if vanes <= 0.0 {
        return area;
    }
    // Fade each pixel in as the growth passes it.
    let Some(back) = at.invert() else { return area };
    let (dx, dy) = (d.0 - a.0, d.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let shade = |x: i32, y: i32| {
        let p = back.transform_point([x as f32 + 0.5, y as f32 + 0.5].into());
        let along = ((p.x - a.0) * dx + (p.y - a.1) * dy) / len2;
        1.0 - part(along, vanes * 1.25 - 0.25, vanes * 1.25)
    };
    for path in &paths()[..2] {
        area = area.union(canvas.path(path, Fill::NonZero, at, color, Mix::Over, shade));
    }
    area
}

/// White feather on a rounded black square, as RGBA.
pub fn icon(size: usize) -> Vec<u8> {
    let full = Rect::new(0, 0, size as i32, size as i32);
    let mid = size as f32 / 2.0;
    let mut shape = vec![0; size * size];
    Canvas::new(&mut shape, size, size).round(full, size as i32 * 22 / 100, 0xffffff, 255);
    let mut feather = vec![0x0a0a0a; size * size];
    draw(&mut Canvas::new(&mut feather, size, size), centered(mid, mid, size as f32 * 0.82), 0xffffff, 1.0);
    feather
        .iter()
        .zip(&shape)
        .flat_map(|(p, a)| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, *a as u8])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_has_the_three_parts() {
        assert_eq!(paths().len(), 3);
        for path in paths() {
            let b = swash::zeno::bounds(path, Fill::NonZero, None);
            assert!(b.min.x >= 0.0 && b.min.y >= 0.0 && b.max.x <= 512.0 && b.max.y <= 512.0);
            assert!(b.width() > 100.0);
        }
    }

    #[test]
    fn growing_draws_nothing_then_everything() {
        let count = |shaft, vanes| {
            let mut buf = vec![0u32; 100 * 100];
            draw_growing(&mut Canvas::new(&mut buf, 100, 100), centered(50.0, 50.0, 100.0), 0xffffff, shaft, vanes);
            buf.iter().filter(|p| **p > 0x808080).count()
        };
        assert_eq!(count(0.0, 0.0), 0);
        assert!(count(0.5, 0.0) < count(1.0, 0.0));
        assert!(count(1.0, 0.0) < count(1.0, 0.5));
        let mut whole = vec![0u32; 100 * 100];
        draw(&mut Canvas::new(&mut whole, 100, 100), centered(50.0, 50.0, 100.0), 0xffffff, 1.0);
        assert!(count(1.0, 1.0).abs_diff(whole.iter().filter(|p| **p > 0x808080).count()) < 10);
    }
}
