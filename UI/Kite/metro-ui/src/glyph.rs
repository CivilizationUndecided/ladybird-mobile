//! Our own monoline glyphs for app-bar buttons: 24 dp box centred on
//! `(cx, cy)`, `GLYPH_STROKE` lines with butt/square caps. Each is a
//! [`Glyph`] so it can be passed to `round_button` / [`crate::AppBar`].

use tiny_skia::{LineCap, PathBuilder, Transform};

use crate::{theme::size::GLYPH_STROKE, Canvas, Color};

/// Draws a 24 dp glyph centred at `(cx, cy)` in a colour.
pub type Glyph = fn(&mut Canvas, f32, f32, Color);

fn strokes(c: &mut Canvas, cx: f32, cy: f32, col: Color, cap: LineCap, f: impl FnOnce(&mut PathBuilder)) {
    let mut pb = PathBuilder::new();
    f(&mut pb);
    if let Some(p) = pb.finish() {
        c.stroke_path_cap(&p, GLYPH_STROKE, col, cap, Transform::from_translate(cx, cy));
    }
}

pub fn add(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(-8.0, 0.0);
        p.line_to(8.0, 0.0);
        p.move_to(0.0, -8.0);
        p.line_to(0.0, 8.0);
    });
}

pub fn close(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(-6.5, -6.5);
        p.line_to(6.5, 6.5);
        p.move_to(6.5, -6.5);
        p.line_to(-6.5, 6.5);
    });
}

pub fn check(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Square, |p| {
        p.move_to(-7.5, 0.5);
        p.line_to(-2.5, 5.5);
        p.line_to(7.5, -5.5);
    });
}

/// Arrow pointing left (back).
pub fn back(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(8.0, 0.0);
        p.line_to(-7.5, 0.0);
        p.move_to(-1.0, -6.5);
        p.line_to(-7.5, 0.0);
        p.line_to(-1.0, 6.5);
    });
}

/// Circular arrow (refresh / reset): a ring open at the top right, ending
/// in a solid arrowhead that carries on clockwise into the gap.
pub fn refresh(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    let r = 7.5f32;
    // Clockwise (screen y down) from the right round to the top.
    let start = -10f32.to_radians();
    let end = 250f32.to_radians();
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        let steps = 32;
        for i in 0..=steps {
            let a = start + (end - start) * i as f32 / steps as f32;
            let (x, y) = (r * a.cos(), r * a.sin());
            if i == 0 {
                p.move_to(x, y);
            } else {
                p.line_to(x, y);
            }
        }
    });
    // The head: its base centred on the arc's end, across the stroke; its tip
    // ahead along the arc's clockwise tangent.
    let (ex, ey) = (cx + r * end.cos(), cy + r * end.sin());
    let (tx, ty) = (-end.sin(), end.cos());
    let (nx, ny) = (end.cos(), end.sin());
    let (length, half) = (5.5, 3.75);
    let mut pb = PathBuilder::new();
    pb.move_to(ex + tx * length, ey + ty * length);
    pb.line_to(ex + nx * half, ey + ny * half);
    pb.line_to(ex - nx * half, ey - ny * half);
    pb.close();
    if let Some(p) = pb.finish() {
        c.fill_path(&p, col);
    }
}

/// Mirror left/right: two arrows apart from a centre line.
pub fn flip_h(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(0.0, -8.0);
        p.line_to(0.0, 8.0);
        p.move_to(-3.0, -5.0);
        p.line_to(-8.5, 0.0);
        p.line_to(-3.0, 5.0);
        p.move_to(3.0, -5.0);
        p.line_to(8.5, 0.0);
        p.line_to(3.0, 5.0);
    });
}

/// Mirror up/down.
pub fn flip_v(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(-8.0, 0.0);
        p.line_to(8.0, 0.0);
        p.move_to(-5.0, -3.0);
        p.line_to(0.0, -8.5);
        p.line_to(5.0, -3.0);
        p.move_to(-5.0, 3.0);
        p.line_to(0.0, 8.5);
        p.line_to(5.0, 3.0);
    });
}

pub fn search(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    c.translated(cx, cy, |c| c.stroke_circle(-2.0, -2.0, 5.5, GLYPH_STROKE, col));
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(2.0, 2.0);
        p.line_to(8.0, 8.0);
    });
}

/// The "..." of the app bar (three dots, 4 dp apart).
pub fn more(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    for i in -1..=1 {
        c.fill_rect(crate::Rect::new(cx + i as f32 * 6.0 - 1.5, cy - 1.5, 3.0, 3.0), col);
    }
}

/// Bin (delete).
pub fn delete(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(-8.0, -5.5);
        p.line_to(8.0, -5.5);
        p.move_to(-3.0, -5.5);
        p.line_to(-3.0, -8.5);
        p.line_to(3.0, -8.5);
        p.line_to(3.0, -5.5);
        p.move_to(-6.0, -5.5);
        p.line_to(-5.0, 8.5);
        p.line_to(5.0, 8.5);
        p.line_to(6.0, -5.5);
        p.move_to(-1.75, -2.0);
        p.line_to(-1.75, 5.0);
        p.move_to(1.75, -2.0);
        p.line_to(1.75, 5.0);
    });
}

/// Lower-case "i" (details).
pub fn info(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(0.0, -2.5);
        p.line_to(0.0, 8.0);
        p.move_to(-3.0, -2.5);
        p.line_to(0.0, -2.5);
        p.move_to(-3.0, 8.0);
        p.line_to(3.0, 8.0);
    });
    c.fill_rect(crate::Rect::new(cx - 1.25, cy - 8.5, 2.5, 2.5), col);
}

/// Three linked dots (share).
pub fn share(c: &mut Canvas, cx: f32, cy: f32, col: Color) {
    strokes(c, cx, cy, col, LineCap::Butt, |p| {
        p.move_to(-4.5, -1.2);
        p.line_to(3.5, -5.3);
        p.move_to(-4.5, 1.2);
        p.line_to(3.5, 5.3);
    });
    for (x, y) in [(-6.5, 0.0), (5.5, -6.5), (5.5, 6.5)] {
        c.stroke_circle(cx + x, cy + y, 2.5, crate::theme::size::GLYPH_STROKE, col);
    }
}

#[cfg(test)]
mod tests {
    /// `METRO_GLYPH_PNG=<path> cargo test glyph_png`: the refresh and close glyphs in round buttons, at 3x.
    #[test]
    fn glyph_png() {
        let Some(path) = std::env::var_os("METRO_GLYPH_PNG") else { return };
        let mut pm = tiny_skia::Pixmap::new(360, 180).unwrap();
        pm.fill(tiny_skia::Color::BLACK);
        {
            let mut c = crate::Canvas::on_pixmap(&mut pm, 3.0, false);
            crate::controls::round_button(&mut c, 30.0, 30.0, false, super::refresh);
            crate::controls::round_button(&mut c, 90.0, 30.0, true, super::refresh);
        }
        pm.save_png(path).unwrap();
    }
}
