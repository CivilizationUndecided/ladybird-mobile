//! Drawing in logical pixels over a pixel buffer (the window's shared-memory
//! buffer, or an off-screen pixmap). Mirrors the parts of kite's `Canvas`
//! the Metro controls use, so the controls are the same code.
//!
//! Wayland's ARGB8888 is BGRA in memory while tiny-skia paints RGBA: a
//! canvas made with `bgra = true` hands every colour to tiny-skia with red
//! and blue swapped, so nothing is converted afterwards.

use tiny_skia::{FillRule, FilterQuality, LineCap, Paint, Path, PathBuilder, Pixmap, PixmapMut, PixmapPaint, Shader, Stroke, Transform};

use crate::{
    text::{self, FontMetrics, FontWeight},
    Color, Rect,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// How to draw a line of text with [`Canvas::text_styled`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub color: Color,
    pub weight: FontWeight,
    pub align: TextAlign,
    /// Truncate with an ellipsis to fit this many logical pixels.
    pub max_width: Option<f32>,
}

impl TextStyle {
    pub const fn new(size: f32, color: Color) -> Self {
        Self { size, color, weight: FontWeight::Regular, align: TextAlign::Left, max_width: None }
    }
    pub const fn weight(self, weight: FontWeight) -> Self {
        Self { weight, ..self }
    }
    pub const fn align(self, align: TextAlign) -> Self {
        Self { align, ..self }
    }
    pub const fn max_width(self, max_width: f32) -> Self {
        Self { max_width: Some(max_width), ..self }
    }
    pub const fn color(self, color: Color) -> Self {
        Self { color, ..self }
    }
}

/// Decoded picture pixels (photos, thumbnails) for [`Canvas::image`].
/// Held premultiplied RGBA; swapped once to the pixel order of the first
/// canvas that draws it (Wayland buffers are BGRA), so drawing never
/// converts again.
pub struct Image {
    px: std::cell::RefCell<Pixmap>,
    bgra: std::cell::Cell<bool>,
    opaque: bool,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({}x{})", self.width(), self.height())
    }
}

impl Image {
    /// From straight-alpha RGBA rows (`w * h * 4` bytes).
    pub fn from_rgba(w: u32, h: u32, mut data: Vec<u8>) -> Option<Image> {
        if data.len() != w as usize * h as usize * 4 {
            return None;
        }
        let mut opaque = true;
        for px in data.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a != 255 {
                opaque = false;
                for v in &mut px[..3] {
                    *v = ((*v as u32 * a + 127) / 255) as u8;
                }
            }
        }
        let px = Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(w, h)?)?;
        Some(Image { px: std::cell::RefCell::new(px), bgra: std::cell::Cell::new(false), opaque })
    }

    pub fn width(&self) -> u32 {
        self.px.borrow().width()
    }

    pub fn height(&self) -> u32 {
        self.px.borrow().height()
    }

    /// Bytes held.
    pub fn bytes(&self) -> usize {
        self.px.borrow().data().len()
    }

    fn ensure_order(&self, bgra: bool) {
        if self.bgra.get() != bgra {
            for p in self.px.borrow_mut().data_mut().chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            self.bgra.set(bgra);
        }
    }
}

pub struct Canvas<'a> {
    pm: PixmapMut<'a>,
    scale: f32,
    bgra: bool,
    /// Translation in logical pixels applied to everything drawn.
    dx: f32,
    dy: f32,
}

impl<'a> Canvas<'a> {
    /// Over `data` (`width` x `height` device pixels, 4 bytes each).
    pub fn new(data: &'a mut [u8], width: u32, height: u32, scale: f32, bgra: bool) -> Option<Self> {
        Some(Canvas { pm: PixmapMut::from_bytes(data, width, height)?, scale, bgra, dx: 0.0, dy: 0.0 })
    }

