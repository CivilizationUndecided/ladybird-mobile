//! Text: Noto Sans in four weights (Light for large Metro type), a short
//! fallback chain, a per-thread glyph cache and single-line layout with
//! kerning. Same fonts, metrics and placement rules as kite's `ui::text`, so
//! app text looks exactly like the shell's.
//!
//! Everything here is in the unit the caller passes (`size` and results
//! share it); the canvas passes physical pixels.

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, OnceLock},
};

/// Font weight. Falls back to the nearest available face when missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FontWeight {
    #[default]
    Regular,
    Medium,
    Bold,
    /// The Metro weight for large text.
    Light,
}

impl FontWeight {
    fn index(self) -> usize {
        match self {
            FontWeight::Regular => 0,
            FontWeight::Medium => 1,
            FontWeight::Bold => 2,
            FontWeight::Light => 3,
        }
    }
}

/// Vertical metrics of the font at one size.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub line_height: f32,
    /// Height of a capital letter above the baseline.
    pub cap_height: f32,
    pub x_height: f32,
}

impl FontMetrics {
    fn scaled(self, k: f32) -> Self {
        Self {
            ascent: self.ascent * k,
            descent: self.descent * k,
            line_gap: self.line_gap * k,
            line_height: self.line_height * k,
            cap_height: self.cap_height * k,
            x_height: self.x_height * k,
        }
    }
}

const WEIGHT_FILES: [&[&str]; 4] = [
    &[
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    ],
    &["/usr/share/fonts/noto/NotoSans-Medium.ttf", "/usr/share/fonts/truetype/noto/NotoSans-Medium.ttf"],
    &[
        "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    ],
    &["/usr/share/fonts/noto/NotoSans-Light.ttf", "/usr/share/fonts/truetype/noto/NotoSans-Light.ttf"],
];

/// Faces tried for characters the primary face lacks (arrows, symbols).
const FALLBACK_FILES: &[&str] = &[
    "/usr/share/fonts/noto/NotoSansSymbols-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansMath-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
];

const PRIMARY_FACES: u16 = 4;

type Font = Arc<FontFace>;

/// A parsed font plus its file (for the hinting rasteriser).
pub(crate) struct FontFace {
    fd: fontdue::Font,
    bytes: Vec<u8>,
}

impl std::ops::Deref for FontFace {
    type Target = fontdue::Font;
    fn deref(&self) -> &fontdue::Font {
        &self.fd
    }
}

/// Glyphs smaller than this (physical pixels) are rasterised with hinting: small text at
/// low density (a desktop monitor at scale 1) gets crisp stems. Bigger ones (the phone at
/// scale 3) keep the unhinted outlines.
const HINT_BELOW_PX: f32 = 24.0;

thread_local! {
    static SCALE_CX: std::cell::RefCell<swash::scale::ScaleContext> = std::cell::RefCell::new(swash::scale::ScaleContext::new());
}

fn rasterize_hinted(font: &FontFace, glyph: u16, px: f32) -> Option<GlyphBitmap> {
    use swash::scale::{image::Content, Render, Source};
    let fr = swash::FontRef::from_index(&font.bytes, 0)?;
    SCALE_CX.with(|cx| {
        let mut cx = cx.borrow_mut();
        let mut scaler = cx.builder(fr).size(px).hint(true).build();
        let image = Render::new(&[Source::Outline]).format(swash::zeno::Format::Alpha).render(&mut scaler, glyph)?;
        if image.content != Content::Mask {
            return None;
        }
        let p = image.placement;
        Some(GlyphBitmap { left: p.left, top: -p.top, width: p.width as usize, height: p.height as usize, coverage: image.data.into_boxed_slice() })
    })
}

fn load_font(path: &str) -> Option<Font> {
    let bytes = std::fs::read(path).ok()?;
    let fd = fontdue::Font::from_bytes(bytes.as_slice(), fontdue::FontSettings::default()).ok()?;
    Some(Arc::new(FontFace { fd, bytes }))
}

struct Registry {
    weights: [OnceLock<Option<Font>>; 4],
    fallbacks: Vec<OnceLock<Option<Font>>>,
}

fn registry() -> &'static Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
    REG.get_or_init(|| Registry {
        weights: Default::default(),
        fallbacks: FALLBACK_FILES.iter().map(|_| OnceLock::new()).collect(),
    })
}

