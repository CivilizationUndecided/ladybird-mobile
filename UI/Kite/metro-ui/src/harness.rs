//! Off-screen driving of an app for tests: no display needed. Layers live
//! in pixmaps; [`Harness::save`] composes them (position, horizontal
//! scale, alpha, clip, as the compositor would) into a 1080 x 2400 PNG at
//! the window's place on the phone, with placeholder status and nav bars.
//! Every frame's paint statistics are kept in [`Harness::frames`].

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use tiny_skia::{IntRect, Pixmap, PixmapPaint, Transform};

use crate::{
    scene::{Fill, FrameStats, IRect, LayerId},
    stack::{Backend, Page, Phase, Stack, TextEvent, TextState, Waker},
    theme::{self, color, size},
    Canvas, Color, Rect,
};

/// Layer pixels in memory (RGBA).
#[derive(Default)]
pub struct MemoryBackend {
    pub layers: HashMap<LayerId, Pixmap>,
}

impl Backend for MemoryBackend {
    fn bgra(&self) -> bool {
        false
    }
    fn pixels(&mut self, id: LayerId, pw: u32, ph: u32) -> Option<&mut [u8]> {
        let ok = self.layers.get(&id).is_some_and(|p| p.width() == pw && p.height() == ph);
        if !ok {
            self.layers.insert(id, Pixmap::new(pw.max(1), ph.max(1))?);
        }
        self.layers.get_mut(&id).map(|p| p.data_mut())
    }
    fn damaged(&mut self, _id: LayerId, _rect: IRect) {}
    fn destroy(&mut self, id: LayerId) {
        self.layers.remove(&id);
    }
}

pub struct Harness {
    pub stack: Stack,
    pub backend: MemoryBackend,
    pub now: Instant,
    /// Statistics of every frame run so far.
    pub frames: Vec<FrameStats>,
    /// A pretend clipboard: pages copy into it and paste from it.
    pub clipboard: Option<String>,
    /// What the keyboard was last told (`None` = hidden) and the selection anchor.
    pub keyboard: Option<TextState>,
    pub keyboard_anchor: Option<usize>,
}

impl Harness {
    /// Phone-sized window (360 x 720 dp at scale 3: the screen minus status and nav bars).
    pub fn new(root: Box<dyn Page>) -> Self {
        Self::with_size(root, 360.0, 800.0 - size::STATUS_BAR - size::NAV_BAR, 3.0)
    }

    pub fn with_size(root: Box<dyn Page>, w: f32, h: f32, scale: f32) -> Self {
        let now = Instant::now();
        let mut stack = Stack::new(root, Waker::noop(), now);
        stack.resize(w, h, scale, now);
        let mut h = Harness { stack, backend: MemoryBackend::default(), now, frames: Vec::new(), clipboard: None, keyboard: None, keyboard_anchor: None };
        h.frame();
        h
    }

    /// Run a frame now if one is due (as the window does).
    pub fn frame(&mut self) {
        // What the window would do with the pages' requests.
        if let Some(k) = self.stack.take_keyboard() {
            self.keyboard_anchor = k.as_ref().map(|s| self.stack.keyboard_anchor().unwrap_or(s.cursor));
            self.keyboard = k;
        }
        if let Some(text) = self.stack.take_clipboard() {
            self.clipboard = Some(text);
        }
        self.stack.set_can_paste(self.clipboard.is_some());
        if self.stack.take_paste() {
            if let Some(text) = self.clipboard.clone() {
                self.stack.text(TextEvent::Insert(text), self.now);
            }
        }
        if self.stack.needs_frame(self.now) {
            self.stack.frame(self.now, &mut self.backend);
            self.frames.push(self.stack.scene().stats().clone());
        }
    }

    /// Let time pass in 16 ms frames.
    pub fn advance(&mut self, ms: u64) {
        let end = self.now + Duration::from_millis(ms);
        while self.now < end {
            self.now = (self.now + Duration::from_millis(16)).min(end);
            self.stack.poll_timer(self.now);
            self.frame();
        }
    }

    pub fn touch(&mut self, phase: Phase, x: f32, y: f32) {
        self.stack.touch(phase, x, y, self.now);
    }

    pub fn tap(&mut self, x: f32, y: f32) {
        self.stack.touch(Phase::Down, x, y, self.now);
        self.frame();
        self.now += Duration::from_millis(60);
        self.stack.touch(Phase::Up, x, y, self.now);
        self.frame();
        self.advance(16);
    }

    /// Drag from `(x0, y0)` to `(x1, y1)` over `ms` (a frame per move), then lift.
    pub fn drag(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, ms: u64) {
        self.stack.touch(Phase::Down, x0, y0, self.now);
        self.frame();
        let steps = (ms / 16).max(2);
        for i in 1..=steps {
            self.now += Duration::from_millis(ms / steps);
            let k = i as f32 / steps as f32;
            self.stack.touch(Phase::Move, x0 + (x1 - x0) * k, y0 + (y1 - y0) * k, self.now);
            self.frame();
        }
        self.stack.touch(Phase::Up, x1, y1, self.now);
        self.frame();
    }

    /// A second finger (see [`Stack::touch2`]).
    pub fn touch2(&mut self, phase: Phase, x: f32, y: f32) {
        self.stack.touch2(phase, x, y, self.now);
    }

