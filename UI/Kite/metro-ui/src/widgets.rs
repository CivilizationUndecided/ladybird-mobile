//! Higher-level Metro pieces built on retained layers: pivot, scrolling
//! list, app bar, message box, progress dots, text field, animated switch.
//!
//! Pattern: a widget is created without a `Cx` (in the page's `new`),
//! makes its layers in `attach(cx, ..)` (call it from `Page::init`),
//! positions them in `frame(cx)` (call it from `Page::frame`), and paints
//! its own layers in `paint(layer, c)` (call it from `Page::paint`; it
//! returns `false` for layers that are not its own). Animations move,
//! squash or fade layers; content is repainted only where it changes.

use std::time::Instant;

use crate::{
    anim::Animated,
    controls,
    glyph::{self, Glyph},
    scene::{Fill, GroupId, LayerId, Xform},
    stack::{Axis, Cx, Phase, TextEvent, Touch},
    theme::{color, layout, motion, size, space, typo},
    Canvas, Rect, TextAlign,
};

/// Paint the app title and a page header (single-page screens) in a layer
/// that starts at the window's top.
pub fn page_header(c: &mut Canvas, app_title: &str, header: &str) {
    controls::app_title(c, space::PAGE, layout::APP_TITLE_Y, app_title);
    controls::header(c, space::PAGE, layout::HEADER_Y, header);
}

// ---------------------------------------------------------------------------
// Switch

/// An on/off value with the toggle's thumb animation. Repaints only the
/// switch while the thumb moves.
#[derive(Debug, Clone, Copy)]
pub struct Switch {
    pub on: bool,
    t: Animated,
    moving: bool,
}

impl Switch {
    pub const fn new(on: bool) -> Self {
        Switch { on, t: Animated::new(if on { 1.0 } else { 0.0 }), moving: false }
    }
    /// Set without animation (e.g. after reloading settings).
    pub fn set(&mut self, on: bool) {
        self.on = on;
        self.t.set(if on { 1.0 } else { 0.0 });
    }
    /// Flip it: animates the thumb and repaints the row once (the label
    /// changes); `row` is the `toggle_row` rect in `layer`'s coordinates.
    pub fn flip(&mut self, cx: &mut Cx, layer: LayerId, row: Rect) -> bool {
        let on = self.toggle(cx.now);
        cx.invalidate(layer, Some(row));
        on
    }
    /// Flip it with the thumb animation, for a switch whose row is not in
    /// one known layer (a scrolling list): the caller repaints the row
    /// now, and the switch while [`Switch::step`] says so.
    pub fn toggle(&mut self, now: Instant) -> bool {
        self.on = !self.on;
        self.t.animate_to(if self.on { 1.0 } else { 0.0 }, now, motion::FAST, motion::EASE_OUT);
        self.moving = true;
        self.on
    }
    /// Per frame: `true` while the thumb moves (and once at the end):
    /// repaint `controls::toggle_row_switch(row)`.
    pub fn step(&mut self, now: Instant) -> bool {
        if self.moving {
            self.moving = self.t.animating(now);
            return true;
        }
        false
    }
    /// Thumb position for `controls::toggle`.
    pub fn t(&self, now: Instant) -> f32 {
        self.t.value(now)
    }
    pub fn animating(&self, now: Instant) -> bool {
        self.t.animating(now)
    }
    /// Per frame: repaint the switch while it moves (and once at the end).
    pub fn frame(&mut self, cx: &mut Cx, layer: LayerId, row: Rect) {
        if self.step(cx.now) {
            cx.invalidate(layer, Some(controls::toggle_row_switch(row)));
        }
    }
}

// ---------------------------------------------------------------------------
// Scroller

/// A vertically scrolling list painted into window-height slices (layers)
/// that are created when they come into view and freed when far away.
/// Scrolling only moves them. [`Scroller::set_slicing`] picks shorter
/// slices painted ahead of the view (long, picture-heavy lists: each new
/// slice is a small paint, done before it shows).
#[derive(Debug, Default)]
pub struct Scroller {
    group: Option<GroupId>,
    view: Rect,
    content: f32,
    z: i32,
    slice: Option<f32>,
    ahead: i32,
    slices: Vec<(i32, LayerId)>,
    offset: f32,
    drag_from: Option<f32>,
    fling: Option<(Instant, f32, f32)>,
}

/// Fling decay time constant (s).
const FLING_TAU: f32 = 0.325;

impl Scroller {
    pub fn new() -> Self {
        Self::default()
    }

    /// Make the list's group in `parent`, showing `view` (parent coordinates).
    pub fn attach(&mut self, cx: &mut Cx, parent: GroupId, view: Rect, z: i32) {
        let g = cx.scene().group(parent, z);
        cx.scene().set_group_clip(g, Some(view));
        self.group = Some(g);
        self.view = view;
        self.z = z;
        self.slices.clear();
        self.offset = self.offset.clamp(0.0, self.max());
    }

    pub fn view(&self) -> Rect {
        self.view
    }