fn face(id: u16) -> Option<Font> {
    let reg = registry();
    if id < PRIMARY_FACES {
        let w = id as usize;
        match reg.weights[w].get_or_init(|| WEIGHT_FILES[w].iter().find_map(|p| load_font(p))) {
            Some(f) => Some(f.clone()),
            // Light and Medium fall back to Regular, Bold to Medium.
            None if w == 3 => face(0),
            None if w > 0 => face(id - 1),
            None => None,
        }
    } else {
        let i = (id - PRIMARY_FACES) as usize;
        reg.fallbacks.get(i)?.get_or_init(|| load_font(FALLBACK_FILES[i])).clone()
    }
}

/// Whether any font could be loaded (tests skip text checks without one).
pub fn available() -> bool {
    face(0).is_some()
}

/// Load the primary faces now (optional; otherwise on first use).
pub fn preload() {
    for id in 0..PRIMARY_FACES {
        let _ = face(id);
    }
}

fn resolve(c: char, weight: FontWeight) -> (u16, u16) {
    with_cache(|cache| {
        if let Some(&hit) = cache.chars.get(&(c, weight)) {
            return hit;
        }
        let primary = weight.index() as u16;
        let mut found = (primary, 0);
        if let Some(font) = face(primary) {
            let idx = font.lookup_glyph_index(c);
            if idx != 0 {
                found = (primary, idx);
            }
        }
        if found.1 == 0 && !c.is_control() {
            for i in 0..FALLBACK_FILES.len() as u16 {
                let id = PRIMARY_FACES + i;
                if let Some(font) = face(id) {
                    let idx = font.lookup_glyph_index(c);
                    if idx != 0 {
                        found = (id, idx);
                        break;
                    }
                }
            }
        }
        cache.chars.insert((c, weight), found);
        found
    })
}

// ---------------------------------------------------------------------------
// Glyph cache

pub(crate) struct GlyphBitmap {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub height: usize,
    pub coverage: Box<[u8]>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    face: u16,
    glyph: u16,
    /// Size in quarter pixels.
    size_q: u32,
}

impl GlyphKey {
    fn px(&self) -> f32 {
        self.size_q as f32 / 4.0
    }
}

fn quantise(px: f32) -> u32 {
    (px * 4.0).round().max(1.0) as u32
}

#[derive(Default)]
struct Cache {
    chars: HashMap<(char, FontWeight), (u16, u16)>,
    advances: HashMap<GlyphKey, f32>,
    bitmaps: HashMap<GlyphKey, Rc<GlyphBitmap>>,
    metrics: HashMap<(u16, u32), FontMetrics>,
    bitmap_bytes: usize,
}

/// Cached coverage bytes per thread before the bitmap cache is dropped.
const CACHE_BUDGET: usize = 8 << 20;

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
    pub(crate) static LAYOUT: RefCell<Vec<Placed>> = const { RefCell::new(Vec::new()) };
}

fn with_cache<T>(f: impl FnOnce(&mut Cache) -> T) -> T {
    CACHE.with(|c| f(&mut c.borrow_mut()))
}

fn advance(key: GlyphKey) -> f32 {
    if let Some(a) = with_cache(|c| c.advances.get(&key).copied()) {
        return a;
    }
    let a = face(key.face).map(|f| f.metrics_indexed(key.glyph, key.px()).advance_width).unwrap_or(0.0);
    with_cache(|c| c.advances.insert(key, a));
    a
}

pub(crate) fn bitmap(key: GlyphKey) -> Option<Rc<GlyphBitmap>> {
    if let Some(hit) = with_cache(|c| c.bitmaps.get(&key).cloned()) {
        return Some(hit);
    }
    let font = face(key.face)?;
    let hinted = (key.px() < HINT_BELOW_PX).then(|| rasterize_hinted(&font, key.glyph, key.px())).flatten();
    let bmp = Rc::new(hinted.unwrap_or_else(|| {
        let (m, coverage) = font.rasterize_indexed(key.glyph, key.px());
        GlyphBitmap { left: m.xmin, top: -(m.height as i32) - m.ymin, width: m.width, height: m.height, coverage: coverage.into_boxed_slice() }
    }));
    with_cache(|c| {
        if c.bitmap_bytes + bmp.coverage.len() > CACHE_BUDGET {
            c.bitmaps.clear();
            c.bitmap_bytes = 0;
        }
        c.bitmap_bytes += bmp.coverage.len();
        c.bitmaps.insert(key, bmp.clone());
    });
    Some(bmp)
}

