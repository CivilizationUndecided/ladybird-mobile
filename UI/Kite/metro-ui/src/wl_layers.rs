//! Layers as Wayland subsurfaces.
//!
//! Every scene layer is a `wl_surface` + synchronized `wl_subsurface` of
//! the window, with a viewport (crop to the visible part, squash for the
//! turnstile) and, if the compositor has it, an alpha modifier (fades).
//! Moving / squashing / fading a layer sends a few requests and paints
//! nothing. Pixels: one shm buffer per layer, painted in place when the
//! compositor has released it; otherwise a second (or third) buffer is
//! brought up to date by copying only the regions changed since it was
//! last current, then painted. Only damaged regions are sent.
//!
//! Layers take no input (empty input region): touches go to the window.

use std::collections::HashMap;

use smithay_client_toolkit::{
    compositor::{CompositorState, Region},
    shm::slot::{Buffer, SlotPool},
    subcompositor::SubcompositorState,
};
use std::os::fd::AsFd;

use wayland_client::{
    protocol::{wl_buffer::WlBuffer, wl_shm, wl_shm_pool::WlShmPool, wl_subsurface::WlSubsurface, wl_surface::WlSurface},
    QueueHandle,
};
use wayland_protocols::wp::{
    alpha_modifier::v1::client::{wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1, wp_alpha_modifier_v1::WpAlphaModifierV1},
    linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1},
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

use crate::{
    scene::{ExternalImage, ExternalUpdates, Fill, IRect, LayerId, Placement, Scene},
    stack::Backend,
    theme, Color,
};

struct LBuf {
    buffer: Buffer,
    /// Regions that changed since this buffer was last current.
    stale: Vec<IRect>,
}

struct WlLayer {
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: Option<WpViewport>,
    alpha: Option<WpAlphaModifierSurfaceV1>,
    size: (u32, u32),
    bufs: Vec<LBuf>,
    current: Option<usize>,
    /// Damage to send with the next commit.
    damage: Vec<IRect>,
    /// The buffer attached at the last commit (None = unmapped).
    attached: Option<usize>,
    last: Option<Placement>,
    solid: Option<Color>,
}

/// User data of a buffer made of an external frame: its key.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ExternalBufferKey(pub u64);

/// A Wayland buffer made of an external image (see [`crate::ExternalFrame`]).
struct ExternalBuffer {
    /// Shared memory images have a pool; dma-bufs none.
    pool: Option<WlShmPool>,
    buffer: WlBuffer,
    size: (u32, u32),
    /// Attached to a layer at the last commit.
    shown: bool,
    /// A later frame replaced it: its key goes back once the compositor
    /// releases it.
    replaced: bool,
}

pub(crate) struct WlBackend<S: 'static> {
    pub pool: SlotPool,
    sub: SubcompositorState,
    viewporter: Option<WpViewporter>,
    alpha: Option<WpAlphaModifierV1>,
    parent: WlSurface,
    qh: QueueHandle<S>,
    empty: Option<Region>,
    layers: HashMap<LayerId, WlLayer>,
    order: Vec<LayerId>,
    /// Integer buffer scale when there is no viewporter.
    pub int_scale: i32,
    shm: Option<wl_shm::WlShm>,
    dmabuf: Option<ZwpLinuxDmabufV1>,
    externals: HashMap<u64, ExternalBuffer>,
    /// The external buffer each external layer shows.
    external_shown: HashMap<LayerId, u64>,
    /// Keys of replaced external frames the compositor released.
    pub released: Vec<u64>,
}

const MAX_BUFS: usize = 3;

