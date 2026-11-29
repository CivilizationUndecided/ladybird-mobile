//! Pages, the navigation stack and its Metro transitions, touch gestures.
//!
//! An app is a stack of [`Page`]s. Each page owns retained layers (see
//! [`crate::scene`]) in its own group; the toolkit paints a layer only
//! where it was invalidated, and the window shows every layer as a
//! subsurface. The window (or the off-screen [`crate::Harness`]) feeds the
//! [`Stack`] touches, keys and wake-ups and runs [`Stack::frame`] when
//! something happened or animates.
//!
//! Page transitions only move, squash and fade the two pages' groups: push
//! = the old page turnstiles out (`scale_x` about the left edge + fade,
//! `PAGE_OUT`, EASE_IN), the new one slides in from the right (`SLIDE` +
//! fade, `PAGE_IN`, EASE_OUT); pop = the reverse. The page below stays
//! painted (hidden) so going back paints nothing.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use tiny_skia::Pixmap;

use crate::{
    scene::{Fill, GroupId, IRect, LayerId, Scene, Xform},
    theme::{self, color, motion},
    Canvas, Color, Rect,
};

// ---------------------------------------------------------------------------
// Touch

/// Finger travel (dp) before a touch becomes a drag.
pub const TOUCH_SLOP: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

/// One event of the (single) tracked contact, with its gesture so far.
#[derive(Debug, Clone, Copy)]
pub struct Touch {
    pub phase: Phase,
    pub x: f32,
    pub y: f32,
    pub start_x: f32,
    pub start_y: f32,
    /// Set once the finger moved beyond [`TOUCH_SLOP`]; then it is a drag.
    pub axis: Option<Axis>,
    /// Velocity in dp/s (meaningful on `Move`/`Up`).
    pub vx: f32,
    pub vy: f32,
    pub time: Instant,
}

impl Touch {
    pub fn dx(&self) -> f32 {
        self.x - self.start_x
    }
    pub fn dy(&self) -> f32 {
        self.y - self.start_y
    }
    /// A finger lifted without dragging.
    pub fn is_tap(&self) -> bool {
        self.phase == Phase::Up && self.axis.is_none()
    }
    /// The finger is down and has not started dragging (show press feedback).
    pub fn is_press(&self) -> bool {
        matches!(self.phase, Phase::Down | Phase::Move) && self.axis.is_none()
    }
    /// The press ended or turned into a drag (clear press feedback).
    pub fn press_ended(&self) -> bool {
        !self.is_press()
    }
}

#[derive(Default)]
struct Tracker {
    active: bool,
    start: (f32, f32),
    axis: Option<Axis>,
    /// Recent samples for the release velocity.
    samples: Vec<(Instant, f32, f32)>,
}

impl Tracker {
    fn last(&self) -> (f32, f32) {
        self.samples.last().map_or(self.start, |s| (s.1, s.2))
    }

    fn event(&mut self, phase: Phase, x: f32, y: f32, now: Instant) -> Option<Touch> {
        match phase {
            Phase::Down => {
                *self = Tracker { active: true, start: (x, y), axis: None, samples: vec![(now, x, y)] };
            }
            _ if !self.active => return None,
            Phase::Move | Phase::Up => {
                if self.axis.is_none() {
                    let (dx, dy) = (x - self.start.0, y - self.start.1);
                    if dx.abs() > TOUCH_SLOP || dy.abs() > TOUCH_SLOP {
                        self.axis = Some(if dx.abs() > dy.abs() { Axis::Horizontal } else { Axis::Vertical });
                    }
                }
                self.samples.push((now, x, y));
                // Keep the last 100 ms (and at least two samples).
                while self.samples.len() > 2 && now.duration_since(self.samples[0].0) > Duration::from_millis(100) {
                    self.samples.remove(0);
                }
            }
            Phase::Cancel => {}
        }
        let (vx, vy) = match (self.samples.first(), self.samples.last()) {
            (Some(a), Some(b)) if b.0 > a.0 => {
                let dt = b.0.duration_since(a.0).as_secs_f32();
                ((b.1 - a.1) / dt, (b.2 - a.2) / dt)
            }
            _ => (0.0, 0.0),
        };
        let t = Touch { phase, x, y, start_x: self.start.0, start_y: self.start.1, axis: self.axis, vx, vy, time: now };
        if matches!(phase, Phase::Up | Phase::Cancel) {
            self.active = false;
        }
        Some(t)
    }
}

/// A two-finger gesture: starts when a second finger touches while the
/// first is down (the first finger's touch is then cancelled), ends when
/// either lifts. `scale` is the finger distance relative to the start;
/// `(x, y)` the midpoint now, `(start_x, start_y)` at the start.
#[derive(Debug, Clone, Copy)]
pub struct Pinch {
    pub phase: Phase,
    pub x: f32,
    pub y: f32,
    pub start_x: f32,
    pub start_y: f32,
    pub scale: f32,
    pub time: Instant,
}

impl Pinch {
    pub fn dx(&self) -> f32 {
        self.x - self.start_x
    }
    pub fn dy(&self) -> f32 {
        self.y - self.start_y
    }
}

#[derive(Debug, Clone, Copy)]
struct PinchStart {
    dist: f32,
    center: (f32, f32),
}

// ---------------------------------------------------------------------------
// Text input

/// What kind of text a field takes (keyboard layout hint).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Purpose {
    #[default]
    Normal,
    Password,
    Number,
    Url,
    Email,
}