    pub fn on_pixmap(pixmap: &'a mut Pixmap, scale: f32, bgra: bool) -> Self {
        Canvas { pm: pixmap.as_mut(), scale, bgra, dx: 0.0, dy: 0.0 }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Size in logical pixels.
    pub fn size(&self) -> (f32, f32) {
        (self.pm.width() as f32 / self.scale, self.pm.height() as f32 / self.scale)
    }

    pub fn is_bgra(&self) -> bool {
        self.bgra
    }

    pub fn offset(&self) -> (f32, f32) {
        (self.dx, self.dy)
    }

    /// Draw with everything moved by `(dx, dy)` logical pixels.
    pub fn translated<T>(&mut self, dx: f32, dy: f32, f: impl FnOnce(&mut Canvas<'a>) -> T) -> T {
        let saved = (self.dx, self.dy);
        self.dx += dx;
        self.dy += dy;
        let r = f(self);
        (self.dx, self.dy) = saved;
        r
    }

    fn transform(&self) -> Transform {
        Transform::from_row(self.scale, 0.0, 0.0, self.scale, self.dx * self.scale, self.dy * self.scale)
    }

    fn skia(&self, c: Color) -> tiny_skia::Color {
        if self.bgra {
            tiny_skia::Color::from_rgba8(c.b, c.g, c.r, c.a)
        } else {
            tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
        }
    }

    fn paint(&self, c: Color) -> Paint<'static> {
        Paint { shader: Shader::SolidColor(self.skia(c)), anti_alias: true, ..Paint::default() }
    }

    fn opaque_px(&self, c: Color) -> [u8; 4] {
        if self.bgra {
            [c.b, c.g, c.r, 255]
        } else {
            [c.r, c.g, c.b, 255]
        }
    }

    // ------------------------------------------------------------------
    // Fills

    /// Replace every pixel with `color`.
    pub fn clear(&mut self, color: Color) {
        let c = self.skia(color);
        self.pm.fill(c);
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        if color.a == 0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        if color.a == 255 {
            return self.solid(rect, color);
        }
        if let Some(r) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w, rect.h) {
            let (p, ts) = (self.paint(color), self.transform());
            self.pm.fill_rect(r, &p, ts, None);
        }
    }

    /// Opaque rectangle straight into the pixels, edges on whole device
    /// pixels (Metro is square; this is the hot path for everything flat).
    fn solid(&mut self, r: Rect, c: Color) {
        let s = self.scale;
        let (pw, ph) = (self.pm.width() as i32, self.pm.height() as i32);
        let x0 = (((r.x + self.dx) * s).round() as i32).clamp(0, pw);
        let x1 = (((r.x + r.w + self.dx) * s).round() as i32).clamp(0, pw);
        let y0 = (((r.y + self.dy) * s).round() as i32).clamp(0, ph);
        let y1 = (((r.y + r.h + self.dy) * s).round() as i32).clamp(0, ph);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let px = self.opaque_px(c);
        let stride = pw as usize * 4;
        let data = self.pm.data_mut();
        let first = y0 as usize * stride + x0 as usize * 4;
        let len = (x1 - x0) as usize * 4;
        for chunk in data[first..first + len].chunks_exact_mut(4) {
            chunk.copy_from_slice(&px);
        }
        for row in (y0 + 1)..y1 {
            let at = row as usize * stride + x0 as usize * 4;
            data.copy_within(first..first + len, at);
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        if let Some(path) = PathBuilder::from_circle(cx, cy, radius.max(0.01)) {
            self.fill_path(&path, color);
        }
    }

    pub fn fill_path(&mut self, path: &Path, color: Color) {
        self.fill_path_transformed(path, color, Transform::identity());
    }

    /// Fill `path` after applying `local` (logical pixels), e.g. a rotation.
    pub fn fill_path_transformed(&mut self, path: &Path, color: Color, local: Transform) {
        let (p, ts) = (self.paint(color), local.post_concat(self.transform()));
        self.pm.fill_path(path, &p, FillRule::Winding, ts, None);
    }

    // ------------------------------------------------------------------
    // Strokes

    /// Circle outline centred on the radius.
    pub fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, width: f32, color: Color) {
        if let Some(path) = PathBuilder::from_circle(cx, cy, radius.max(0.01)) {
            self.stroke_path(&path, width, color);
        }
    }