impl<S> WlBackend<S>
where
    S: wayland_client::Dispatch<WlSurface, smithay_client_toolkit::compositor::SurfaceData>
        + wayland_client::Dispatch<WlSubsurface, smithay_client_toolkit::subcompositor::SubsurfaceData>
        + wayland_client::Dispatch<WpViewport, ()>
        + wayland_client::Dispatch<WpAlphaModifierSurfaceV1, ()>
        + wayland_client::Dispatch<WlShmPool, ()>
        + wayland_client::Dispatch<WlBuffer, ExternalBufferKey>
        + wayland_client::Dispatch<ZwpLinuxBufferParamsV1, ()>
        + 'static,
{
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pool: SlotPool,
        compositor: &CompositorState,
        sub: SubcompositorState,
        viewporter: Option<WpViewporter>,
        alpha: Option<WpAlphaModifierV1>,
        parent: WlSurface,
        qh: QueueHandle<S>,
    ) -> Self {
        let empty = Region::new(compositor).ok();
        WlBackend {
            pool,
            sub,
            viewporter,
            alpha,
            parent,
            qh,
            empty,
            layers: HashMap::new(),
            order: Vec::new(),
            int_scale: 3,
            shm: None,
            dmabuf: None,
            externals: HashMap::new(),
            external_shown: HashMap::new(),
            released: Vec::new(),
        }
    }

    pub fn has_viewport(&self) -> bool {
        self.viewporter.is_some()
    }

    fn ensure(&mut self, id: LayerId) -> &mut WlLayer {
        if !self.layers.contains_key(&id) {
            let (subsurface, surface) = self.sub.create_subsurface(self.parent.clone(), &self.qh);
            if let Some(r) = &self.empty {
                surface.set_input_region(Some(r.wl_region()));
            }
            let viewport = self.viewporter.as_ref().map(|v| v.get_viewport(&surface, &self.qh, ()));
            let alpha = self.alpha.as_ref().map(|a| a.get_surface(&surface, &self.qh, ()));
            if viewport.is_none() {
                surface.set_buffer_scale(self.int_scale);
            }
            self.layers.insert(
                id,
                WlLayer {
                    surface,
                    subsurface,
                    viewport,
                    alpha,
                    size: (0, 0),
                    bufs: Vec::new(),
                    current: None,
                    damage: Vec::new(),
                    attached: None,
                    last: None,
                    solid: None,
                },
            );
            // New surfaces go on top until the order is applied.
            self.order.clear();
        }
        self.layers.get_mut(&id).expect("layer")
    }

    /// Copy `rects` from buffer `from` to buffer `to` of a layer.
    fn sync(pool: &mut SlotPool, l: &WlLayer, from: usize, to: usize, rects: &[IRect]) {
        let stride = l.size.0 as usize * 4;
        let mut tmp = Vec::new();
        for r in rects {
            let row = r.w as usize * 4;
            tmp.resize(row * r.h as usize, 0);
            {
                let src = pool.raw_data_mut(&l.bufs[from].buffer.slot());
                for k in 0..r.h as usize {
                    let at = (r.y as usize + k) * stride + r.x as usize * 4;
                    tmp[k * row..(k + 1) * row].copy_from_slice(&src[at..at + row]);
                }
            }
            let dst = pool.raw_data_mut(&l.bufs[to].buffer.slot());
            for k in 0..r.h as usize {
                let at = (r.y as usize + k) * stride + r.x as usize * 4;
                dst[at..at + row].copy_from_slice(&tmp[k * row..(k + 1) * row]);
            }
        }
    }

    fn solid_buffer(&mut self, c: Color) -> Option<Buffer> {
        let (b, data) = self.pool.create_buffer(1, 1, 4, wl_shm::Format::Argb8888).ok()?;
        // Premultiplied BGRA.
        let a = c.a as u32;
        let pm = |v: u8| ((v as u32 * a + 127) / 255) as u8;
        data[..4].copy_from_slice(&[pm(c.b), pm(c.g), pm(c.r), c.a]);
        Some(b)
    }

    /// The `wl_shm` that external frames' pools are made with.
    pub fn set_shm(&mut self, shm: wl_shm::WlShm) {
        self.shm = Some(shm);
    }

    /// The linux-dmabuf global that GPU images are imported with.
    pub fn set_dmabuf(&mut self, dmabuf: ZwpLinuxDmabufV1) {
        self.dmabuf = Some(dmabuf);
    }

    /// The compositor released an external buffer.
    pub fn external_buffer_released(&mut self, key: u64) {
        if let Some(b) = self.externals.get_mut(&key) {
            if b.replaced && !b.shown {
                b.replaced = false;
                self.released.push(key);
            }
        }
    }

    /// New external frames and forgotten images, before [`Self::present`].
    pub fn apply_external(&mut self, updates: ExternalUpdates) {
        for key in updates.forget {
            if let Some(b) = self.externals.remove(&key) {
                b.buffer.destroy();
                if let Some(p) = b.pool {
                    p.destroy();
                }
            }
            self.external_shown.retain(|_, k| *k != key);
        }
        for (id, frame) in updates.frames {
            let size = (frame.width.max(1) as u32, frame.height.max(1) as u32);
            if !self.externals.contains_key(&frame.key) {
                let made = match &frame.image {
                    ExternalImage::Shm { fd, stride, buffer_height } => {
                        let Some(shm) = self.shm.clone() else { continue };
                        let bytes = stride.max(&0) * buffer_height.max(&0);
                        if bytes <= 0 || *stride < frame.width * 4 || *buffer_height < frame.height {
                            continue;
                        }
                        let pool = shm.create_pool(fd.as_fd(), bytes, &self.qh, ());
                        let buffer =
                            pool.create_buffer(0, stride / 4, *buffer_height, *stride, wl_shm::Format::Argb8888, &self.qh, ExternalBufferKey(frame.key));
                        (Some(pool), buffer)
                    }
                    ExternalImage::DmaBuf { format, modifier, buffer_width, buffer_height, planes } => {
                        let Some(dmabuf) = self.dmabuf.clone() else { continue };
                        if planes.is_empty() {
                            continue;
                        }
                        let params = dmabuf.create_params(&self.qh, ());
                        for (i, p) in planes.iter().enumerate() {
                            params.add(p.fd.as_fd(), i as u32, p.offset, p.stride, (modifier >> 32) as u32, (*modifier & 0xffff_ffff) as u32);
                        }
                        let buffer = params.create_immed(
                            *buffer_width,
                            *buffer_height,
                            *format,
                            wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::Flags::empty(),
                            &self.qh,
                            ExternalBufferKey(frame.key),
                        );
                        params.destroy();
                        (None, buffer)
                    }
                };
                self.externals.insert(frame.key, ExternalBuffer { pool: made.0, buffer: made.1, size, shown: false, replaced: false });
            }
            // The fds are not needed once the buffer exists (dropped here).
            if let Some(previous) = self.external_shown.insert(id, frame.key) {
                if previous != frame.key {
                    if let Some(b) = self.externals.get_mut(&previous) {
                        b.shown = false;
                        b.replaced = true;
                    }
                }
            }
            let l = self.ensure(id);
            l.size = size;
            l.damage = vec![IRect { x: 0, y: 0, w: size.0 as i32, h: size.1 as i32 }];
            l.attached = None;
            l.last = None;
            if let Some(b) = self.externals.get_mut(&frame.key) {
                b.size = size;
                b.shown = true;
                b.replaced = false;
            }
        }
    }

    /// Apply the scene: order, positions, crops, alphas, new pixels. Commits
    /// changed layer surfaces; the caller commits the window (which applies
    /// it all at once: the subsurfaces are synchronized).
    /// Returns whether anything changed.
    pub fn present(&mut self, scene: &Scene) -> bool {
        let mut changed = false;
        let order = scene.order();
        for id in &order {
            if !self.layers.contains_key(id) {
                self.ensure(*id);
            }
        }
        if order != self.order {
            let mut below = self.parent.clone();
            for id in &order {
                let l = &self.layers[id];
                l.subsurface.place_above(&below);
                below = l.surface.clone();
            }
            self.order = order.clone();
            changed = true;
        }
        for id in &order {
            let place = scene.placement(*id);
            let solid = scene.is_solid(*id).then(|| match scene.fill(*id) {
                Fill::Solid(c) => c,
                _ => theme::accent(),
            });
            // Solid colour changed: a new 1x1 buffer.
            if let Some(c) = solid {
                let l = self.layers.get_mut(id).expect("layer");
                if l.solid != Some(c) || l.bufs.is_empty() {
                    if let Some(b) = self.solid_buffer(c) {
                        let l = self.layers.get_mut(id).expect("layer");
                        l.bufs = vec![LBuf { buffer: b, stale: Vec::new() }];
                        l.current = Some(0);
                        l.size = (1, 1);
                        l.solid = Some(c);
                        l.damage = vec![IRect { x: 0, y: 0, w: 1, h: 1 }];
                        l.attached = None;
                    }
                }
            }
            let l = self.layers.get_mut(id).expect("layer");
            let mut commit = false;
            match place {
                None => {
                    if l.attached.is_some() {
                        l.surface.attach(None, 0, 0);
                        l.attached = None;
                        l.last = None;
                        commit = true;
                    }
                }
                Some(p) if scene.is_external(*id) => {
                    let Some(b) = self.external_shown.get(id).and_then(|k| self.externals.get(k)) else { continue };
                    if l.attached.is_none() || !l.damage.is_empty() {
                        l.surface.attach(Some(&b.buffer), 0, 0);
                        l.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
                        l.damage.clear();
                        l.attached = Some(usize::MAX);
                        commit = true;
                    }
                    let last = l.last;
                    if last.map(|q| (q.dst.x, q.dst.y)) != Some((p.dst.x, p.dst.y)) {
                        l.subsurface.set_position(p.dst.x, p.dst.y);
                        changed = true;
                    }
                    if let Some(vp) = &l.viewport {
                        if last.map(|q| (q.src, q.dst.w, q.dst.h)) != Some((p.src, p.dst.w, p.dst.h)) || commit {
                            let (bw, bh) = (b.size.0 as f64, b.size.1 as f64);
                            let x = p.src.0.clamp(0.0, bw - 1.0);
                            let y = p.src.1.clamp(0.0, bh - 1.0);
                            let w = (p.src.2.min(bw - x) - 1.0 / 256.0).max(1.0 / 256.0);
                            let h = (p.src.3.min(bh - y) - 1.0 / 256.0).max(1.0 / 256.0);
                            vp.set_source(x, y, w, h);
                            vp.set_destination(p.dst.w, p.dst.h);
                            commit = true;
                        }
                    }
                    if let Some(am) = &l.alpha {
                        if last.map(|q| q.alpha) != Some(p.alpha) {
                            am.set_multiplier((p.alpha.clamp(0.0, 1.0) as f64 * u32::MAX as f64) as u32);
                            commit = true;
                        }
                    }
                    l.last = Some(p);
                }
                Some(p) => {
                    let Some(cur) = l.current else { continue };
                    if l.attached != Some(cur) || !l.damage.is_empty() {
                        if l.bufs[cur].buffer.attach_to(&l.surface).is_err() {
                            // Still attached from before: re-attach the same wl_buffer.
                            l.surface.attach(Some(l.bufs[cur].buffer.wl_buffer()), 0, 0);
                        }
                        if l.attached.is_none() || l.damage.len() > 8 {
                            l.surface.damage_buffer(0, 0, l.size.0 as i32, l.size.1 as i32);
                        } else {
                            for d in &l.damage {
                                l.surface.damage_buffer(d.x, d.y, d.w, d.h);
                            }
                        }
                        l.damage.clear();
                        l.attached = Some(cur);
                        commit = true;
                    }
                    let last = l.last;
                    if last.map(|q| (q.dst.x, q.dst.y)) != Some((p.dst.x, p.dst.y)) {
                        l.subsurface.set_position(p.dst.x, p.dst.y);
                        changed = true;
                    }
                    if let Some(vp) = &l.viewport {
                        if last.map(|q| (q.src, q.dst.w, q.dst.h)) != Some((p.src, p.dst.w, p.dst.h)) {
                            if solid.is_some() {
                                vp.set_source(-1.0, -1.0, -1.0, -1.0);
                            } else {
                                let (bw, bh) = (l.size.0 as f64, l.size.1 as f64);
                                let x = p.src.0.clamp(0.0, bw - 1.0);
                                let y = p.src.1.clamp(0.0, bh - 1.0);
                                // wl_fixed is 1/256: stay inside the buffer.
                                let w = (p.src.2.min(bw - x) - 1.0 / 256.0).max(1.0 / 256.0);
                                let h = (p.src.3.min(bh - y) - 1.0 / 256.0).max(1.0 / 256.0);
                                vp.set_source(x, y, w, h);
                            }
                            vp.set_destination(p.dst.w, p.dst.h);
                            commit = true;
                        }
                    }
                    if let Some(am) = &l.alpha {
                        if last.map(|q| q.alpha) != Some(p.alpha) {
                            am.set_multiplier((p.alpha.clamp(0.0, 1.0) as f64 * u32::MAX as f64) as u32);
                            commit = true;
                        }
                    }
                    l.last = Some(p);
                }
            }
            if commit {
                l.surface.commit();
                changed = true;
            }
        }
        changed
    }

    pub fn qh(&self) -> &QueueHandle<S> {
        &self.qh
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }
}