/// The focused text field, as the keyboard should see it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextState {
    pub text: String,
    /// Cursor, byte offset into `text`.
    pub cursor: usize,
    pub purpose: Purpose,
    /// The field on screen (window coordinates), so the shell can keep it visible.
    pub rect: Rect,
}

/// Edits from the on-screen keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextEvent {
    /// Insert at the cursor.
    Insert(String),
    /// Delete this many bytes before the cursor.
    DeleteBefore(usize),
    /// Backspace key.
    Backspace,
    /// Enter key.
    Enter,
}

// ---------------------------------------------------------------------------
// Hardware keyboard and mouse (a docked desktop)

/// Modifier keys held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The Super / Windows key.
    pub logo: bool,
}

/// Evdev key codes (what [`Key::code`] holds) and mouse buttons.
pub mod keys {
    pub const ESC: u32 = 1;
    pub const BACKSPACE: u32 = 14;
    pub const TAB: u32 = 15;
    pub const ENTER: u32 = 28;
    pub const KP_ENTER: u32 = 96;
    pub const F5: u32 = 63;
    pub const F6: u32 = 64;
    pub const HOME: u32 = 102;
    pub const UP: u32 = 103;
    pub const PAGE_UP: u32 = 104;
    pub const LEFT: u32 = 105;
    pub const RIGHT: u32 = 106;
    pub const END: u32 = 107;
    pub const DOWN: u32 = 108;
    pub const PAGE_DOWN: u32 = 109;
    pub const DELETE: u32 = 111;
    /// Browser back / forward / refresh keys of some keyboards and mice.
    pub const BACK: u32 = 158;
    pub const FORWARD: u32 = 159;
    pub const REFRESH: u32 = 173;
    pub const BTN_LEFT: u32 = 0x110;
    pub const BTN_RIGHT: u32 = 0x111;
    pub const BTN_MIDDLE: u32 = 0x112;
    /// The thumb buttons: back and forward.
    pub const BTN_SIDE: u32 = 0x113;
    pub const BTN_EXTRA: u32 = 0x114;

    /// Modifier keys (shift, ctrl, alt, super, caps lock).
    pub fn is_modifier(code: u32) -> bool {
        matches!(code, 29 | 42 | 54 | 56 | 58 | 97 | 100 | 125 | 126)
    }
}

/// A key of a hardware keyboard (or one the shell sends, like Escape for back) went down or up. See [`Page::key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Evdev code ([`keys`]).
    pub code: u32,
    /// What it types (US layout, with Shift and Caps Lock applied), if anything.
    pub ch: Option<char>,
    pub pressed: bool,
    /// An automatic repeat of a held key.
    pub repeat: bool,
    pub mods: Mods,
}

/// The mouse, for pages that handle it themselves ([`Page::pointer`]). Positions are window dp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerEvent {
    /// Moved (with or without buttons held).
    Motion { x: f32, y: f32 },
    /// A button (`keys::BTN_*`) went down or up.
    Button { x: f32, y: f32, button: u32, pressed: bool },
    /// The wheel turned or a touchpad scrolled, by (dx, dy) dp; positive dy = towards the user (scroll down).
    /// `discrete`: a notched wheel (not a touchpad's continuous deltas).
    Wheel { x: f32, y: f32, dx: f32, dy: f32, discrete: bool },
    /// The pointer left the window.
    Leave,
}

/// The mouse cursor over the window ([`Cx::set_cursor`]), as cursor-shape-v1 names them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Default,
    /// The hand, over links.
    Pointer,
    Text,
    Crosshair,
    Move,
    Wait,
    Progress,
    NotAllowed,
    EwResize,
    NsResize,
    NwseResize,
    NeswResize,
    Grab,
    Grabbing,
    Help,
    ZoomIn,
    ZoomOut,
    Hidden,
}

// ---------------------------------------------------------------------------
// Pages

/// Wakes the UI thread from another thread (data arrived). Cheap to clone.
#[derive(Clone)]
pub struct Waker(Arc<dyn Fn() + Send + Sync>);

impl Waker {
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Waker(Arc::new(f))
    }
    /// A waker that does nothing (tests).
    pub fn noop() -> Self {
        Waker::new(|| {})
    }
    /// Run [`Page::wake`] of the top page on the UI thread soon.
    pub fn wake(&self) {
        (self.0)()
    }
}


#[derive(Default)]
struct Requests {
    push: Vec<Box<dyn Page>>,
    pop: bool,
    exit: bool,
    keyboard: Option<Option<TextState>>,
    /// The selection's other end for the last `keyboard` state (byte offset).
    anchor: Option<usize>,
    wake_at: Option<Instant>,
    /// Text to put on the clipboard.
    copy: Option<String>,
    /// Paste: deliver the clipboard as [`TextEvent::Insert`].
    paste: bool,
    /// Something can be pasted (set by the window).
    can_paste: bool,
    /// A new mouse cursor.
    cursor: Option<Cursor>,
    /// A new window title.
    title: Option<String>,
}

/// What a page can ask of the app while handling an event or painting.
pub struct Cx<'a> {
    /// The current time (use it for every animation, never `Instant::now()`).
    pub now: Instant,
    /// Window size in dp.
    pub width: f32,
    pub height: f32,
    /// Modifier keys held (hardware keyboard).
    pub mods: Mods,
    scene: &'a mut Scene,
    req: &'a mut Requests,
    waker: &'a Waker,
    group: GroupId,
}

impl<'a> Cx<'a> {
    /// The layers and groups (move, fade, invalidate, create...).
    pub fn scene(&mut self) -> &mut Scene {
        self.scene
    }

    /// This page's root group.
    pub fn page_group(&self) -> GroupId {
        self.group
    }

