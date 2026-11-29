//! Retained layers. A layer is a rectangle of pixels painted on the CPU only
//! when (part of) its content changes; on screen it is its own
//! `wl_subsurface`, so moving, squashing (viewport) and fading (alpha
//! modifier) it costs no painting at all. Layers live in groups; a group
//! has a transform (offset, horizontal scale about its left edge, alpha), a
//! clip rectangle and a visibility, and nests. Pages are groups (the stack
//! animates them), pivot sections are groups (swiping moves them), a
//! scrolling list is a group of slices (scrolling moves it).
//!
//! All coordinates are dp. Layer sizes and on-screen positions are whole dp
//! (Wayland positions subsurfaces in whole logical pixels).

use crate::{Color, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayerId(pub(crate) u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GroupId(pub(crate) u32);

/// Offset, horizontal scale about the left edge, and opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Xform {
    pub dx: f32,
    pub dy: f32,
    pub sx: f32,
    pub alpha: f32,
}

impl Xform {
    pub const IDENTITY: Xform = Xform { dx: 0.0, dy: 0.0, sx: 1.0, alpha: 1.0 };

    pub const fn at(dx: f32, dy: f32) -> Self {
        Xform { dx, dy, sx: 1.0, alpha: 1.0 }
    }

    /// `child` applied inside `self`.
    pub fn then(self, c: Xform) -> Xform {
        Xform { dx: self.dx + self.sx * c.dx, dy: self.dy + c.dy, sx: self.sx * c.sx, alpha: self.alpha * c.alpha }
    }

    pub fn map_rect(self, r: Rect) -> Rect {
        Rect::new(self.dx + self.sx * r.x, self.dy + r.y, r.w * self.sx, r.h)
    }
}

/// Integer rectangle (device pixels or whole dp).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl IRect {
    pub fn area(&self) -> u64 {
        (self.w.max(0) as u64) * (self.h.max(0) as u64)
    }
    pub fn intersect(&self, o: &IRect) -> Option<IRect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        (x1 > x0 && y1 > y0).then_some(IRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }
    pub fn union(&self, o: &IRect) -> IRect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        IRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }
}

/// What fills a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fill {
    /// Painted by its page (`Page::paint`), on this background (`None` = transparent).
    Painted(Option<Color>),
    /// One colour (a 1x1 buffer stretched by the compositor: no painting).
    Solid(Color),
    /// The accent colour, solid.
    Accent,
    /// Frames from elsewhere (another process's shared memory, e.g. a web
    /// page), set with [`Scene::set_external_frame`]: never painted here.
    External,
}

/// A frame for a [`Fill::External`] layer: an ARGB8888 image in shared
/// memory or a GPU image (dma-buf). `width` x `height` device pixels of it
/// are shown, from its top left. The same `key` may come again
/// (the image is reused): the toolkit keeps one Wayland buffer per key until
/// [`Scene::forget_external`]. Once a later frame replaced it and the
/// compositor is done reading it, its key comes back from
/// [`Scene::take_released_external`].
#[derive(Debug)]
pub struct ExternalFrame {
    pub key: u64,
    pub width: i32,
    pub height: i32,
    pub image: ExternalImage,
}

/// Where an external frame's pixels are.
#[derive(Debug)]
pub enum ExternalImage {
    /// Shared memory: `stride` bytes per row, `buffer_height` rows.
    Shm { fd: std::os::fd::OwnedFd, stride: i32, buffer_height: i32 },
    /// A GPU image, imported by the compositor with linux-dmabuf (no copy).
    DmaBuf { format: u32, modifier: u64, buffer_width: i32, buffer_height: i32, planes: Vec<DmaBufPlane> },
}

#[derive(Debug)]
pub struct DmaBufPlane {
    pub fd: std::os::fd::OwnedFd,
    pub offset: u32,
    pub stride: u32,
}

/// What changed in external layers since the window last presented.
#[derive(Debug, Default)]
pub(crate) struct ExternalUpdates {
    pub frames: Vec<(LayerId, ExternalFrame)>,
    pub forget: Vec<u64>,
}

pub(crate) struct Group {
    pub parent: Option<GroupId>,
    pub xf: Xform,
    /// Clip in the parent's coordinates.
    pub clip: Option<Rect>,
    pub visible: bool,
    pub z_base: i32,
}