    /// Slices `height` dp tall (default: the view's height), and `ahead`
    /// extra slices made and painted on each side of the view.
    pub fn set_slicing(&mut self, height: f32, ahead: usize) {
        self.slice = Some(height.max(16.0));
        self.ahead = ahead as i32;
    }

    pub fn content_height(&self) -> f32 {
        self.content
    }

    /// Content y range on screen at `now`.
    pub fn visible_range(&self, now: Instant) -> (f32, f32) {
        let o = self.offset(now);
        (o, o + self.view.h)
    }

    /// The list's group (for extra layers that scroll with it).
    pub fn group(&self) -> Option<GroupId> {
        self.group
    }

    pub fn set_content_height(&mut self, h: f32) {
        self.content = h;
        self.offset = self.offset.clamp(0.0, self.max());
    }

    pub fn max(&self) -> f32 {
        (self.content - self.view.h).max(0.0)
    }

    fn slice_h(&self) -> f32 {
        self.slice.unwrap_or(self.view.h).ceil().max(1.0)
    }

    pub fn offset(&self, now: Instant) -> f32 {
        match self.fling {
            Some((t0, o0, v0)) => {
                let dt = now.saturating_duration_since(t0).as_secs_f32();
                (o0 + v0 * FLING_TAU * (1.0 - (-dt / FLING_TAU).exp())).clamp(0.0, self.max())
            }
            None => self.offset,
        }
    }

    pub fn animating(&self, now: Instant) -> bool {
        let Some((t0, _, v0)) = self.fling else { return false };
        let dt = now.saturating_duration_since(t0).as_secs_f32();
        let v = v0 * (-dt / FLING_TAU).exp();
        let o = self.offset(now);
        v.abs() > 8.0 && !(o <= 0.0 && v < 0.0) && !(o >= self.max() && v > 0.0)
    }

    pub fn scroll_to(&mut self, offset: f32) {
        self.fling = None;
        self.offset = offset.clamp(0.0, self.max());
    }

    /// Per frame: move the list, make slices coming into view, free far ones.
    pub fn frame(&mut self, cx: &mut Cx) {
        let Some(g) = self.group else { return };
        let off = self.offset(cx.now);
        cx.scene().set_group_xform(g, Xform::at(self.view.x, self.view.y - off.round()));
        let sh = self.slice_h();
        let last_k = ((self.content.max(1.0) - 0.01) / sh).floor() as i32;
        let ahead = self.ahead;
        let first = ((off / sh).floor() as i32 - ahead).max(0);
        let last = (((off + self.view.h) / sh).floor() as i32 + ahead).min(last_k);
        self.slices.retain(|(k, id)| {
            let keep = *k >= first - 1 && *k <= last + 1;
            if !keep {
                cx.scene().free(*id);
            }
            keep
        });
        for k in first..=last {
            if !self.slices.iter().any(|(s, _)| *s == k) {
                let id = cx.layer_in(g, "slice", Rect::new(0.0, k as f32 * sh, self.view.w, sh), 0, Fill::Painted(Some(color::BACKGROUND)));
                if ahead > 0 {
                    cx.scene().set_eager(id, true);
                }
                self.slices.push((k, id));
            }
        }
    }

    /// Content y of the top of `layer` if it is one of this list's slices.
    pub fn slice_origin(&self, layer: LayerId) -> Option<f32> {
        self.slices.iter().find(|(_, id)| *id == layer).map(|(k, _)| *k as f32 * self.slice_h())
    }

    /// Repaint `rect` (content coordinates).
    pub fn invalidate(&self, cx: &mut Cx, rect: Rect) {
        let sh = self.slice_h();
        for (k, id) in &self.slices {
            let y0 = *k as f32 * sh;
            cx.invalidate(*id, Some(Rect::new(rect.x, rect.y - y0, rect.w, rect.h)));
        }
    }

    pub fn invalidate_all(&self, cx: &mut Cx) {
        for (_, id) in &self.slices {
            cx.invalidate(*id, None);
        }
    }

    /// Content y of a window/parent point `y` in the view.
    pub fn content_y(&self, y: f32, now: Instant) -> f32 {
        y - self.view.y + self.offset(now)
    }