    /// A new painted layer (black background) in this page's group.
    pub fn layer(&mut self, name: &'static str, rect: Rect, z: i32) -> LayerId {
        self.scene.layer(name, self.group, rect, z, Fill::Painted(Some(color::BACKGROUND)))
    }

    /// A new layer in `group` with `fill`.
    pub fn layer_in(&mut self, group: GroupId, name: &'static str, rect: Rect, z: i32, fill: Fill) -> LayerId {
        self.scene.layer(name, group, rect, z, fill)
    }

    /// A sub-group of `parent` (this page's group if `None`).
    pub fn group(&mut self, parent: Option<GroupId>) -> GroupId {
        let p = parent.unwrap_or(self.group);
        self.scene.group(p, 0)
    }

    /// Repaint part of a layer (layer-local dp) or all of it.
    pub fn invalidate(&mut self, layer: LayerId, area: Option<Rect>) {
        self.scene.invalidate(layer, area);
    }

    /// Repaint all of this page's layers (big changes only).
    pub fn redraw(&mut self) {
        let g = self.group;
        let ids: Vec<LayerId> = self.scene.layer_ids().filter(|l| self.scene.layer_group(*l).is_some_and(|lg| self.scene.group_within(lg, g))).collect();
        for l in ids {
            self.scene.invalidate(l, None);
        }
    }

    /// Repaint `rect` (page coordinates) wherever this page's layers cover it.
    pub fn redraw_rect(&mut self, rect: Rect) {
        let g = self.group;
        let ids: Vec<LayerId> = self.scene.layer_ids().filter(|l| self.scene.layer_group(*l).is_some_and(|lg| self.scene.group_within(lg, g))).collect();
        for l in ids {
            let lg = self.scene.layer_group(l).unwrap_or(g);
            let xf = self.scene.xform_within(lg, g);
            let lr = self.scene.layer_rect(l);
            // Page -> layer-local (groups inside pages only translate).
            let local = Rect::new(rect.x - xf.dx - lr.x, rect.y - xf.dy - lr.y, rect.w, rect.h);
            self.scene.invalidate(l, Some(local));
        }
    }

    /// Open a page on top (with the push transition).
    pub fn push(&mut self, page: Box<dyn Page>) {
        self.req.push.push(page);
    }
    /// Close this page (as the back key does).
    pub fn pop(&mut self) {
        self.req.pop = true;
    }
    /// Quit the app.
    pub fn exit(&mut self) {
        self.req.exit = true;
    }
    /// Show the on-screen keyboard for a field / update what it sees
    /// (`Some`), or hide it (`None`).
    pub fn keyboard(&mut self, state: Option<TextState>) {
        self.req.keyboard = Some(state);
        self.req.anchor = None;
    }
    /// Like [`Cx::keyboard`] with a selection from `anchor` to the state's
    /// cursor (byte offsets), so the keyboard sees what is selected.
    pub fn keyboard_selection(&mut self, state: TextState, anchor: usize) {
        self.req.keyboard = Some(Some(state));
        self.req.anchor = Some(anchor);
    }
    /// Put text on the clipboard.
    pub fn set_clipboard(&mut self, text: String) {
        self.req.copy = Some(text);
    }
    /// Ask for the clipboard: it arrives as [`TextEvent::Insert`] for the
    /// focused field.
    pub fn paste(&mut self) {
        self.req.paste = true;
    }
    /// The clipboard holds text (best effort: the window knows what is offered).
    pub fn can_paste(&self) -> bool {
        self.req.can_paste
    }
    /// The mouse cursor to show over the window (a docked desktop).
    pub fn set_cursor(&mut self, cursor: Cursor) {
        self.req.cursor = Some(cursor);
    }
    /// The window's title (a desktop shows it in the title bar and the taskbar).
    pub fn set_title(&mut self, title: &str) {
        self.req.title = Some(title.to_owned());
    }
    /// For threads that produce data: wakes the top page.
    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }
    /// Call the top page's [`Page::wake`] once after `after` (no frames in
    /// between). The earliest pending request wins.
    pub fn wake_after(&mut self, after: Duration) {
        let at = self.now + after;
        self.req.wake_at = Some(self.req.wake_at.map_or(at, |w| w.min(at)));
    }
}