pub(crate) struct Layer {
    pub name: &'static str,
    pub group: GroupId,
    /// Position and size in the group (whole dp).
    pub rect: Rect,
    pub sx: f32,
    /// Vertical scale about the top edge (zoomed images).
    pub sy: f32,
    pub alpha: f32,
    pub visible: bool,
    /// Paint when invalidated even while it does not show (prefetched
    /// list slices just outside the view).
    pub eager: bool,
    pub z: i32,
    pub seq: u32,
    pub fill: Fill,
    /// Regions to repaint (layer-local dp).
    pub dirty: Vec<Rect>,
    /// Never painted yet.
    pub fresh: bool,
}

/// Where a layer shows on screen this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Destination in window dp.
    pub dst: IRect,
    /// Source rectangle in the layer's buffer (device px).
    pub src: (f64, f64, f64, f64),
    pub alpha: f32,
}

/// Paint statistics of one frame.
#[derive(Debug, Clone, Default)]
pub struct FrameStats {
    /// (layer, name, device pixels painted).
    pub painted: Vec<(LayerId, &'static str, u64)>,
}

impl FrameStats {
    pub fn pixels(&self) -> u64 {
        self.painted.iter().map(|p| p.2).sum()
    }
    pub fn layers_named(&self, name: &str) -> u64 {
        self.painted.iter().filter(|p| p.1 == name).map(|p| p.2).sum()
    }
}

pub struct Scene {
    pub(crate) scale: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) groups: Vec<Option<Group>>,
    pub(crate) layers: Vec<Option<Layer>>,
    pub(crate) removed: Vec<LayerId>,
    seq: u32,
    pub(crate) stats: FrameStats,
    /// Whether the compositor can scale/crop layers (viewporter); without
    /// it scaled layers show unscaled and solids are painted.
    pub(crate) has_viewport: bool,
    external: ExternalUpdates,
    external_released: Vec<u64>,
}

impl Scene {
    pub(crate) fn new(width: f32, height: f32, scale: f32) -> Self {
        Scene {
            scale,
            width,
            height,
            groups: vec![Some(Group { parent: None, xf: Xform::IDENTITY, clip: None, visible: true, z_base: 0 })],
            layers: Vec::new(),
            removed: Vec::new(),
            seq: 0,
            stats: FrameStats::default(),
            has_viewport: true,
            external: ExternalUpdates::default(),
            external_released: Vec::new(),
        }
    }

    pub const ROOT: GroupId = GroupId(0);

    pub fn scale(&self) -> f32 {
        self.scale
    }

    // ------------------------------------------------------------------
    // Groups

    pub fn group(&mut self, parent: GroupId, z_base: i32) -> GroupId {
        let base = self.groups.get(parent.0 as usize).and_then(|g| g.as_ref()).map_or(0, |g| g.z_base);
        let g = Group { parent: Some(parent), xf: Xform::IDENTITY, clip: None, visible: true, z_base: base + z_base };
        if let Some(i) = self.groups.iter().position(|g| g.is_none()) {
            self.groups[i] = Some(g);
            GroupId(i as u32)
        } else {
            self.groups.push(Some(g));
            GroupId(self.groups.len() as u32 - 1)
        }
    }

    fn g(&mut self, id: GroupId) -> Option<&mut Group> {
        self.groups.get_mut(id.0 as usize).and_then(|g| g.as_mut())
    }

    pub fn set_group_xform(&mut self, id: GroupId, xf: Xform) {
        if let Some(g) = self.g(id) {
            g.xf = xf;
        }
    }

    pub fn group_xform(&self, id: GroupId) -> Xform {
        self.groups.get(id.0 as usize).and_then(|g| g.as_ref()).map_or(Xform::IDENTITY, |g| g.xf)
    }

    pub fn set_group_clip(&mut self, id: GroupId, clip: Option<Rect>) {
        if let Some(g) = self.g(id) {
            g.clip = clip;
        }
    }

    pub fn show_group(&mut self, id: GroupId, visible: bool) {
        if let Some(g) = self.g(id) {
            g.visible = visible;
        }
    }

    /// Whether `g` is `ancestor` or inside it.
    pub fn group_within(&self, mut g: GroupId, ancestor: GroupId) -> bool {
        loop {
            if g == ancestor {
                return true;
            }
            match self.groups.get(g.0 as usize).and_then(|x| x.as_ref()).and_then(|x| x.parent) {
                Some(p) => g = p,
                None => return false,
            }
        }
    }