    /// Straight line with round caps.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: Color) {
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(path) = pb.finish() {
            self.stroke_path(&path, width, color);
        }
    }

    /// Stroke with round caps and joins.
    pub fn stroke_path(&mut self, path: &Path, width: f32, color: Color) {
        self.stroke_path_cap(path, width, color, LineCap::Round, Transform::identity());
    }

    /// Stroke with the given caps (Metro glyphs: butt or square), after `local`.
    pub fn stroke_path_cap(&mut self, path: &Path, width: f32, color: Color, cap: LineCap, local: Transform) {
        let join = if cap == LineCap::Round { tiny_skia::LineJoin::Round } else { tiny_skia::LineJoin::Miter };
        let stroke = Stroke { width, line_cap: cap, line_join: join, ..Stroke::default() };
        let (p, ts) = (self.paint(color), local.post_concat(self.transform()));
        self.pm.stroke_path(path, &p, &stroke, ts, None);
    }

    /// Connected line through `points` (round joins).
    pub fn polyline(&mut self, points: &[(f32, f32)], width: f32, color: Color) {
        let mut pb = PathBuilder::new();
        for (i, (x, y)) in points.iter().enumerate() {
            if i == 0 {
                pb.move_to(*x, *y);
            } else {
                pb.line_to(*x, *y);
            }
        }
        if let Some(path) = pb.finish() {
            self.stroke_path(&path, width, color);
        }
    }

    // ------------------------------------------------------------------
    // Layers

    /// Composite `layer` (same pixel order and scale as this canvas) with
    /// its left edge at logical `x`, squashed horizontally by `scale_x`
    /// about its left edge, at `opacity`. Used for page transitions.
    pub fn draw_layer(&mut self, layer: &Pixmap, x: f32, y: f32, scale_x: f32, opacity: f32) {
        let ts = Transform::from_row(scale_x, 0.0, 0.0, 1.0, (x + self.dx) * self.scale, (y + self.dy) * self.scale);
        let quality = if (scale_x - 1.0).abs() < 1e-3 { FilterQuality::Nearest } else { FilterQuality::Bilinear };
        let paint = PixmapPaint { opacity: opacity.clamp(0.0, 1.0), quality, ..PixmapPaint::default() };
        self.pm.draw_pixmap(0, 0, layer.as_ref(), &paint, ts, None);
    }

    /// Draw `img` into `dst` (logical px), scaled to fit it exactly. When
    /// `dst` is the image's size in device pixels it is copied row by row
    /// (opaque images), otherwise filtered bilinearly.
    pub fn image(&mut self, img: &Image, dst: Rect) {
        img.ensure_order(self.bgra);
        let s = self.scale;
        let x0 = ((dst.x + self.dx) * s).round() as i32;
        let y0 = ((dst.y + self.dy) * s).round() as i32;
        let (dw, dh) = ((dst.w * s).round() as i32, (dst.h * s).round() as i32);
        let px = img.px.borrow();
        let (iw, ih) = (px.width() as i32, px.height() as i32);
        if dw <= 0 || dh <= 0 || iw == 0 || ih == 0 {
            return;
        }
        if img.opaque && dw == iw && dh == ih {
            let (pw, ph) = (self.pm.width() as i32, self.pm.height() as i32);
            let cx0 = x0.max(0);
            let cx1 = (x0 + iw).min(pw);
            let cy0 = y0.max(0);
            let cy1 = (y0 + ih).min(ph);
            if cx1 <= cx0 || cy1 <= cy0 {
                return;
            }
            let src = px.data();
            let dstd = self.pm.data_mut();
            let row = (cx1 - cx0) as usize * 4;
            for y in cy0..cy1 {
                let si = ((y - y0) * iw + (cx0 - x0)) as usize * 4;
                let di = (y * pw + cx0) as usize * 4;
                dstd[di..di + row].copy_from_slice(&src[si..si + row]);
            }
            return;
        }
        let ts = Transform::from_row(dw as f32 / iw as f32, 0.0, 0.0, dh as f32 / ih as f32, x0 as f32, y0 as f32);
        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
        self.pm.draw_pixmap(0, 0, px.as_ref(), &paint, ts, None);
    }

    // ------------------------------------------------------------------
    // Text

    /// Width in logical pixels of `text` at `size` and `weight`.
    pub fn text_width_styled(&self, text: &str, size: f32, weight: FontWeight) -> f32 {
        text::width(text, size, weight)
    }

    pub fn text_width(&self, text: &str, size: f32) -> f32 {
        text::width(text, size, FontWeight::Regular)
    }

    pub fn font_metrics(&self, size: f32, weight: FontWeight) -> FontMetrics {
        text::metrics(size, weight)
    }

    /// One line of text; `y` is the vertical centre of the capitals.
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, color: Color, align: TextAlign) {
        self.text_styled(text, x, y, TextStyle::new(size, color).align(align));
    }

    /// One line with weight, alignment and optional ellipsis; `y` is the
    /// vertical centre of the capitals. Returns the drawn width.
    pub fn text_styled(&mut self, text: &str, x: f32, y: f32, style: TextStyle) -> f32 {
        let cap = text::metrics(style.size, style.weight).cap_height;
        self.text_baseline(text, x, y + cap / 2.0, style)
    }

    /// Like [`Canvas::text_styled`] but `y` is the baseline.
    pub fn text_baseline(&mut self, text: &str, x: f32, baseline: f32, style: TextStyle) -> f32 {
        let text = match style.max_width {
            Some(max) => text::ellipsize(text, style.size, style.weight, max),
            None => std::borrow::Cow::Borrowed(text),
        };
        let s = self.scale;
        let px = style.size * s;
        text::LAYOUT.with(|buf| {
            let mut glyphs = buf.borrow_mut();
            let width = text::layout(&text, px, style.weight, &mut glyphs);
            let left = (x + self.dx) * s
                - match style.align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => width / 2.0,
                    TextAlign::Right => width,
                };
            let base = ((baseline + self.dy) * s).round() as i32;
            self.draw_glyphs(&glyphs, left, base, style.color);
            width / s
        })
    }

    /// Word-wrapped text; first line's capitals centred on `y`. At most
    /// `max_lines` lines (the last ellipsized if text remains). Returns the
    /// number of lines drawn.
    pub fn text_wrapped(&mut self, text: &str, x: f32, y: f32, max_width: f32, max_lines: usize, style: TextStyle) -> usize {
        let lines = text::wrap(text, style.size, style.weight, max_width);
        let line_h = text::metrics(style.size, style.weight).line_height;
        let n = lines.len().min(max_lines);
        let style = TextStyle { max_width: Some(max_width), ..style };
        for (i, line) in lines.iter().take(n).enumerate() {
            let y = y + i as f32 * line_h;
            if i + 1 == n && lines.len() > n {
                self.text_styled(&format!("{line}\u{2026}"), x, y, style);
            } else {
                self.text_styled(line, x, y, style);
            }
        }
        n
    }

    fn draw_glyphs(&mut self, glyphs: &[text::Placed], left: f32, base: i32, color: Color) {
        if color.a == 0 {
            return;
        }
        let (pw, ph) = (self.pm.width() as i32, self.pm.height() as i32);
        let (r, b) = if self.bgra { (color.b, color.r) } else { (color.r, color.b) };
        let ca = color.a as u32;
        let mut lut = [[0u32; 4]; 256];
        for (cov, e) in lut.iter_mut().enumerate() {
            let a = (cov as u32 * ca + 127) / 255;
            *e = [(r as u32 * a + 127) / 255, (color.g as u32 * a + 127) / 255, (b as u32 * a + 127) / 255, a];
        }
        let data = self.pm.data_mut();
        for g in glyphs {
            let Some(bmp) = text::bitmap(g.key) else { continue };
            if bmp.width == 0 {
                continue;
            }
            let gx = (left + g.x).round() as i32 + bmp.left;
            let gy = base + bmp.top;
            let (bw, bh) = (bmp.width as i32, bmp.height as i32);
            let col0 = (-gx).max(0);
            let col1 = (pw - gx).min(bw);
            let row0 = (-gy).max(0);
            let row1 = (ph - gy).min(bh);
            if col0 >= col1 || row0 >= row1 {
                continue;
            }
            for row in row0..row1 {
                let cov_row = &bmp.coverage[(row * bw + col0) as usize..(row * bw + col1) as usize];
                let start = (((gy + row) * pw + gx + col0) * 4) as usize;
                let dst = &mut data[start..start + cov_row.len() * 4];
                for (px, &cov) in dst.chunks_exact_mut(4).zip(cov_row) {
                    if cov == 0 {
                        continue;
                    }
                    let [sr, sg, sb, sa] = lut[cov as usize];
                    if sa == 255 {
                        px.copy_from_slice(&[sr as u8, sg as u8, sb as u8, 255]);
                        continue;
                    }
                    let inv = 255 - sa;
                    px[0] = (sr + (px[0] as u32 * inv + 127) / 255) as u8;
                    px[1] = (sg + (px[1] as u32 * inv + 127) / 255) as u8;
                    px[2] = (sb + (px[2] as u32 * inv + 127) / 255) as u8;
                    px[3] = (sa + (px[3] as u32 * inv + 127) / 255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_copies_at_device_size_and_swaps_once() {
        // 2 x 1 image: red, green.
        let img = Image::from_rgba(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
        let mut pm = Pixmap::new(4, 2).unwrap();
        {
            let mut c = Canvas::on_pixmap(&mut pm, 2.0, true);
            c.image(&img, Rect::new(0.5, 0.5, 1.0, 0.5));
        }
        // BGRA canvas: red lands as (0, 0, 255).
        let px = |x: usize, y: usize| pm.data()[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4].to_vec();
        assert_eq!(px(1, 1), vec![0, 0, 255, 255]);
        assert_eq!(px(2, 1), vec![0, 255, 0, 255]);
        assert_eq!(px(0, 0), vec![0, 0, 0, 0]);
        // Scaled draw onto an RGBA canvas converts back.
        let mut pm2 = Pixmap::new(4, 2).unwrap();
        let mut c = Canvas::on_pixmap(&mut pm2, 1.0, false);
        c.image(&img, Rect::new(0.0, 0.0, 4.0, 2.0));
        assert_eq!(&pm2.data()[..4], &[255, 0, 0, 255]);
    }
}