/// One screen of an app.
///
/// A page makes its layers in [`Page::init`] (or gets one full-window layer
/// if it makes none), paints them in [`Page::paint`] when the toolkit asks
/// (only the invalidated `area`), and animates by moving/fading layers in
/// [`Page::frame`].
pub trait Page {
    /// Create layers and widgets' layers. Runs again (after all the page's
    /// layers were freed) if the window size or scale changes.
    fn init(&mut self, _cx: &mut Cx) {}
    /// Paint `area` (layer-local dp) of `layer`. The canvas uses
    /// layer-local coordinates, is clipped to `area` and already filled
    /// with the layer's background.
    fn paint(&mut self, layer: LayerId, c: &mut Canvas, area: Rect, cx: &mut Cx);
    /// Once per frame (after events, and every frame while
    /// [`Page::animating`], plus one more): move/fade layers, invalidate
    /// small regions that change.
    fn frame(&mut self, _cx: &mut Cx) {}
    /// A touch of the single tracked contact.
    fn touch(&mut self, _t: &Touch, _cx: &mut Cx) {}
    /// A two-finger pinch (zoom). The single-finger touch before it was
    /// cancelled.
    fn pinch(&mut self, _p: &Pinch, _cx: &mut Cx) {}
    /// Back (Escape from the shell's nav bar). Return `true` if handled;
    /// otherwise the page is popped (the app quits from its first page).
    fn back(&mut self, _cx: &mut Cx) -> bool {
        false
    }
    /// An edit from the keyboard for the focused field.
    fn text(&mut self, _e: TextEvent, _cx: &mut Cx) {}
    /// Woken by a [`Waker`] or by [`Page::timer`] expiring.
    fn wake(&mut self, _cx: &mut Cx) {}
    /// Something moves: run [`Page::frame`] every display frame.
    fn animating(&self, _now: Instant) -> bool {
        false
    }
    /// Call [`Page::wake`] after this long without other wake-ups.
    fn timer(&self) -> Option<Duration> {
        None
    }
    /// The page became the top page again (after a pop above it).
    fn shown(&mut self, _cx: &mut Cx) {}
    /// A key of a hardware keyboard, pressed (also for repeats) or released, before the toolkit's own handling.
    /// Return `true` if handled; otherwise a press is handled as before: Escape = [`Page::back`], Backspace and
    /// Enter = [`Page::text`], and keys that type a character (without Ctrl, Alt or Super) = [`TextEvent::Insert`].
    fn key(&mut self, _k: &Key, _cx: &mut Cx) -> bool {
        false
    }
    /// The mouse. Return `true` to handle it yourself; otherwise it acts as a finger: the left button is a touch
    /// (a click is a tap, a drag a drag) and the wheel a short drag. Whether a left-button press was handled decides
    /// where the moves and the release until the button comes up go.
    fn pointer(&mut self, _e: &PointerEvent, _cx: &mut Cx) -> bool {
        false
    }
}

/// Where layer pixels live: shm buffers (window) or pixmaps (harness).
pub trait Backend {
    /// Pixel order of the buffers (Wayland ARGB8888 is BGRA in memory).
    fn bgra(&self) -> bool;
    /// Up-to-date writable pixels of a painted layer, `pw` x `ph` device
    /// pixels, allocated on first use.
    fn pixels(&mut self, id: LayerId, pw: u32, ph: u32) -> Option<&mut [u8]>;
    /// `rect` (device px) of the layer changed in the pixels just handed out.
    fn damaged(&mut self, id: LayerId, rect: IRect);
    /// The layer is gone.
    fn destroy(&mut self, id: LayerId);
}

// ---------------------------------------------------------------------------
// Stack

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Push,
    Pop,
}

struct Entry {
    page: Box<dyn Page>,
    group: GroupId,
}

struct Transition {
    kind: Kind,
    start: Instant,
    /// The page leaving on a pop (freed at the end).
    leaving: Option<Entry>,
}

fn total() -> Duration {
    Duration::from_millis((motion::PAGE_OUT + motion::PAGE_IN) as u64)
}

pub struct Stack {
    pages: Vec<Entry>,
    scene: Scene,
    tracker: Tracker,
    req: Requests,
    waker: Waker,
    trans: Option<Transition>,
    /// Something happened since the last frame.
    events: bool,
    animating_last: bool,
    painted_accent: u32,
    exit: bool,
    last_wake: Instant,
    /// [`Cx::wake_after`] deadline.
    deadline: Option<Instant>,
    /// Last position of the first finger and of the second (if down).
    primary: Option<(f32, f32)>,
    second: Option<(f32, f32)>,
    pinch: Option<PinchStart>,
    /// Modifier keys held.
    mods: Mods,
    /// Sum of painted pixels since start (stats).
    pub total_painted: u64,
}

impl Stack {
    pub fn new(root: Box<dyn Page>, waker: Waker, now: Instant) -> Self {
        let mut s = Stack {
            pages: Vec::new(),
            scene: Scene::new(360.0, 730.0, 3.0),
            tracker: Tracker::default(),
            req: Requests::default(),
            waker,
            trans: None,
            events: true,
            animating_last: false,
            painted_accent: theme::generation(),
            exit: false,
            last_wake: now,
            deadline: None,
            primary: None,
            second: None,
            pinch: None,
            mods: Mods::default(),
            total_painted: 0,
        };
        s.open(root, now);
        s
    }

    pub(crate) fn scene_mut(&mut self) -> &mut Scene {
        &mut self.scene
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Without wp_viewporter the window cannot crop/scale layers.
    pub fn set_has_viewport(&mut self, on: bool) {
        self.scene.has_viewport = on;
    }

    /// Window size (dp) and device scale. Rebuilds every page's layers if
    /// either changed.
    pub fn resize(&mut self, width: f32, height: f32, scale: f32, now: Instant) {
        if (width, height, scale) == (self.scene.width, self.scene.height, self.scene.scale) {
            return;
        }
        self.scene.width = width;
        self.scene.height = height;
        self.scene.scale = scale;
        for i in 0..self.pages.len() {
            let g = self.pages[i].group;
            self.scene.free_group(g);
            let g = self.scene.group(Scene::ROOT, (i as i32 + 1) * 1000);
            self.pages[i].group = g;
            self.init_page(i, now);
            if i + 1 < self.pages.len() {
                self.scene.show_group(g, false);
            }
        }
        if let Some(t) = self.trans.take() {
            if let Some(l) = t.leaving {
                self.scene.free_group(l.group);
            }
        }
        self.events = true;
    }

    pub fn size(&self) -> (f32, f32) {
        (self.scene.width, self.scene.height)
    }

    pub fn depth(&self) -> usize {
        self.pages.len()
    }

    pub fn exit_requested(&self) -> bool {
        self.exit
    }

    pub fn take_keyboard(&mut self) -> Option<Option<TextState>> {
        self.req.keyboard.take()
    }

    /// The selection anchor sent with the last state from [`Stack::take_keyboard`].
    pub fn keyboard_anchor(&self) -> Option<usize> {
        self.req.anchor
    }

    /// Text a page copied.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.req.copy.take()
    }