    /// Two fingers around `(cx, cy)` moving from `d0` to `d1` dp apart
    /// (horizontally) over `ms`, then both lift.
    pub fn pinch(&mut self, cx: f32, cy: f32, d0: f32, d1: f32, ms: u64) {
        self.stack.touch(Phase::Down, cx - d0 / 2.0, cy, self.now);
        self.stack.touch2(Phase::Down, cx + d0 / 2.0, cy, self.now);
        self.frame();
        let steps = (ms / 16).max(2);
        for i in 1..=steps {
            self.now += Duration::from_millis(ms / steps);
            let d = d0 + (d1 - d0) * i as f32 / steps as f32;
            self.stack.touch(Phase::Move, cx - d / 2.0, cy, self.now);
            self.stack.touch2(Phase::Move, cx + d / 2.0, cy, self.now);
            self.frame();
        }
        self.stack.touch2(Phase::Up, cx + d1 / 2.0, cy, self.now);
        self.stack.touch(Phase::Up, cx - d1 / 2.0, cy, self.now);
        self.frame();
    }

    /// Finger down and moved, not lifted.
    pub fn hold_drag(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.stack.touch(Phase::Down, x0, y0, self.now);
        self.frame();
        for i in 1..=6 {
            self.now += Duration::from_millis(16);
            let k = i as f32 / 6.0;
            self.stack.touch(Phase::Move, x0 + (x1 - x0) * k, y0 + (y1 - y0) * k, self.now);
            self.frame();
        }
    }

    pub fn back(&mut self) {
        self.stack.back(self.now);
        self.frame();
    }

    pub fn text(&mut self, e: TextEvent) {
        self.stack.text(e, self.now);
        self.frame();
    }

    /// A hardware key for the top page ([`crate::Page::key`]); whether it handled it.
    pub fn key(&mut self, k: &crate::Key) -> bool {
        let r = self.stack.key(k, self.now);
        self.frame();
        r
    }

    /// The mouse for the top page ([`crate::Page::pointer`]); whether it handled it.
    pub fn pointer(&mut self, e: &crate::PointerEvent) -> bool {
        let r = self.stack.pointer(e, self.now);
        self.frame();
        r
    }

    pub fn wake(&mut self) {
        self.stack.wake(self.now);
        self.frame();
    }

    /// Frames recorded since index `from`.
    pub fn frames_since(&self, from: usize) -> &[FrameStats] {
        &self.frames[from.min(self.frames.len())..]
    }

    /// Compose the window (RGBA, device pixels) from the layers.
    pub fn compose(&self) -> Pixmap {
        let scene = self.stack.scene();
        let s = scene.scale();
        let (w, h) = self.stack.size();
        let mut out = Pixmap::new((w * s).round() as u32, (h * s).round() as u32).expect("pixmap");
        out.fill(tiny_skia::Color::BLACK);
        for id in scene.order() {
            let Some(p) = scene.placement(id) else { continue };
            let d = p.dst;
            let dst = Rect::new(d.x as f32 * s, d.y as f32 * s, d.w as f32 * s, d.h as f32 * s);
            if scene.is_solid(id) {
                let c = match scene.fill(id) {
                    Fill::Solid(c) => c,
                    _ => theme::accent(),
                };
                let c = c.fade(p.alpha);
                let mut canvas = Canvas::on_pixmap(&mut out, 1.0, false);
                canvas.fill_rect(dst, c);
                continue;
            }
            let Some(src) = self.backend.layers.get(&id) else { continue };
            let (sx, sy, sw, sh) = p.src;
            let Some(ir) = IntRect::from_xywh(sx.round() as i32, sy.round() as i32, (sw.round() as u32).max(1), (sh.round() as u32).max(1)) else { continue };
            let Some(part) = src.clone_rect(ir) else { continue };
            let ts = Transform::from_row(dst.w / part.width() as f32, 0.0, 0.0, dst.h / part.height() as f32, dst.x, dst.y);
            let paint = PixmapPaint { opacity: p.alpha, quality: tiny_skia::FilterQuality::Bilinear, ..PixmapPaint::default() };
            out.draw_pixmap(0, 0, part.as_ref(), &paint, ts, None);
        }
        out
    }

    /// Compose and write a full-screen PNG (status bar + window + nav bar).
    pub fn save(&mut self, path: &str) {
        let win = self.compose();
        let s = self.stack.scene().scale();
        let (w, h) = self.stack.size();
        let full_h = h + size::STATUS_BAR + size::NAV_BAR;
        let mut out = Pixmap::new((w * s).round() as u32, (full_h * s).round() as u32).expect("pixmap");
        {
            let mut c = Canvas::on_pixmap(&mut out, s, false);
            c.clear(color::BACKGROUND);
            c.text("12:34", w - 18.0, size::STATUS_BAR / 2.0, 12.0, color::FOREGROUND, crate::TextAlign::Right);
            let ny = size::STATUS_BAR + h + size::NAV_BAR / 2.0;
            for i in 0..3 {
                c.fill_rect(Rect::new(w * (0.25 + 0.25 * i as f32) - 2.0, ny - 2.0, 4.0, 4.0), Color::hex(0x666666));
            }
        }
        out.draw_pixmap(0, (size::STATUS_BAR * s).round() as i32, win.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        if let Some(dir) = std::path::Path::new(path).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        out.save_png(path).expect("save png");
    }
}

/// Where tests put their pictures: `$METRO_SNAP_DIR` or the temp dir.
pub fn snap_dir() -> String {
    std::env::var("METRO_SNAP_DIR").unwrap_or_else(|_| std::env::temp_dir().join("metro-snaps").display().to_string())
}