    /// Feed a touch; returns `true` while it is a vertical drag of this list.
    pub fn touch(&mut self, t: &Touch, cx: &mut Cx) -> bool {
        match t.phase {
            Phase::Down => {
                if self.fling.is_some() {
                    self.offset = self.offset(cx.now);
                    self.fling = None;
                }
                self.drag_from = self.view.contains(t.x, t.y).then_some(self.offset);
                false
            }
            Phase::Move | Phase::Up if t.axis == Some(Axis::Vertical) => {
                let Some(from) = self.drag_from else { return false };
                self.offset = (from - t.dy()).clamp(0.0, self.max());
                if t.phase == Phase::Up {
                    self.drag_from = None;
                    if t.vy.abs() > 100.0 && self.max() > 0.0 {
                        self.fling = Some((cx.now, self.offset, -t.vy));
                    }
                }
                true
            }
            Phase::Up | Phase::Cancel => {
                self.drag_from = None;
                false
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Pivot

/// Swipeable sections under an APP TITLE with a row of lowercase headers.
/// Each section is a group (put the section's layers in [`Pivot::section`]);
/// swiping moves the groups and the header strip, nothing is repainted
/// until the selection changes (then the visible part of the small header
/// strip, once).
///
/// The headers wrap around as on a phone: the selected one sits at the
/// left margin and the others follow it in a cycle, running off the right
/// edge when there are many. Swipe left/right for the next/previous
/// section, tap a header to jump to it (the headers slide left so that it
/// sits at the margin). The gesture's axis is locked after the touch slop
/// ([`Touch::axis`]): horizontal drags belong to the pivot, vertical ones
/// to the section (feed the section only when [`Pivot::touch`] returns
/// `false`). A control that takes horizontal drags itself (a slider)
/// calls [`Pivot::hold`] when the finger lands on it.
pub struct Pivot {
    pub title: String,
    /// Paint the title lowercase in Light ([`controls::app_title_light`])
    /// instead of UPPERCASE.
    pub light_title: bool,
    pub items: Vec<String>,
    selected: usize,
    drag: Option<f32>,
    /// Start of the touch that belongs to a control (see [`Pivot::hold`]).
    held: Option<(f32, f32)>,
    content: Animated,
    from: Option<usize>,
    /// Header strip shift (dp, positive = moved left of its resting place).
    header: Animated,
    /// Headers painted before the selected one in the strip.
    lead: usize,
    title_layer: Option<LayerId>,
    strip: Option<LayerId>,
    strip_w: f32,
    sections: Vec<GroupId>,
    width: f32,
}

const STRIP_Y: f32 = layout::HEADER_Y - 30.0;
const STRIP_H: f32 = 60.0;

impl Pivot {
    pub fn new(title: &str, items: &[&str]) -> Self {
        Pivot {
            title: title.to_owned(),
            light_title: false,
            items: items.iter().map(|s| s.to_string()).collect(),
            selected: 0,
            drag: None,
            held: None,
            content: Animated::new(0.0),
            from: None,
            header: Animated::new(0.0),
            lead: 1,
            title_layer: None,
            strip: None,
            strip_w: 0.0,
            sections: Vec::new(),
            width: 360.0,
        }
    }

    /// Open on section `i` (before or after `attach`), without animation.
    pub fn with_selected(mut self, i: usize) -> Self {
        self.selected = i.min(self.n() - 1);
        self
    }

    /// Index of the section called `name` (case-insensitive).
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.items.iter().position(|s| s.eq_ignore_ascii_case(name.trim()))
    }

    /// Make the header layers and one group per section in the page.
    pub fn attach(&mut self, cx: &mut Cx) {
        self.width = cx.width;
        self.drag = None;
        self.held = None;
        let top = Rect::new(0.0, 0.0, cx.width, layout::CONTENT_TOP - 4.0);
        self.title_layer = Some(cx.layer("pivot-title", top, 100));
        // Room for the headers before the selected one (at most a screen's
        // worth: a tapped header was on screen) and a screen after it.
        let sum: f32 = (0..self.n()).map(|i| self.header_w(i)).sum();
        let room = cx.width + self.max_header_w();
        self.strip_w = (room + sum.min(room)).ceil();
        self.strip = Some(cx.layer("pivot-headers", Rect::new(0.0, STRIP_Y, self.strip_w, STRIP_H), 101));
        self.sections = (0..self.n()).map(|_| cx.group(None)).collect();
        self.frame(cx);
    }

    /// The group of section `i` (make its layers in it).
    pub fn section(&self, i: usize) -> GroupId {
        self.sections[i]
    }

    /// The section a layer group belongs to.
    pub fn section_of(&self, cx: &mut Cx, g: GroupId) -> Option<usize> {
        self.sections.iter().position(|s| cx.scene().group_within(g, *s))
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The touch `t` (until it lifts) is a control's, not a swipe: call it
    /// when the finger lands on a slider, before or after feeding it here.
    pub fn hold(&mut self, t: &Touch) {
        self.held = Some((t.start_x, t.start_y));
        self.drag = None;
    }

    fn n(&self) -> usize {
        self.items.len().max(1)
    }

    fn wrap(&self, i: isize) -> usize {
        i.rem_euclid(self.n() as isize) as usize
    }

    fn header_w(&self, i: usize) -> f32 {
        match self.items.get(i) {
            Some(s) => crate::text::width(&s.to_lowercase(), typo::HEADER.size, typo::HEADER.weight) + 22.0,
            None => 0.0,
        }
    }

    fn max_header_w(&self) -> f32 {
        (0..self.n()).map(|i| self.header_w(i)).fold(0.0, f32::max)
    }

    /// Strip order: `lead` headers before the selected one, then the
    /// selected one and the rest of the cycle.
    fn order(&self) -> Vec<usize> {
        let n = self.n();
        if n == 1 {
            return vec![0];
        }
        let lead = self.lead as isize;
        (-lead..n as isize).map(|k| self.wrap(self.selected as isize + k)).collect()
    }

    /// Strip-local x where the selected header starts.
    fn lead_w(&self) -> f32 {
        if self.n() == 1 {
            return 0.0;
        }
        (1..=self.lead).map(|k| self.header_w(self.wrap(self.selected as isize - k as isize))).sum()
    }

    /// The selection changed (strip shift `s0` at the start of its
    /// animation): repaint the part of the strip that can show.
    fn changed(&mut self, cx: &mut Cx, s0: f32) {
        let Some(s) = self.strip else { return };
        let m = self.max_header_w();
        let base = self.lead_w() - space::PAGE;
        let x0 = (base + s0.min(0.0) - m).max(0.0);
        let x1 = (base + self.width + s0.max(0.0) + m).min(self.strip_w);
        cx.invalidate(s, Some(Rect::new(x0, 0.0, (x1 - x0).max(0.0), STRIP_H)));
    }

    /// Show section `i` at once (no animation), e.g. to open on it.
    pub fn set_selected(&mut self, i: usize, cx: &mut Cx) {
        let i = i.min(self.n() - 1);
        if i == self.selected {
            return;
        }
        self.selected = i;
        self.from = None;
        self.drag = None;
        self.lead = 1;
        self.content.set(0.0);
        self.header.set(0.0);
        self.changed(cx, 0.0);
    }

    /// Jump to section `i` (header tap), animated: the headers slide left
    /// until it sits at the margin, its content slides in from the right.
    pub fn select(&mut self, i: usize, cx: &mut Cx) {
        let i = i.min(self.n() - 1);
        if i == self.selected {
            return;
        }
        let (mut x, mut steps) = (0.0, 0);
        let mut k = self.selected;
        while k != i {
            x += self.header_w(k);
            k = self.wrap(k as isize + 1);
            steps += 1;
        }
        self.from = Some(self.selected);
        self.selected = i;
        self.drag = None;
        // The headers passed over stay in the strip while they slide out.
        self.lead = steps.max(1);
        self.header.set(-x);
        self.header.animate_to(0.0, cx.now, motion::FAST, motion::EASE_OUT);
        self.content.set(cx.width);
        self.content.animate_to(0.0, cx.now, motion::PAGE_IN, motion::EASE_OUT);
        self.changed(cx, -x);
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.content.animating(now) || self.header.animating(now)
    }

    pub fn content_top(&self) -> f32 {
        layout::CONTENT_TOP
    }

    /// Feed a touch. `true` when the pivot used it (swipe, header tap).
    pub fn touch(&mut self, t: &Touch, cx: &mut Cx) -> bool {
        if self.held.is_some_and(|h| h != (t.start_x, t.start_y)) {
            self.held = None;
        }
        if self.n() < 2 || self.held.is_some() {
            return false;
        }
        match (t.phase, t.axis) {
            (Phase::Move, Some(Axis::Horizontal)) => {
                if self.drag.is_none() {
                    // Catch the content where it is; the strip follows the finger.
                    let at = self.content.value(cx.now);
                    self.content.set(at);
                    self.header.set(0.0);
                    if self.lead != 1 {
                        self.lead = 1;
                        self.changed(cx, 0.0);
                    }
                }
                self.drag = Some(t.dx() + self.content.target());
                true
            }
            (Phase::Up | Phase::Cancel, Some(Axis::Horizontal)) if self.drag.is_some() => {
                let dx = self.drag.take().unwrap_or(0.0);
                let w = cx.width;
                let dir = if t.phase == Phase::Cancel {
                    0
                } else if dx < -w / 3.0 || (t.vx < -400.0 && dx < 0.0) {
                    1
                } else if dx > w / 3.0 || (t.vx > 400.0 && dx > 0.0) {
                    -1
                } else {
                    0
                };
                let f = (dx.abs() / w).min(1.0);
                if dir == 0 {
                    self.content.set(dx);
                    self.content.animate_to(0.0, cx.now, motion::FAST, motion::EASE_OUT);
                    // The strip followed the finger: bring it back too.
                    let back = if dx < 0.0 { f * self.header_w(self.selected) } else { -f * self.header_w(self.wrap(self.selected as isize - 1)) };
                    self.header.set(back);
                    self.header.animate_to(0.0, cx.now, motion::FAST, motion::EASE_OUT);
                } else {
                    let old = self.selected;
                    let new = self.wrap(old as isize + dir);
                    self.from = Some(old);
                    // Carry on from where the finger left the headers and the content.
                    let s0 = if dir > 0 {
                        self.content.set(dx + w);
                        -self.header_w(old) * (1.0 - f)
                    } else {
                        self.content.set(dx - w);
                        self.header_w(new) * (1.0 - f)
                    };
                    self.selected = new;
                    self.lead = 1;
                    self.header.set(s0);
                    self.header.animate_to(0.0, cx.now, motion::FAST, motion::EASE_OUT);
                    self.content.animate_to(0.0, cx.now, motion::PAGE_IN, motion::EASE_OUT);
                    self.changed(cx, s0);
                }
                true
            }
            (Phase::Up, None) if t.y < self.content_top() && t.y > layout::APP_TITLE_Y + 10.0 => {
                if let Some(i) = self.header_at(t.x, cx.now) {
                    self.select(i, cx);
                }
                true
            }
            _ => false,
        }
    }

    /// The header under window x `x` (not the selected one).
    fn header_at(&self, x: f32, now: Instant) -> Option<usize> {
        let mut at = self.strip_x(now);
        for (slot, i) in self.order().into_iter().enumerate() {
            let w = self.header_w(i);
            if slot > self.lead && x >= at && x < at + w {
                return Some(i);
            }
            at += w;
        }
        None
    }

    /// Window x of the selected header's left edge at `now` (`space::PAGE`
    /// at rest).
    pub fn header_x(&self, now: Instant) -> f32 {
        self.strip_x(now) + self.lead_w()
    }

    /// Content offset at `now`.
    pub fn offset(&self, now: Instant) -> f32 {
        self.drag.unwrap_or_else(|| self.content.value(now))
    }

    fn strip_x(&self, now: Instant) -> f32 {
        let sel = self.selected;
        let mut shift = self.header.value(now);
        if let Some(dx) = self.drag {
            let f = (dx / self.width).clamp(-1.0, 1.0);
            shift = if f < 0.0 { -f * self.header_w(sel) } else { -f * self.header_w(self.wrap(sel as isize - 1)) };
        }
        space::PAGE - shift - self.lead_w()
    }

    /// Sections on screen and their offsets.
    pub fn visible(&self, now: Instant) -> Vec<(usize, f32)> {
        let w = self.width;
        let off = self.offset(now);
        let sel = self.selected;
        let mut out = vec![(sel, off)];
        if off.abs() > 0.5 {
            let neighbour = match (self.drag.is_some(), self.from) {
                (false, Some(f)) => f,
                _ => self.wrap(sel as isize + if off < 0.0 { 1 } else { -1 }),
            };
            if neighbour != sel {
                out.push((neighbour, if off < 0.0 { off + w } else { off - w }));
            }
        }
        out
    }

    /// Per frame: place the sections and the header strip.
    pub fn frame(&mut self, cx: &mut Cx) {
        let vis = self.visible(cx.now);
        for (i, g) in self.sections.iter().enumerate() {
            match vis.iter().find(|(s, _)| *s == i) {
                Some((_, dx)) => {
                    cx.scene().show_group(*g, true);
                    cx.scene().set_group_xform(*g, Xform::at(*dx, 0.0));
                }
                None => cx.scene().show_group(*g, false),
            }
        }
        if let Some(s) = self.strip {
            let x = self.strip_x(cx.now);
            cx.scene().move_layer(s, x, STRIP_Y);
        }
    }

    /// Paint the title or the header strip; `false` if `layer` is not ours.
    pub fn paint(&self, layer: LayerId, c: &mut Canvas) -> bool {
        if Some(layer) == self.title_layer {
            if self.light_title {
                controls::app_title_light(c, space::PAGE, layout::APP_TITLE_Y, &self.title);
            } else {
                controls::app_title(c, space::PAGE, layout::APP_TITLE_Y, &self.title);
            }
            return true;
        }
        if Some(layer) == self.strip {
            let mut x = 0.0;
            for i in self.order() {
                if x >= self.strip_w {
                    break;
                }
                let col = if i == self.selected { color::FOREGROUND } else { color::DISABLED };
                c.text_styled(&self.items[i].to_lowercase(), x, layout::HEADER_Y - STRIP_Y, typo::HEADER.with(col));
                x += self.header_w(i);
            }
            return true;
        }
        false
    }
}

// ---------------------------------------------------------------------------
// App bar

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppBarHit {
    Button(usize),
    Menu(usize),
}

/// The bar at the bottom: round buttons centred, "..." at the right; "..."
/// (or a drag up) slides it up to show labels and menu items. It is one
/// layer, painted once and moved; presses repaint only the button.
pub struct AppBar {
    pub buttons: Vec<(Glyph, String)>,
    pub menu: Vec<String>,
    expanded: bool,
    open: Animated,
    /// 0 = shown, 1 = slid away below the window.
    hidden: Animated,
    pressed: Option<AppBarHit>,
    layer: Option<LayerId>,
}

const LABEL_H: f32 = 24.0;
const MENU_ITEM_H: f32 = 48.0;

impl AppBar {
    pub fn new(buttons: &[(Glyph, &str)], menu: &[&str]) -> Self {
        AppBar {
            buttons: buttons.iter().map(|(g, l)| (*g, l.to_string())).collect(),
            menu: menu.iter().map(|s| s.to_string()).collect(),
            expanded: false,
            open: Animated::new(0.0),
            hidden: Animated::new(0.0),
            pressed: None,
            layer: None,
        }
    }

    pub fn attach(&mut self, cx: &mut Cx) {
        let r = Rect::new(0.0, cx.height - size::APP_BAR, cx.width, size::APP_BAR + self.extra());
        // OLED: the bar stays on screen, so it is pure black; its round outlined buttons carry it.
        self.layer = Some(cx.layer_in(cx.page_group(), "appbar", r, 900, Fill::Painted(Some(color::BACKGROUND))));
        self.frame(cx);
    }

    /// Height of the closed bar.
    pub fn height(&self) -> f32 {
        size::APP_BAR
    }

    pub fn expanded(&self) -> bool {
        self.expanded
    }

    fn extra(&self) -> f32 {
        LABEL_H + if self.menu.is_empty() { 0.0 } else { self.menu.len() as f32 * MENU_ITEM_H + 12.0 }
    }

    fn top(&self, cx: &Cx) -> f32 {
        cx.height - size::APP_BAR - self.extra() * self.open.value(cx.now) + (size::APP_BAR + 1.0) * self.hidden.value(cx.now)
    }

    /// Change a button's glyph and label (a toggle such as follow /
    /// unfollow) and repaint the bar.
    pub fn set_button(&mut self, i: usize, g: Glyph, label: &str, cx: &mut Cx) {
        if let Some(b) = self.buttons.get_mut(i) {
            *b = (g, label.to_owned());
            if let Some(l) = self.layer {
                cx.invalidate(l, None);
            }
        }
    }

    /// Change a menu item's label (e.g. a setting's current value) and
    /// repaint the bar.
    pub fn set_menu_label(&mut self, i: usize, label: &str, cx: &mut Cx) {
        if let Some(m) = self.menu.get_mut(i) {
            if m != label {
                *m = label.to_owned();
                if let Some(l) = self.layer {
                    cx.invalidate(l, None);
                }
            }
        }
    }

    /// Show or hide the bar (slides down out of the window), animated.
    pub fn set_shown(&mut self, on: bool, cx: &mut Cx) {
        if on != self.shown() {
            if !on {
                self.set_expanded(false, cx);
                self.set_pressed(None, cx);
            }
            self.hidden.animate_to(if on { 0.0 } else { 1.0 }, cx.now, motion::FAST, motion::EASE_OUT);
        }
    }

    /// Show or hide at once (before the page shows).
    pub fn set_shown_now(&mut self, on: bool) {
        self.hidden.set(if on { 0.0 } else { 1.0 });
    }

    pub fn shown(&self) -> bool {
        self.hidden.target() < 0.5
    }

    fn button_x(&self, i: usize, w: f32) -> f32 {
        let gap = 76.0;
        let n = self.buttons.len() as f32;
        w / 2.0 - (n - 1.0) * gap / 2.0 + i as f32 * gap
    }

    pub fn set_expanded(&mut self, on: bool, cx: &mut Cx) {
        if self.expanded != on {
            self.expanded = on;
            self.open.animate_to(if on { 1.0 } else { 0.0 }, cx.now, motion::FAST, motion::EASE_OUT);
        }
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.open.animating(now) || self.hidden.animating(now)
    }

    pub fn frame(&mut self, cx: &mut Cx) {
        if let Some(l) = self.layer {
            let top = self.top(cx);
            cx.scene().move_layer(l, 0.0, top);
        }
    }

    /// Rect of a hit target in the bar's layer coordinates.
    fn hit_rect(&self, h: AppBarHit, w: f32) -> Rect {
        match h {
            AppBarHit::Button(i) => Rect::new(self.button_x(i, w) - 24.0, 4.0, 48.0, 48.0 + LABEL_H),
            AppBarHit::Menu(i) => Rect::new(0.0, size::APP_BAR + LABEL_H + i as f32 * MENU_ITEM_H, w, MENU_ITEM_H),
        }
    }

    fn set_pressed(&mut self, p: Option<AppBarHit>, cx: &mut Cx) {
        if p == self.pressed {
            return;
        }
        if let Some(l) = self.layer {
            for h in [self.pressed, p].into_iter().flatten() {
                let r = self.hit_rect(h, cx.width);
                cx.invalidate(l, Some(r));
            }
        }
        self.pressed = p;
    }

    fn hit(&self, x: f32, y: f32, cx: &Cx) -> Option<Option<AppBarHit>> {
        let top = self.top(cx);
        if y < top {
            return None;
        }
        if x > cx.width - 56.0 && y < top + size::APP_BAR {
            return Some(None);
        }
        for i in 0..self.buttons.len() {
            if (x - self.button_x(i, cx.width)).abs() < 34.0 && y < top + size::APP_BAR + LABEL_H {
                return Some(Some(AppBarHit::Button(i)));
            }
        }
        let menu_top = top + size::APP_BAR + LABEL_H;
        if y >= menu_top {
            let i = ((y - menu_top) / MENU_ITEM_H) as usize;
            if i < self.menu.len() {
                return Some(Some(AppBarHit::Menu(i)));
            }
        }
        Some(None)
    }

    /// Feed a touch. `Some(..)`: the bar used it (maybe with a hit);
    /// `None`: not the bar's.
    pub fn touch(&mut self, t: &Touch, cx: &mut Cx) -> Option<Option<AppBarHit>> {
        if !self.shown() {
            return None;
        }
        let hit = self.hit(t.start_x, t.start_y, cx);
        if hit.is_none() {
            if self.expanded {
                if t.phase == Phase::Up || t.phase == Phase::Cancel {
                    self.set_expanded(false, cx);
                }
                return Some(None);
            }
            return None;
        }
        let target = hit.flatten();
        match t.phase {
            Phase::Down => self.set_pressed(target, cx),
            Phase::Move if t.axis.is_some() => {
                self.set_pressed(None, cx);
                if t.axis == Some(Axis::Vertical) {
                    self.set_expanded(t.dy() < 0.0, cx);
                }
            }
            Phase::Up => {
                self.set_pressed(None, cx);
                if t.axis.is_none() {
                    match target {
                        None => {
                            let open = !self.expanded;
                            self.set_expanded(open, cx);
                        }
                        Some(h) => {
                            self.set_expanded(false, cx);
                            return Some(Some(h));
                        }
                    }
                }
            }
            Phase::Cancel => self.set_pressed(None, cx),
            _ => {}
        }
        Some(None)
    }

    /// Paint the bar (layer coordinates: its top is 0).
    pub fn paint(&self, layer: LayerId, c: &mut Canvas, width: f32) -> bool {
        if Some(layer) != self.layer {
            return false;
        }
        let cy = size::APP_BAR / 2.0;
        for (i, (g, label)) in self.buttons.iter().enumerate() {
            let x = self.button_x(i, width);
            let pressed = self.pressed == Some(AppBarHit::Button(i));
            controls::round_button(c, x, cy, pressed, |c, x, y, col| g(c, x, y, col));
            let style = typo::SMALL.with(color::FOREGROUND).align(TextAlign::Center).max_width(72.0);
            c.text_styled(&label.to_lowercase(), x, size::APP_BAR + 9.0, style);
        }
        glyph::more(c, width - 26.0, 14.0, color::FOREGROUND);
        let mut y = size::APP_BAR + LABEL_H;
        for (i, item) in self.menu.iter().enumerate() {
            if self.pressed == Some(AppBarHit::Menu(i)) {
                c.fill_rect(Rect::new(0.0, y, width, MENU_ITEM_H), color::STATE_PRESSED);
            }
            c.text_styled(&item.to_lowercase(), space::PAGE, y + MENU_ITEM_H / 2.0, typo::LARGE.with(color::FOREGROUND));
            y += MENU_ITEM_H;
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Progress dots

/// Indeterminate progress: five accent squares (solid layers) moved per frame.
#[derive(Debug, Default)]
pub struct ProgressDots {
    dots: Vec<LayerId>,
    rect: Rect,
    start: Option<Instant>,
}

impl ProgressDots {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start along the top of `rect` (in `group`).
    pub fn attach(&mut self, cx: &mut Cx, group: GroupId, rect: Rect, z: i32) {
        let d = size::PROGRESS_DOT;
        self.dots = (0..size::PROGRESS_DOTS).map(|_| cx.layer_in(group, "dot", Rect::new(rect.x, rect.y, d, d), z, Fill::Accent)).collect();
        self.rect = rect;
        self.start = Some(cx.now);
        self.frame(cx);
    }

    pub fn stop(&mut self, cx: &mut Cx) {
        for d in self.dots.drain(..) {
            cx.scene().free(d);
        }
        self.start = None;
    }

    pub fn running(&self) -> bool {
        self.start.is_some()
    }

    pub fn frame(&self, cx: &mut Cx) {
        let Some(start) = self.start else { return };
        let t = cx.now.saturating_duration_since(start).as_secs_f64() * 1000.0;
        for (id, x) in self.dots.iter().zip(controls::progress_dots(self.rect.w, t)) {
            match x {
                Some(x) if x >= 0.0 && x + size::PROGRESS_DOT <= self.rect.w => {
                    cx.scene().show(*id, true);
                    cx.scene().move_layer(*id, self.rect.x + x, self.rect.y);
                }
                _ => cx.scene().show(*id, false),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Text field

/// A text box with phone-style editing (see [`crate::textfield`]).
pub use crate::textfield::TextField;

// ---------------------------------------------------------------------------
// Message box

/// A modal message box: a CHROME band dropping in from the top (moved and
/// faded, painted once) over a solid scrim layer.
pub struct MessageBox {
    pub title: String,
    pub body: String,
    pub buttons: Vec<String>,
    pub field: Option<TextField>,
    pressed: Option<usize>,
    opened: Animated,
    scrim: Option<LayerId>,
    band: Option<LayerId>,
}

impl MessageBox {
    pub fn new(title: &str, body: &str, buttons: &[&str]) -> Self {
        MessageBox {
            title: title.to_owned(),
            body: body.to_owned(),
            buttons: buttons.iter().map(|s| s.to_string()).collect(),
            field: None,
            pressed: None,
            opened: Animated::new(0.0),
            scrim: None,
            band: None,
        }
    }

    pub fn with_field(mut self, field: TextField) -> Self {
        self.field = Some(field);
        self
    }

    /// Show it (makes its layers in the page, above everything).
    pub fn attach(&mut self, cx: &mut Cx) {
        let g = cx.page_group();
        self.scrim = Some(cx.layer_in(g, "scrim", Rect::new(0.0, 0.0, cx.width, cx.height), 950, Fill::Solid(color::SCRIM)));
        let r = self.rect(cx.width);
        self.band = Some(cx.layer_in(g, "message-box", r, 951, Fill::Painted(Some(color::CHROME))));
        self.opened = Animated::new(0.0);
        self.opened.animate_to(1.0, cx.now, motion::PAGE_IN, motion::EASE_OUT);
        self.frame(cx);
    }

    /// Remove its layers.
    pub fn close(&mut self, cx: &mut Cx) {
        for l in [self.scrim.take(), self.band.take()].into_iter().flatten() {
            cx.scene().free(l);
        }
        if let Some(f) = self.field.as_mut() {
            f.blur(cx);
        }
    }

    pub fn rect(&self, width: f32) -> Rect {
        let w = width - 2.0 * space::PAGE;
        let lines = if self.body.is_empty() { 0 } else { crate::text::wrap(&self.body, typo::MEDIUM.size, typo::MEDIUM.weight, w).len().min(6) };
        let mut h = 30.0 + 34.0 + lines as f32 * typo::MEDIUM.line_height;
        if self.field.is_some() {
            h += size::TEXTBOX_HEIGHT + 16.0;
        }
        h += 20.0 + size::BUTTON_HEIGHT + 20.0;
        Rect::new(0.0, 0.0, width, h.ceil())
    }

    fn field_rect(&self, width: f32) -> Rect {
        let r = self.rect(width);
        Rect::new(space::PAGE, r.bottom() - 20.0 - size::BUTTON_HEIGHT - 16.0 - size::TEXTBOX_HEIGHT, width - 2.0 * space::PAGE, size::TEXTBOX_HEIGHT)
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.opened.animating(now)
    }

    pub fn frame(&mut self, cx: &mut Cx) {
        let p = self.opened.value(cx.now);
        if let Some(s) = self.scrim {
            cx.scene().set_alpha(s, p);
        }
        if let Some(b) = self.band {
            cx.scene().move_layer(b, 0.0, -(1.0 - p) * motion::SLIDE);
            cx.scene().set_alpha(b, p);
        }
    }

    fn repaint(&self, cx: &mut Cx, r: Rect) {
        if let Some(b) = self.band {
            cx.invalidate(b, Some(r));
        }
    }

    /// Feed a touch (modal: every touch is consumed). Returns a tapped button.
    pub fn touch(&mut self, t: &Touch, cx: &mut Cx) -> Option<usize> {
        let fr = self.field_rect(cx.width);
        if let Some(f) = self.field.as_mut() {
            if f.touch(t, fr, cx) {
                self.repaint(cx, fr);
                return None;
            }
        }
        let rect = self.rect(cx.width);
        let buttons = controls::message_box_buttons(rect, self.buttons.len());
        let at = buttons.iter().position(|b| b.contains(t.start_x, t.start_y));
        let pressed = if t.is_press() { at } else { None };
        if pressed != self.pressed {
            for i in [self.pressed, pressed].into_iter().flatten() {
                self.repaint(cx, buttons[i]);
            }
            self.pressed = pressed;
        }
        if t.is_tap() {
            return at;
        }
        None
    }

    /// Forward the page's [`crate::Page::wake`] (the field's hold timer).
    pub fn wake(&mut self, cx: &mut Cx) {
        let fr = self.field_rect(cx.width);
        if self.field.as_mut().is_some_and(|f| f.wake(cx)) {
            self.repaint(cx, fr);
        }
    }

    /// Forward a keyboard edit to the field. `Some(true)` = Enter.
    pub fn text(&mut self, e: &TextEvent, cx: &mut Cx) -> Option<bool> {
        let fr = self.field_rect(cx.width);
        let r = self.field.as_mut()?.apply(e, fr, cx);
        if r.is_some() {
            self.repaint(cx, fr);
        }
        r
    }

    pub fn paint(&self, layer: LayerId, c: &mut Canvas, width: f32) -> bool {
        if self.field.as_ref().is_some_and(|f| f.paint_overlay(layer, c)) {
            return true;
        }
        if Some(layer) != self.band {
            return Some(layer) == self.scrim;
        }
        let rect = self.rect(width);
        controls::message_box(c, rect, &self.title, &self.body);
        if let Some(f) = &self.field {
            f.paint(c, self.field_rect(width));
        }
        for (i, (b, label)) in controls::message_box_buttons(rect, self.buttons.len()).into_iter().zip(&self.buttons).enumerate() {
            controls::button(c, b, label, self.pressed == Some(i), true);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn fling_decays_and_clamps() {
        let mut s = Scroller::new();
        s.view = Rect::new(0.0, 0.0, 360.0, 600.0);
        s.set_content_height(2000.0);
        let t0 = Instant::now();
        s.fling = Some((t0, 100.0, 2000.0));
        let a = s.offset(t0 + Duration::from_millis(100));
        let b = s.offset(t0 + Duration::from_millis(400));
        assert!(a > 100.0 && b > a);
        assert!(s.offset(t0 + Duration::from_secs(10)) <= 1400.0);
        assert!(!s.animating(t0 + Duration::from_secs(10)));
    }
}