    /// A page asked to paste.
    pub fn take_paste(&mut self) -> bool {
        std::mem::take(&mut self.req.paste)
    }

    /// Whether the clipboard has text (pages ask with [`Cx::can_paste`]).
    pub fn set_can_paste(&mut self, on: bool) {
        self.req.can_paste = on;
    }

    pub fn mark_dirty(&mut self) {
        self.events = true;
    }

    fn cx_for(&mut self, i: usize, now: Instant) -> Option<(&mut Box<dyn Page>, Cx<'_>)> {
        let (w, h) = (self.scene.width, self.scene.height);
        let e = self.pages.get_mut(i)?;
        Some((&mut e.page, Cx { now, width: w, height: h, mods: self.mods, scene: &mut self.scene, req: &mut self.req, waker: &self.waker, group: e.group }))
    }

    fn init_page(&mut self, i: usize, now: Instant) {
        if let Some((p, mut cx)) = self.cx_for(i, now) {
            p.init(&mut cx);
            let g = cx.group;
            let has = cx.scene.layer_ids().any(|l| cx.scene.layer_group(l).is_some_and(|lg| cx.scene.group_within(lg, g)));
            if !has {
                let r = Rect::new(0.0, 0.0, cx.width, cx.height);
                cx.layer("page", r, 0);
            }
        }
    }

    fn open(&mut self, page: Box<dyn Page>, now: Instant) {
        let g = self.scene.group(Scene::ROOT, (self.pages.len() as i32 + 1) * 1000);
        self.pages.push(Entry { page, group: g });
        let i = self.pages.len() - 1;
        self.init_page(i, now);
        if let Some((p, mut cx)) = self.cx_for(i, now) {
            p.shown(&mut cx);
        }
        self.req.push.clear();
        self.req.pop = false;
    }

    fn with_top<T>(&mut self, now: Instant, f: impl FnOnce(&mut dyn Page, &mut Cx) -> T) -> Option<T> {
        let i = self.pages.len().checked_sub(1)?;
        let (p, mut cx) = self.cx_for(i, now)?;
        let r = f(p.as_mut(), &mut cx);
        self.events = true;
        self.apply(now);
        Some(r)
    }

    fn apply(&mut self, now: Instant) {
        if std::mem::take(&mut self.req.exit) {
            self.exit = true;
        }
        if let Some(at) = self.req.wake_at.take() {
            self.deadline = Some(self.deadline.map_or(at, |d| d.min(at)));
        }
        let pushes = std::mem::take(&mut self.req.push);
        if std::mem::take(&mut self.req.pop) {
            self.pop(now);
        }
        for page in pushes {
            self.finish_transition();
            self.req.keyboard = Some(None);
            self.req.cursor = Some(Cursor::Default);
            self.open(page, now);
            self.trans = Some(Transition { kind: Kind::Push, start: now, leaving: None });
            self.animate_transition(now);
        }
    }

    fn pop(&mut self, now: Instant) {
        if self.pages.len() <= 1 {
            self.exit = true;
            return;
        }
        self.finish_transition();
        self.req.keyboard = Some(None);
        self.req.cursor = Some(Cursor::Default);
        let leaving = self.pages.pop();
        if let Some(e) = self.pages.last() {
            self.scene.show_group(e.group, true);
        }
        self.trans = Some(Transition { kind: Kind::Pop, start: now, leaving });
        if let Some((p, mut cx)) = self.cx_for(self.pages.len() - 1, now) {
            p.shown(&mut cx);
        }
        self.req.push.clear();
        self.req.pop = false;
        self.animate_transition(now);
    }

    /// End the running transition at once (its end state).
    fn finish_transition(&mut self) {
        let Some(t) = self.trans.take() else { return };
        let n = self.pages.len();
        if let Some(l) = t.leaving {
            self.scene.free_group(l.group);
        }
        if t.kind == Kind::Push && n >= 2 {
            let g = self.pages[n - 2].group;
            self.scene.show_group(g, false);
            self.scene.set_group_xform(g, Xform::IDENTITY);
        }
        if let Some(e) = self.pages.last() {
            self.scene.show_group(e.group, true);
            self.scene.set_group_xform(e.group, Xform::IDENTITY);
        }
    }

    fn animate_transition(&mut self, now: Instant) {
        let Some(t) = &self.trans else { return };
        let ms = now.saturating_duration_since(t.start).as_secs_f32() * 1000.0;
        if ms >= total().as_secs_f32() * 1000.0 {
            self.finish_transition();
            return;
        }
        let n = self.pages.len();
        let top = self.pages[n - 1].group;
        let (out, inn) = match t.kind {
            Kind::Push => (self.pages.get(n.wrapping_sub(2)).map(|e| e.group), top),
            Kind::Pop => (t.leaving.as_ref().map(|e| e.group), top),
        };
        let kind = t.kind;
        let out_ms = motion::PAGE_OUT as f32;
        if ms < out_ms {
            let p = motion::EASE_IN.apply(ms / out_ms);
            if let Some(o) = out {
                self.scene.show_group(o, true);
                let xf = match kind {
                    Kind::Push => Xform { dx: 0.0, dy: 0.0, sx: 1.0 - 0.35 * p, alpha: 1.0 - p },
                    Kind::Pop => Xform { dx: motion::SLIDE * p, dy: 0.0, sx: 1.0, alpha: 1.0 - p },
                };
                self.scene.set_group_xform(o, xf);
            }
            self.scene.set_group_xform(inn, Xform { dx: 0.0, dy: 0.0, sx: 1.0, alpha: 0.0 });
        } else {
            let p = motion::EASE_OUT.apply((ms - out_ms) / motion::PAGE_IN as f32);
            if let Some(o) = out {
                self.scene.show_group(o, false);
            }
            let xf = match kind {
                Kind::Push => Xform { dx: motion::SLIDE * (1.0 - p), dy: 0.0, sx: 1.0, alpha: p },
                Kind::Pop => Xform { dx: 0.0, dy: 0.0, sx: 0.65 + 0.35 * p, alpha: p },
            };
            self.scene.set_group_xform(inn, xf);
        }
    }