fn metrics_px(px: f32, weight: FontWeight) -> FontMetrics {
    let id = weight.index() as u16;
    let size_q = quantise(px);
    if let Some(m) = with_cache(|c| c.metrics.get(&(id, size_q)).copied()) {
        return m;
    }
    let Some(font) = face(id) else { return FontMetrics::default() };
    let px_q = size_q as f32 / 4.0;
    let (ascent, descent, line_gap) = match font.horizontal_line_metrics(px_q) {
        Some(l) => (l.ascent, -l.descent, l.line_gap),
        None => (px_q * 0.93, px_q * 0.24, 0.0),
    };
    let top = |c: char| {
        let m = font.metrics(c, px_q);
        m.bounds.ymin + m.bounds.height
    };
    let m = FontMetrics {
        ascent,
        descent,
        line_gap,
        line_height: ascent + descent + line_gap,
        cap_height: top('H'),
        x_height: top('x'),
    };
    with_cache(|c| c.metrics.insert((id, size_q), m));
    m
}

/// Vertical metrics at `size` (same unit as the result).
pub fn metrics(size: f32, weight: FontWeight) -> FontMetrics {
    metrics_px(64.0, weight).scaled(size / 64.0)
}

// ---------------------------------------------------------------------------
// Layout

#[derive(Clone, Copy)]
pub(crate) struct Placed {
    pub key: GlyphKey,
    pub x: f32,
}

/// Lay out one line at `px`. Returns the total advance.
pub(crate) fn layout(text: &str, px: f32, weight: FontWeight, out: &mut Vec<Placed>) -> f32 {
    out.clear();
    let size_q = quantise(px);
    let mut pen = 0.0f32;
    let mut prev: Option<GlyphKey> = None;
    for c in text.chars() {
        if c.is_control() {
            continue;
        }
        let (face_id, glyph) = resolve(c, weight);
        let key = GlyphKey { face: face_id, glyph, size_q };
        if let Some(p) = prev {
            if p.face == face_id {
                pen += face(p.face).and_then(|f| f.horizontal_kern_indexed(p.glyph, key.glyph, p.px())).unwrap_or(0.0);
            }
        }
        out.push(Placed { key, x: pen });
        pen += advance(key);
        prev = Some(key);
    }
    pen
}

/// Advance width of `text` at `size`.
pub fn width(text: &str, size: f32, weight: FontWeight) -> f32 {
    LAYOUT.with(|buf| layout(text, size, weight, &mut buf.borrow_mut()))
}

const ELLIPSIS: &str = "\u{2026}";

/// `text` cut to fit `max_width`, with a trailing ellipsis if anything was cut.
pub fn ellipsize(text: &str, size: f32, weight: FontWeight, max_width: f32) -> Cow<'_, str> {
    if width(text, size, weight) <= max_width {
        return Cow::Borrowed(text);
    }
    let room = max_width - width(ELLIPSIS, size, weight);
    if room <= 0.0 {
        return Cow::Borrowed("");
    }
    let mut end = 0;
    LAYOUT.with(|buf| {
        let mut buf = buf.borrow_mut();
        layout(text, size, weight, &mut buf);
        let mut glyphs = buf.iter();
        for (i, c) in text.char_indices() {
            if c.is_control() {
                continue;
            }
            let Some(g) = glyphs.next() else { break };
            if g.x + advance(g.key) > room {
                break;
            }
            end = i + c.len_utf8();
        }
    });
    let mut cut = text[..end].trim_end().to_owned();
    cut.push_str(ELLIPSIS);
    Cow::Owned(cut)
}

/// Greedy word wrap into lines no wider than `max_width`. `\n` breaks.
pub fn wrap(text: &str, size: f32, weight: FontWeight, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if width(&candidate, size, weight) <= max_width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let mut piece = String::new();
            for c in word.chars() {
                piece.push(c);
                if width(&piece, size, weight) > max_width && piece.chars().count() > 1 {
                    piece.pop();
                    lines.push(std::mem::take(&mut piece));
                    piece.push(c);
                }
            }
            line = piece;
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_and_wrap() {
        if !available() {
            return;
        }
        let a = width("Hello", 10.0, FontWeight::Regular);
        assert!(a > 10.0);
        assert!(width("Hello", 10.0, FontWeight::Light) < width("Hello", 10.0, FontWeight::Bold));
        for l in wrap("the quick brown fox jumps over the lazy dog", 14.0, FontWeight::Regular, 100.0) {
            assert!(width(&l, 14.0, FontWeight::Regular) <= 100.0);
        }
        let cut = ellipsize("A rather long application name", 12.0, FontWeight::Regular, 80.0);
        assert!(cut.ends_with('\u{2026}'));
    }
}