    /// Free a group, its sub-groups and all their layers.
    pub fn free_group(&mut self, id: GroupId) {
        let ids: Vec<LayerId> = self.layer_ids().filter(|l| self.layer_group(*l).is_some_and(|g| self.group_within(g, id))).collect();
        for l in ids {
            self.free(l);
        }
        let subs: Vec<GroupId> =
            (0..self.groups.len() as u32).map(GroupId).filter(|g| self.groups[g.0 as usize].is_some() && *g != id && self.group_within(*g, id)).collect();
        for g in subs {
            self.groups[g.0 as usize] = None;
        }
        if id != Self::ROOT {
            if let Some(slot) = self.groups.get_mut(id.0 as usize) {
                *slot = None;
            }
        }
    }

    /// Effective transform, clip (window dp) and visibility of a group.
    fn group_eff(&self, id: GroupId, neutral: Option<GroupId>) -> (Xform, Option<Rect>, bool) {
        let Some(g) = self.groups.get(id.0 as usize).and_then(|g| g.as_ref()) else {
            return (Xform::IDENTITY, None, false);
        };
        let (pxf, pclip, pvis) = match g.parent {
            Some(p) => self.group_eff(p, neutral),
            None => (Xform::IDENTITY, Some(Rect::new(0.0, 0.0, self.width, self.height)), true),
        };
        let clip = match (pclip, g.clip.map(|c| pxf.map_rect(c))) {
            (Some(a), Some(b)) => Some(intersect(a, b)),
            (a, b) => a.or(b),
        };
        if Some(id) == neutral {
            return (pxf, clip, pvis);
        }
        (pxf.then(g.xf), clip, pvis && g.visible)
    }

    /// Transform of `g` relative to `ancestor` (identity if not inside it).
    pub fn xform_within(&self, mut g: GroupId, ancestor: GroupId) -> Xform {
        let mut chain = Vec::new();
        while g != ancestor {
            let Some(grp) = self.groups.get(g.0 as usize).and_then(|x| x.as_ref()) else { return Xform::IDENTITY };
            chain.push(grp.xf);
            match grp.parent {
                Some(p) => g = p,
                None => return Xform::IDENTITY,
            }
        }
        chain.iter().rev().fold(Xform::IDENTITY, |acc, xf| acc.then(*xf))
    }

    // ------------------------------------------------------------------
    // Layers

    /// A new layer in `group` at `rect` (rounded out to whole dp), painted
    /// on first show. Higher `z` is in front; equal z: later in front.
    pub fn layer(&mut self, name: &'static str, group: GroupId, rect: Rect, z: i32, fill: Fill) -> LayerId {
        let r = Rect::new(rect.x.round(), rect.y.round(), rect.w.ceil().max(1.0), rect.h.ceil().max(1.0));
        self.seq += 1;
        let l = Layer {
            name,
            group,
            rect: r,
            sx: 1.0,
            sy: 1.0,
            alpha: 1.0,
            visible: true,
            eager: false,
            z,
            seq: self.seq,
            fill,
            dirty: vec![Rect::new(0.0, 0.0, r.w, r.h)],
            fresh: true,
        };
        // Not a slot freed since the last frame: the backend has yet to
        // destroy that id's surface and pixels.
        let removed = &self.removed;
        if let Some(i) = self.layers.iter().enumerate().position(|(i, l)| l.is_none() && !removed.contains(&LayerId(i as u32))) {
            self.layers[i] = Some(l);
            LayerId(i as u32)
        } else {
            self.layers.push(Some(l));
            LayerId(self.layers.len() as u32 - 1)
        }
    }

    pub(crate) fn l(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(id.0 as usize).and_then(|l| l.as_ref())
    }

    fn lm(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.get_mut(id.0 as usize).and_then(|l| l.as_mut())
    }

    pub fn exists(&self, id: LayerId) -> bool {
        self.l(id).is_some()
    }