    // ------------------------------------------------------------------
    // Input

    pub fn touch(&mut self, phase: Phase, x: f32, y: f32, now: Instant) {
        self.primary = match phase {
            Phase::Down | Phase::Move => Some((x, y)),
            Phase::Up | Phase::Cancel => None,
        };
        if self.pinch.is_some() {
            if phase != Phase::Down {
                let (a, b) = ((x, y), self.second.unwrap_or((x, y)));
                self.pinch_event(phase, a, b, now);
            }
            return;
        }
        let Some(t) = self.tracker.event(phase, x, y, now) else { return };
        if self.trans.is_some() {
            return;
        }
        self.with_top(now, |p, cx| p.touch(&t, cx));
    }

    /// Finger lifted (Wayland's `up` has no position: the last one is used).
    pub fn touch_up(&mut self, now: Instant) {
        let (x, y) = self.primary.unwrap_or_else(|| self.tracker.last());
        self.touch(Phase::Up, x, y, now);
    }

    pub fn touch_cancel(&mut self, now: Instant) {
        let (x, y) = self.primary.unwrap_or_else(|| self.tracker.last());
        self.touch(Phase::Cancel, x, y, now);
        self.touch2(Phase::Cancel, x, y, now);
    }

    /// The second finger (pinch). `Up`/`Cancel` positions may be the last known.
    pub fn touch2(&mut self, phase: Phase, x: f32, y: f32, now: Instant) {
        match phase {
            Phase::Down => {
                self.second = Some((x, y));
                let Some(a) = self.primary else { return };
                if self.trans.is_some() || !self.tracker.active {
                    return;
                }
                // The first finger's gesture ends here.
                if let Some(t) = self.tracker.event(Phase::Cancel, a.0, a.1, now) {
                    self.with_top(now, |p, cx| p.touch(&t, cx));
                }
                let dist = ((x - a.0).powi(2) + (y - a.1).powi(2)).sqrt().max(1.0);
                self.pinch = Some(PinchStart { dist, center: ((x + a.0) / 2.0, (y + a.1) / 2.0) });
                self.pinch_event(Phase::Down, a, (x, y), now);
            }
            Phase::Move => {
                if self.second.is_none() {
                    return;
                }
                self.second = Some((x, y));
                if let (Some(_), Some(a)) = (self.pinch, self.primary) {
                    self.pinch_event(Phase::Move, a, (x, y), now);
                }
            }
            Phase::Up | Phase::Cancel => {
                let b = self.second.take().unwrap_or((x, y));
                if self.pinch.is_some() {
                    let a = self.primary.unwrap_or(b);
                    self.pinch_event(phase, a, b, now);
                }
            }
        }
    }

    fn pinch_event(&mut self, phase: Phase, a: (f32, f32), b: (f32, f32), now: Instant) {
        let Some(st) = self.pinch else { return };
        let dist = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt().max(1.0);
        let p = Pinch { phase, x: (a.0 + b.0) / 2.0, y: (a.1 + b.1) / 2.0, start_x: st.center.0, start_y: st.center.1, scale: dist / st.dist, time: now };
        if matches!(phase, Phase::Up | Phase::Cancel) {
            self.pinch = None;
        }
        if self.trans.is_none() {
            self.with_top(now, |pg, cx| pg.pinch(&p, cx));
        }
    }

    /// A pinch is in progress.
    pub fn pinching(&self) -> bool {
        self.pinch.is_some()
    }

    /// Back key (Escape).
    pub fn back(&mut self, now: Instant) {
        if self.trans.is_some() {
            self.finish_transition();
        }
        let handled = self.with_top(now, |p, cx| p.back(cx)).unwrap_or(false);
        if !handled {
            self.pop(now);
        }
    }

    pub fn text(&mut self, e: TextEvent, now: Instant) {
        self.with_top(now, |p, cx| p.text(e, cx));
    }

    /// The modifier keys held now.
    pub fn set_mods(&mut self, mods: Mods) {
        self.mods = mods;
    }

    /// A hardware key for the top page ([`Page::key`]); `false` if it did not handle it.
    pub fn key(&mut self, k: &Key, now: Instant) -> bool {
        self.with_top(now, |p, cx| p.key(k, cx)).unwrap_or(false)
    }

    /// The mouse for the top page ([`Page::pointer`]); `false` if it did not handle it (or a page transition runs).
    pub fn pointer(&mut self, e: &PointerEvent, now: Instant) -> bool {
        if self.trans.is_some() {
            return false;
        }
        // Hovering changes nothing unless the page says so: no frame for it.
        let events = self.events;
        let r = self.with_top(now, |p, cx| p.pointer(e, cx)).unwrap_or(false);
        if matches!(e, PointerEvent::Motion { .. }) && !r {
            self.events = events;
        }
        r
    }