impl<S> Backend for WlBackend<S>
where
    S: wayland_client::Dispatch<WlSurface, smithay_client_toolkit::compositor::SurfaceData>
        + wayland_client::Dispatch<WlSubsurface, smithay_client_toolkit::subcompositor::SubsurfaceData>
        + wayland_client::Dispatch<WpViewport, ()>
        + wayland_client::Dispatch<WpAlphaModifierSurfaceV1, ()>
        + wayland_client::Dispatch<WlShmPool, ()>
        + wayland_client::Dispatch<WlBuffer, ExternalBufferKey>
        + wayland_client::Dispatch<ZwpLinuxBufferParamsV1, ()>
        + 'static,
{
    fn bgra(&self) -> bool {
        true
    }

    fn pixels(&mut self, id: LayerId, pw: u32, ph: u32) -> Option<&mut [u8]> {
        self.ensure(id);
        let pool = &mut self.pool;
        let l = self.layers.get_mut(&id)?;
        if l.size != (pw, ph) {
            l.bufs.clear();
            l.current = None;
            l.attached = None;
            l.size = (pw, ph);
        }
        // The current buffer, if the compositor let go of it: paint in place.
        let free_current = l.current.filter(|&c| l.bufs[c].buffer.canvas(pool).is_some());
        let target = match free_current {
            Some(c) => c,
            None => {
                let full = IRect { x: 0, y: 0, w: pw as i32, h: ph as i32 };
                let found = (0..l.bufs.len()).find(|&i| Some(i) != l.current && l.bufs[i].buffer.canvas(pool).is_some());
                let i = match found {
                    Some(i) => i,
                    None if l.bufs.len() < MAX_BUFS => {
                        let (b, _) = pool.create_buffer(pw as i32, ph as i32, pw as i32 * 4, wl_shm::Format::Argb8888).ok()?;
                        l.bufs.push(LBuf { buffer: b, stale: vec![full] });
                        l.bufs.len() - 1
                    }
                    None => return None,
                };
                if let Some(c) = l.current {
                    let stale = std::mem::take(&mut l.bufs[i].stale);
                    Self::sync(pool, l, c, i, &stale);
                } else {
                    l.bufs[i].stale.clear();
                }
                l.current = Some(i);
                i
            }
        };
        l.bufs[target].buffer.canvas(pool)
    }

    fn damaged(&mut self, id: LayerId, rect: IRect) {
        let Some(l) = self.layers.get_mut(&id) else { return };
        let Some(cur) = l.current else { return };
        for (i, b) in l.bufs.iter_mut().enumerate() {
            if i != cur {
                b.stale.push(rect);
                if b.stale.len() > 8 {
                    let u = b.stale.iter().skip(1).fold(b.stale[0], |a, r| a.union(r));
                    b.stale = vec![u];
                }
            }
        }
        l.damage.push(rect);
    }

    fn destroy(&mut self, id: LayerId) {
        if let Some(key) = self.external_shown.remove(&id) {
            if let Some(b) = self.externals.get_mut(&key) {
                b.shown = false;
                b.replaced = true;
            }
        }
        if let Some(l) = self.layers.remove(&id) {
            if let Some(a) = l.alpha {
                a.destroy();
            }
            if let Some(v) = l.viewport {
                v.destroy();
            }
            l.subsurface.destroy();
            l.surface.destroy();
            self.order.retain(|x| *x != id);
        }
    }
}