    pub fn layer_ids(&self) -> impl Iterator<Item = LayerId> + '_ {
        self.layers.iter().enumerate().filter(|(_, l)| l.is_some()).map(|(i, _)| LayerId(i as u32))
    }

    pub fn layer_group(&self, id: LayerId) -> Option<GroupId> {
        self.l(id).map(|l| l.group)
    }

    pub fn layer_rect(&self, id: LayerId) -> Rect {
        self.l(id).map_or(Rect::default(), |l| l.rect)
    }

    pub fn layer_name(&self, id: LayerId) -> &'static str {
        self.l(id).map_or("", |l| l.name)
    }

    pub fn free(&mut self, id: LayerId) {
        if let Some(slot) = self.layers.get_mut(id.0 as usize) {
            if slot.take().is_some() {
                self.removed.push(id);
            }
        }
    }

    /// Move a layer (position in its group, rounded to whole dp).
    pub fn move_layer(&mut self, id: LayerId, x: f32, y: f32) {
        if let Some(l) = self.lm(id) {
            l.rect.x = x.round();
            l.rect.y = y.round();
        }
    }

    pub fn set_alpha(&mut self, id: LayerId, alpha: f32) {
        if let Some(l) = self.lm(id) {
            l.alpha = alpha.clamp(0.0, 1.0);
        }
    }

    pub fn set_scale_x(&mut self, id: LayerId, sx: f32) {
        if let Some(l) = self.lm(id) {
            l.sx = sx.max(0.0);
        }
    }

    /// Scale both ways about the top-left corner (the compositor scales the
    /// buffer: a zoomed photo costs no painting).
    pub fn set_scale(&mut self, id: LayerId, sx: f32, sy: f32) {
        if let Some(l) = self.lm(id) {
            l.sx = sx.max(0.0);
            l.sy = sy.max(0.0);
        }
    }

    /// Paint the layer as soon as it is invalidated, even while hidden or
    /// clipped away (so it is ready before it scrolls into view).
    pub fn set_eager(&mut self, id: LayerId, eager: bool) {
        if let Some(l) = self.lm(id) {
            l.eager = eager;
        }
    }

    pub(crate) fn is_eager(&self, id: LayerId) -> bool {
        self.l(id).is_some_and(|l| l.eager)
    }

    pub fn show(&mut self, id: LayerId, visible: bool) {
        if let Some(l) = self.lm(id) {
            l.visible = visible;
        }
    }

    /// Change a solid layer's colour.
    pub fn set_fill(&mut self, id: LayerId, fill: Fill) {
        if let Some(l) = self.lm(id) {
            if l.fill != fill {
                l.fill = fill;
                l.dirty = vec![Rect::new(0.0, 0.0, l.rect.w, l.rect.h)];
            }
        }
    }

    pub fn fill(&self, id: LayerId) -> Fill {
        self.l(id).map_or(Fill::Painted(None), |l| l.fill)
    }

    /// Repaint `area` of the layer (layer-local dp), or all of it.
    pub fn invalidate(&mut self, id: LayerId, area: Option<Rect>) {
        let Some(l) = self.lm(id) else { return };
        let full = Rect::new(0.0, 0.0, l.rect.w, l.rect.h);
        let r = match area {
            Some(a) => intersect(a, full),
            None => full,
        };
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        if l.dirty.iter().any(|d| contains(d, &r)) {
            return;
        }
        l.dirty.retain(|d| !contains(&r, d));
        l.dirty.push(r);
        if l.dirty.len() > 6 {
            let b = l.dirty.iter().skip(1).fold(l.dirty[0], |a, b| union(a, *b));
            l.dirty = vec![b];
        }
    }

    /// Repaint every layer (accent change).
    pub fn invalidate_all(&mut self) {
        for l in self.layers.iter_mut().flatten() {
            l.dirty = vec![Rect::new(0.0, 0.0, l.rect.w, l.rect.h)];
        }
    }

    /// Layers in back-to-front order.
    pub fn order(&self) -> Vec<LayerId> {
        let mut v: Vec<(i32, u32, LayerId)> = self
            .layers
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                let l = l.as_ref()?;
                let base = self.groups.get(l.group.0 as usize).and_then(|g| g.as_ref()).map_or(0, |g| g.z_base);
                Some((base + l.z, l.seq, LayerId(i as u32)))
            })
            .collect();
        v.sort();
        v.into_iter().map(|t| t.2).collect()
    }

    /// Size of the layer's buffer in device pixels.
    pub fn buffer_size(&self, id: LayerId) -> (u32, u32) {
        match self.l(id) {
            Some(l) if self.is_solid(id) => {
                let _ = l;
                (1, 1)
            }
            Some(l) => ((l.rect.w * self.scale).ceil() as u32, (l.rect.h * self.scale).ceil() as u32),
            None => (0, 0),
        }
    }

    /// Drawn as a 1x1 buffer stretched by the compositor.
    pub fn is_solid(&self, id: LayerId) -> bool {
        self.has_viewport && self.l(id).is_some_and(|l| matches!(l.fill, Fill::Solid(_) | Fill::Accent))
    }

    /// Shows frames from elsewhere ([`Fill::External`]): never painted.
    pub fn is_external(&self, id: LayerId) -> bool {
        self.l(id).is_some_and(|l| matches!(l.fill, Fill::External))
    }

    /// Show `frame` on the external layer `id` from the next presentation.
    pub fn set_external_frame(&mut self, id: LayerId, frame: ExternalFrame) {
        self.external.frames.retain(|(l, _)| *l != id);
        self.external.frames.push((id, frame));
    }

    /// The image of `key` is gone: drop the Wayland buffer made of it. Its key
    /// is not handed back.
    pub fn forget_external(&mut self, key: u64) {
        self.external.frames.retain(|(_, f)| f.key != key);
        self.external.forget.push(key);
    }

    /// Keys of frames the compositor is done with (see [`ExternalFrame`]).
    pub fn take_released_external(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.external_released)
    }

    pub(crate) fn take_external_updates(&mut self) -> ExternalUpdates {
        std::mem::take(&mut self.external)
    }

    pub(crate) fn external_released(&mut self, keys: impl IntoIterator<Item = u64>) {
        self.external_released.extend(keys);
    }

    /// Where the layer is on screen, `None` if hidden or clipped away.
    pub fn placement(&self, id: LayerId) -> Option<Placement> {
        self.placement_n(id, None)
    }

    /// Whether the layer would show if `page` had no transform and were visible.
    pub(crate) fn placement_in_page(&self, id: LayerId, page: GroupId) -> bool {
        self.placement_n(id, Some(page)).is_some()
    }

    fn placement_n(&self, id: LayerId, neutral: Option<GroupId>) -> Option<Placement> {
        let l = self.l(id)?;
        if !l.visible {
            return None;
        }
        let (gxf, clip, vis) = self.group_eff(l.group, neutral);
        if !vis {
            return None;
        }
        let full = gxf.then(Xform { dx: l.rect.x, dy: l.rect.y, sx: if self.has_viewport { l.sx } else { 1.0 }, alpha: l.alpha });
        if full.alpha <= 0.002 || full.sx <= 0.0 {
            return None;
        }
        let x0 = full.dx.round() as i32;
        let y0 = full.dy.round() as i32;
        let w = (l.rect.w * full.sx).round() as i32;
        let h = if self.has_viewport { (l.rect.h * l.sy).round() as i32 } else { l.rect.h as i32 };
        if w <= 0 || h <= 0 {
            return None;
        }
        let un = IRect { x: x0, y: y0, w, h };
        let clip = clip.map(|c| {
            let x = c.x.round() as i32;
            let y = c.y.round() as i32;
            IRect { x, y, w: c.right().round() as i32 - x, h: c.bottom().round() as i32 - y }
        });
        let dst = match clip {
            Some(c) => un.intersect(&c)?,
            None => un,
        };
        if !self.has_viewport && dst != un {
            // Cannot crop without a viewport: show it whole if it is on screen.
            return Some(Placement { dst: un, src: (0.0, 0.0, 0.0, 0.0), alpha: full.alpha });
        }
        let (bw, bh) = self.buffer_size(id);
        let kx = bw as f64 / w as f64;
        let ky = bh as f64 / h as f64;
        // (w, h) are the scaled size: src maps back into the buffer.
        let src = ((dst.x - un.x) as f64 * kx, (dst.y - un.y) as f64 * ky, dst.w as f64 * kx, dst.h as f64 * ky);
        Some(Placement { dst, src, alpha: full.alpha })
    }

    /// The last frame's paint statistics.
    pub fn stats(&self) -> &FrameStats {
        &self.stats
    }
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