    /// The cursor a page asked for since the last call.
    pub fn take_cursor(&mut self) -> Option<Cursor> {
        self.req.cursor.take()
    }

    /// The window title a page asked for since the last call.
    pub fn take_title(&mut self) -> Option<String> {
        self.req.title.take()
    }

    /// A [`Waker`] fired or the timer expired.
    pub fn wake(&mut self, now: Instant) {
        self.last_wake = now;
        self.with_top(now, |p, cx| p.wake(cx));
    }

    pub fn timer(&self, now: Instant) -> Option<Duration> {
        let page = self.pages.last()?.page.timer().map(|t| (self.last_wake + t).saturating_duration_since(now));
        let deadline = self.deadline.map(|d| d.saturating_duration_since(now));
        match (page, deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn poll_timer(&mut self, now: Instant) {
        if self.deadline.is_some_and(|d| d <= now) {
            self.deadline = None;
            self.wake(now);
        } else if self.timer(now) == Some(Duration::ZERO) {
            self.wake(now);
        }
    }

    // ------------------------------------------------------------------
    // Frames

    pub fn animating(&self, now: Instant) -> bool {
        self.trans.is_some() || self.pages.last().is_some_and(|e| e.page.animating(now))
    }

    /// A frame should run now.
    pub fn needs_frame(&self, now: Instant) -> bool {
        self.events || self.animating_last || self.painted_accent != theme::generation() || self.animating(now)
    }

    /// Run one frame: transitions, the top page's `frame`, then paint the
    /// invalidated regions of visible layers into `be`. Afterwards the
    /// scene holds the new placements and [`Scene::stats`] what was painted.
    pub fn frame(&mut self, now: Instant, be: &mut dyn Backend) {
        self.scene.stats = Default::default();
        if self.painted_accent != theme::generation() {
            self.painted_accent = theme::generation();
            self.scene.invalidate_all();
        }
        self.animate_transition(now);
        if let Some(i) = self.pages.len().checked_sub(1) {
            if let Some((p, mut cx)) = self.cx_for(i, now) {
                p.frame(&mut cx);
            }
            self.apply(now);
        }
        self.paint_dirty(now, be);
        for id in std::mem::take(&mut self.scene.removed) {
            be.destroy(id);
        }
        self.total_painted += self.scene.stats.pixels();
        self.events = false;
        self.animating_last = self.animating(now);
    }

    /// Index of the page owning a layer group (`usize::MAX` = leaving page).
    fn owner(&self, g: GroupId) -> Option<(usize, GroupId)> {
        for (i, e) in self.pages.iter().enumerate() {
            if self.scene.group_within(g, e.group) {
                return Some((i, e.group));
            }
        }
        let l = self.trans.as_ref()?.leaving.as_ref()?;
        self.scene.group_within(g, l.group).then_some((usize::MAX, l.group))
    }

    fn paint_dirty(&mut self, now: Instant, be: &mut dyn Backend) {
        let scale = self.scene.scale;
        let top = self.pages.last().map(|e| e.group);
        let ids: Vec<LayerId> = self.scene.layer_ids().collect();
        for id in ids {
            let Some(l) = self.scene.l(id) else { continue };
            if l.dirty.is_empty() {
                continue;
            }
            let Some((owner, owner_group)) = self.owner(l.group) else { continue };
            // Paint what shows; also a fresh layer of the top page while its
            // page is still hidden by the transition (so it is ready).
            let shows = self.scene.placement(id).is_some()
                || (Some(owner_group) == top && self.scene.placement_in_page(id, owner_group))
                || (owner != usize::MAX && self.scene.is_eager(id));
            if !shows {
                continue;
            }
            let fill = l.fill;
            let name = l.name;
            let dirty = std::mem::take(&mut self.scene.layers[id.0 as usize].as_mut().unwrap().dirty);
            if self.scene.is_solid(id) {
                be.damaged(id, IRect { x: 0, y: 0, w: 1, h: 1 });
                continue;
            }
            if self.scene.is_external(id) {
                continue;
            }
            let (pw, ph) = self.scene.buffer_size(id);
            let bg = match fill {
                Fill::Painted(bg) => bg,
                Fill::Solid(c) => Some(c),
                Fill::Accent => Some(theme::accent()),
                Fill::External => None,
            };
            let bgra = be.bgra();
            for r in dirty {
                let x0 = ((r.x * scale).floor() as i32).clamp(0, pw as i32);
                let y0 = ((r.y * scale).floor() as i32).clamp(0, ph as i32);
                let x1 = ((r.right() * scale).ceil() as i32).clamp(0, pw as i32);
                let y1 = ((r.bottom() * scale).ceil() as i32).clamp(0, ph as i32);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                let d = IRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
                let area = Rect::new(x0 as f32 / scale, y0 as f32 / scale, d.w as f32 / scale, d.h as f32 / scale);
                let full = d.w as u32 == pw && d.h as u32 == ph;
                let (w, h) = (self.scene.width, self.scene.height);
                let page: &mut Box<dyn Page> = if owner == usize::MAX {
                    match self.trans.as_mut().and_then(|t| t.leaving.as_mut()) {
                        Some(e) => &mut e.page,
                        None => continue,
                    }
                } else {
                    &mut self.pages[owner].page
                };
                let mut cx = Cx { now, width: w, height: h, mods: self.mods, scene: &mut self.scene, req: &mut self.req, waker: &self.waker, group: owner_group };
                if full {
                    let Some(px) = be.pixels(id, pw, ph) else { continue };
                    let Some(mut c) = Canvas::new(px, pw, ph, scale, bgra) else { continue };
                    c.clear(bg.unwrap_or(Color::TRANSPARENT));
                    page.paint(id, &mut c, area, &mut cx);
                } else {
                    let Some(mut tmp) = Pixmap::new(d.w as u32, d.h as u32) else { continue };
                    {
                        let mut c = Canvas::on_pixmap(&mut tmp, scale, bgra);
                        if let Some(bg) = bg {
                            c.clear(bg);
                        }
                        c.translated(-area.x, -area.y, |c| page.paint(id, c, area, &mut cx));
                    }
                    let Some(px) = be.pixels(id, pw, ph) else { continue };
                    let stride = pw as usize * 4;
                    let row = d.w as usize * 4;
                    for (k, src) in tmp.data().chunks_exact(row).enumerate() {
                        let at = (d.y as usize + k) * stride + d.x as usize * 4;
                        px[at..at + row].copy_from_slice(src);
                    }
                }
                be.damaged(id, d);
                self.scene.stats.painted.push((id, name, d.area()));
            }
            if let Some(l) = self.scene.layers[id.0 as usize].as_mut() {
                l.fresh = false;
            }
        }
        // Requests made while painting (rare) are applied next frame.
        self.events |= !self.req.push.is_empty() || self.req.pop;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Probe {
        touches: Vec<Phase>,
        pinches: Vec<(Phase, f32)>,
        wakes: usize,
    }

    struct ProbePage(std::rc::Rc<std::cell::RefCell<Probe>>);

    impl Page for ProbePage {
        fn paint(&mut self, _: LayerId, _: &mut Canvas, _: Rect, _: &mut Cx) {}
        fn touch(&mut self, t: &Touch, cx: &mut Cx) {
            self.0.borrow_mut().touches.push(t.phase);
            if t.is_tap() {
                cx.wake_after(Duration::from_millis(300));
            }
        }
        fn pinch(&mut self, p: &Pinch, _: &mut Cx) {
            self.0.borrow_mut().pinches.push((p.phase, p.scale));
        }
        fn wake(&mut self, _: &mut Cx) {
            self.0.borrow_mut().wakes += 1;
        }
    }

    #[test]
    fn second_finger_cancels_the_touch_and_pinches() {
        let probe = std::rc::Rc::new(std::cell::RefCell::new(Probe::default()));
        let t0 = Instant::now();
        let mut s = Stack::new(Box::new(ProbePage(probe.clone())), Waker::noop(), t0);
        s.touch(Phase::Down, 100.0, 300.0, t0);
        s.touch2(Phase::Down, 200.0, 300.0, t0);
        s.touch2(Phase::Move, 300.0, 300.0, t0 + Duration::from_millis(16));
        s.touch(Phase::Move, 0.0, 300.0, t0 + Duration::from_millis(20));
        s.touch2(Phase::Up, 0.0, 0.0, t0 + Duration::from_millis(40));
        // The first finger lingers, then lifts: no stray touch events.
        s.touch(Phase::Move, 10.0, 300.0, t0 + Duration::from_millis(50));
        s.touch_up(t0 + Duration::from_millis(60));
        let p = probe.borrow();
        assert_eq!(p.touches, vec![Phase::Down, Phase::Cancel]);
        let phases: Vec<Phase> = p.pinches.iter().map(|x| x.0).collect();
        assert_eq!(phases, vec![Phase::Down, Phase::Move, Phase::Move, Phase::Up]);
        assert!((p.pinches[1].1 - 2.0).abs() < 1e-3 && (p.pinches[2].1 - 3.0).abs() < 1e-3, "{:?}", p.pinches);
    }

    #[test]
    fn wake_after_fires_once_at_its_time() {
        let probe = std::rc::Rc::new(std::cell::RefCell::new(Probe::default()));
        let t0 = Instant::now();
        let mut s = Stack::new(Box::new(ProbePage(probe.clone())), Waker::noop(), t0);
        assert_eq!(s.timer(t0), None);
        s.touch(Phase::Down, 100.0, 300.0, t0);
        s.touch(Phase::Up, 100.0, 300.0, t0);
        assert_eq!(s.timer(t0), Some(Duration::from_millis(300)));
        s.poll_timer(t0 + Duration::from_millis(200));
        assert_eq!(probe.borrow().wakes, 0);
        s.poll_timer(t0 + Duration::from_millis(300));
        s.poll_timer(t0 + Duration::from_millis(400));
        assert_eq!(probe.borrow().wakes, 1);
        assert_eq!(s.timer(t0 + Duration::from_millis(400)), None);
    }

    #[test]
    fn tracker_locks_axis_and_measures_velocity() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        t.event(Phase::Down, 100.0, 100.0, t0);
        let m = t.event(Phase::Move, 105.0, 101.0, t0 + Duration::from_millis(10)).unwrap();
        assert!(m.axis.is_none() && m.is_press());
        let m = t.event(Phase::Move, 60.0, 102.0, t0 + Duration::from_millis(30)).unwrap();
        assert_eq!(m.axis, Some(Axis::Horizontal));
        let u = t.event(Phase::Up, 40.0, 102.0, t0 + Duration::from_millis(40)).unwrap();
        assert!(!u.is_tap());
        assert!(u.vx < -1000.0, "{}", u.vx);
        t.event(Phase::Down, 10.0, 10.0, t0);
        assert!(t.event(Phase::Up, 12.0, 11.0, t0 + Duration::from_millis(50)).unwrap().is_tap());
    }
}