fn union(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    Rect::new(x0, y0, a.right().max(b.right()) - x0, a.bottom().max(b.bottom()) - y0)
}

fn contains(outer: &Rect, inner: &Rect) -> bool {
    inner.x >= outer.x && inner.y >= outer.y && inner.right() <= outer.right() && inner.bottom() <= outer.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_clips_and_scales() {
        let mut s = Scene::new(360.0, 730.0, 3.0);
        let g = s.group(Scene::ROOT, 0);
        let l = s.layer("a", g, Rect::new(0.0, 0.0, 360.0, 730.0), 0, Fill::Painted(None));
        let p = s.placement(l).unwrap();
        assert_eq!(p.dst, IRect { x: 0, y: 0, w: 360, h: 730 });
        assert_eq!(p.src, (0.0, 0.0, 1080.0, 2190.0));
        // Half off the right edge.
        s.set_group_xform(g, Xform::at(180.0, 0.0));
        let p = s.placement(l).unwrap();
        assert_eq!(p.dst.w, 180);
        assert_eq!(p.src.2, 540.0);
        // Squashed to 0.5 about the left edge.
        s.set_group_xform(g, Xform { dx: 0.0, dy: 0.0, sx: 0.5, alpha: 0.5 });
        let p = s.placement(l).unwrap();
        assert_eq!(p.dst.w, 180);
        assert_eq!(p.src.2, 1080.0);
        assert_eq!(p.alpha, 0.5);
        // Clip by a sub-group.
        let sub = s.group(g, 0);
        s.set_group_xform(g, Xform::IDENTITY);
        s.set_group_clip(sub, Some(Rect::new(0.0, 100.0, 360.0, 500.0)));
        s.set_group_xform(sub, Xform::at(0.0, 50.0));
        let m = s.layer("m", sub, Rect::new(0.0, 0.0, 360.0, 300.0), 0, Fill::Painted(None));
        let p = s.placement(m).unwrap();
        assert_eq!(p.dst, IRect { x: 0, y: 100, w: 360, h: 250 });
        assert_eq!(p.src.1, 150.0);
        s.free_group(g);
        assert!(!s.exists(m) && !s.exists(l));
    }

    #[test]
    fn scaled_layer_crops_inside_its_buffer() {
        let mut s = Scene::new(360.0, 730.0, 3.0);
        let l = s.layer("photo", Scene::ROOT, Rect::new(0.0, 100.0, 360.0, 270.0), 0, Fill::Painted(None));
        s.set_scale(l, 2.0, 2.0);
        s.move_layer(l, -180.0, 0.0);
        let p = s.placement(l).unwrap();
        // 720 x 540 dp on screen, the right half of the window shows its middle.
        assert_eq!(p.dst, IRect { x: 0, y: 0, w: 360, h: 540 });
        assert_eq!(p.src, (270.0, 0.0, 540.0, 810.0));
    }

    #[test]
    fn freed_ids_wait_for_the_backend() {
        let mut s = Scene::new(360.0, 730.0, 3.0);
        let a = s.layer("a", Scene::ROOT, Rect::new(0.0, 0.0, 10.0, 10.0), 0, Fill::Painted(None));
        s.free(a);
        let b = s.layer("b", Scene::ROOT, Rect::new(0.0, 0.0, 10.0, 10.0), 0, Fill::Painted(None));
        assert_ne!(a, b);
        s.removed.clear();
        let c = s.layer("c", Scene::ROOT, Rect::new(0.0, 0.0, 10.0, 10.0), 0, Fill::Painted(None));
        assert_eq!(a, c);
    }

    #[test]
    fn dirty_regions_merge() {
        let mut s = Scene::new(360.0, 730.0, 3.0);
        let l = s.layer("a", Scene::ROOT, Rect::new(0.0, 0.0, 100.0, 100.0), 0, Fill::Painted(None));
        s.lm(l).unwrap().dirty.clear();
        s.invalidate(l, Some(Rect::new(10.0, 10.0, 10.0, 10.0)));
        s.invalidate(l, Some(Rect::new(12.0, 12.0, 2.0, 2.0)));
        assert_eq!(s.l(l).unwrap().dirty.len(), 1);
        s.invalidate(l, None);
        assert_eq!(s.l(l).unwrap().dirty, vec![Rect::new(0.0, 0.0, 100.0, 100.0)]);
    }
}
