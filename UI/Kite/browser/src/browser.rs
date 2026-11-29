//! The browser window: the page (frames from Ladybird, shown as they are on an
//! external layer) above a Metro address bar along the bottom.
//!
//! Touch: a tap is a click; a drag scrolls the page the way a touchpad does
//! (precise wheel deltas, which Ladybird's compositor scrolls off the main
//! thread), a flick keeps scrolling with momentum, two fingers zoom. The
//! nav bar's back goes back in the page's history.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use metro_ui::{
    controls, glyph, keys,
    theme::{self, color, typo},
    Canvas, Cursor, Cx, ExternalFrame, Fill, Key, LayerId, Page, Phase, Pinch, PointerEvent, ProgressDots, Purpose, Rect, TextEvent, TextField,
    TextState, Touch,
};

use crate::{
    scroll,
    ffi::{self, Event, Key as PageKey, Pointer, ScrollPhase},
    settings::{SettingsPage, SharedRef},
};

/// The address bar along the bottom (dp).
const BAR_H: f32 = 56.0;
/// A window at least this wide (dp) gets the desktop layout: the bar along the top with back, forward and reload, the
/// menu dropping down at the right, a desktop user agent.
const WIDE: f32 = 720.0;
/// The desktop layout's bar (dp).
const DESKTOP_BAR_H: f32 = 44.0;
/// The desktop menu's width (dp).
const DESKTOP_MENU_W: f32 = 300.0;
/// The user agents of the two layouts (Ladybird's presets).
const MOBILE_UA: &str = "Chrome Android Mobile";
const DESKTOP_UA: &str = "Chrome Linux Desktop";
/// Pixels a wheel notch scrolls per unit of the compositor's axis value (15 a notch: about 100 px, as other browsers).
const WHEEL_NOTCH_SCALE: f32 = 6.5;
/// Clicks this close in time and place count as a double (triple...) click.
const MULTI_CLICK: Duration = Duration::from_millis(400);
/// A field focused this soon after a tap on the page was tapped by the user.
const TAP_FOCUS: Duration = Duration::from_millis(1500);
/// After a tap on the page while one of its fields has the focus, wait this long for the page to report a focus
/// change before raising the keyboard for that field.
const TAP_FOCUS_CHECK: Duration = Duration::from_millis(250);
const START_PAGE: &str = "https://duckduckgo.com/";
/// A lift faster than this (dp/s) starts a fling.
const FLING_START: f32 = 55.0;
/// The "..." menu: rows sliding up from behind the address bar.
const MENU_ROW: f32 = 48.0;
const MENU_PAD: f32 = 8.0;
const MENU_SLIDE: Duration = Duration::from_millis(180);

/// What is under a point of the address bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarHit {
    Back,
    Forward,
    Reload,
    More,
    Address,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuItem {
    Forward,
    /// Add the page to bookmarks, or remove it.
    Bookmark,
    Bookmarks,
    History,
    Downloads,
    Settings,
}

const MENU: [(MenuItem, &str); 6] = [
    (MenuItem::Forward, "forward"),
    (MenuItem::Bookmark, "add to bookmarks"),
    (MenuItem::Bookmarks, "bookmarks"),
    (MenuItem::History, "history"),
    (MenuItem::Downloads, "downloads"),
    (MenuItem::Settings, "settings"),
];

fn menu_h() -> f32 {
    MENU_PAD * 2.0 + MENU_ROW * MENU.len() as f32
}

/// The menu sliding open (`open` true) or shut since `since`.
struct MenuState {
    open: bool,
    since: Instant,
    pressed: Option<usize>,
}

/// A fling, and where on the page it scrolls.
struct Fling {
    curve: scroll::Fling,
    x: i32,
    y: i32,
}

pub struct Browser {
    shared: SharedRef,
    view: Option<u64>,
    requested_view: bool,
    initial_url: Option<String>,
    scale: f32,
    width: f32,
    height: f32,
    page: Option<LayerId>,
    bar: Option<LayerId>,
    dots: ProgressDots,

    /// Image (page id, bitmap id) <-> external frame key.
    keys: HashMap<(u64, i32), u64>,
    images: HashMap<u64, (u64, i32)>,
    next_key: u64,

    url: String,
    title: String,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    /// A text field of the page has focus (the keyboard types into the page).
    page_text: bool,
    /// The page's focused field and its caret (window dp), while the keyboard is down for it.
    page_caret: Option<Rect>,
    /// The keyboard is up for a field of the page.
    page_keyboard: bool,
    /// The last tap on the page: a field focused soon after it was tapped (a page focusing a field by itself,
    /// like a search box on load, does not raise the keyboard).
    last_page_tap: Option<Instant>,
    address: TextField,
    /// The bar button under the finger (or the mouse button), and under the mouse.
    pressed: Option<BarHit>,
    hover: Option<BarHit>,
    /// The mouse: over the page (it gets moves and the cursor the page wants), the buttons held for the page, the
    /// last click (time, place, count) for double clicks.
    mouse_in_page: bool,
    mouse_buttons: i32,
    last_click: Option<(Instant, f32, f32, i32)>,
    page_cursor: Cursor,
    /// The user agent the engine has (desktop or mobile), once set.
    desktop_ua: Option<bool>,
    /// KITE_BROWSER_TEST_INPUT=1: the next step of the scripted mouse and keyboard check and when it is due.
    test_input: Option<(usize, Instant)>,
    menu_layer: Option<LayerId>,
    menu: Option<MenuState>,

    scrolling: Option<(f32, f32)>,
    /// The finger while it drags the page: resampled at each display frame, so every frame scrolls by a steady amount
    /// (one scroll event per frame, never queued behind each other in the engine).
    tracker: scroll::Tracker,
    /// The page has the finger's press (pointerdown, :active) and gets its release or a cancel.
    pressing: bool,
    fling: Option<Fling>,
    pinch_scale: Option<f32>,
    /// KITE_BROWSER_STATS=1: frames per second and the longest gap, each second with frames.
    stats: Option<FrameStats>,
}

#[derive(Default)]
struct FrameStats {
    since: Option<Instant>,
    last: Option<Instant>,
    frames: u32,
    longest_gap_ms: u128,
    /// Frames that came more than 20 ms after the one before (a refresh skipped: judder).
    late: u32,
    released: u32,
    /// When the oldest scroll not yet answered by a frame was sent.
    scroll_sent: Option<Instant>,
    latencies_ms: Vec<u128>,
    /// A tap sent and not yet answered by a frame.
    tap_sent: Option<Instant>,
    load_started: Option<Instant>,
    first_frame_logged: bool,
}

/// When the process started (for the time to the first frame).
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

pub fn note_process_start() {
    STARTED.get_or_init(Instant::now);
}

impl FrameStats {
    fn frame(&mut self, now: Instant) {
        let since = *self.since.get_or_insert(now);
        if let Some(last) = self.last {
            let gap = now.duration_since(last).as_millis();
            self.longest_gap_ms = self.longest_gap_ms.max(gap);
            if (21..200).contains(&gap) {
                self.late += 1;
            }
        }
        self.last = Some(now);
        self.frames += 1;
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            if let Some(start) = STARTED.get() {
                eprintln!("kite-browser: first frame {} ms after start", now.duration_since(*start).as_millis());
            }
        }
        if let Some(tap) = self.tap_sent.take() {
            eprintln!("kite-browser: tap to frame {} ms", now.duration_since(tap).as_millis());
        }
        if let Some(sent) = self.scroll_sent.take() {
            self.latencies_ms.push(now.duration_since(sent).as_millis());
        }
        if now.duration_since(since) >= Duration::from_secs(1) {
            let mut l = std::mem::take(&mut self.latencies_ms);
            l.sort_unstable();
            let latency = if l.is_empty() { String::new() } else { format!(", scroll to frame median {} ms, worst {} ms", l[l.len() / 2], l[l.len() - 1]) };
            eprintln!("kite-browser: {} frames/s, {} late, longest gap {} ms, {} handed back{latency}", self.frames, self.late, self.longest_gap_ms, self.released);
            *self = FrameStats { last: Some(now), first_frame_logged: true, ..Default::default() };
        }
    }
}

impl Browser {
    pub fn new(initial_url: Option<String>) -> Self {
        let shared = SharedRef::default();
        {
            let mut s = shared.borrow_mut();
            s.history = crate::store::History::load();
            s.bookmarks = crate::store::Bookmarks::load();
        }
        Browser {
            shared,
            view: None,
            requested_view: false,
            initial_url,
            scale: 3.0,
            width: 360.0,
            height: 730.0,
            page: None,
            bar: None,
            dots: ProgressDots::new(),
            keys: HashMap::new(),
            images: HashMap::new(),
            next_key: 1,
            url: String::new(),
            title: String::new(),
            loading: false,
            can_back: false,
            can_forward: false,
            page_text: false,
            page_caret: None,
            page_keyboard: false,
            last_page_tap: None,
            address: TextField::new("search or type an address", Purpose::Url),
            pressed: None,
            hover: None,
            mouse_in_page: false,
            mouse_buttons: 0,
            last_click: None,
            page_cursor: Cursor::Default,
            desktop_ua: None,
            test_input: None,
            menu_layer: None,
            menu: None,
            scrolling: None,
            tracker: scroll::Tracker::default(),
            pressing: false,
            fling: None,
            pinch_scale: None,
            stats: std::env::var_os("KITE_BROWSER_STATS").map(|_| FrameStats::default()),
        }
    }

    /// Ask for the page's view once the engine is up (it starts while the window shows).
    fn request_view(&mut self) {
        if self.requested_view || !ffi::engine_up() || self.page.is_none() {
            return;
        }
        self.requested_view = true;
        let (w, h) = self.viewport_px();
        ffi::create_view(w, h, self.scale as f64);
    }

    /// The desktop layout (a wide window).
    fn wide(&self) -> bool {
        self.width >= WIDE
    }

    fn bar_h(&self) -> f32 {
        if self.wide() {
            DESKTOP_BAR_H
        } else {
            BAR_H
        }
    }

    fn page_h(&self) -> f32 {
        (self.height - self.bar_h()).max(1.0)
    }

    /// Where the page starts (below the bar on the desktop).
    fn page_y(&self) -> f32 {
        if self.wide() {
            self.bar_h()
        } else {
            0.0
        }
    }

    /// Where the bar starts (at the bottom on the phone).
    fn bar_y(&self) -> f32 {
        if self.wide() {
            0.0
        } else {
            self.page_h()
        }
    }

    fn in_bar(&self, y: f32) -> bool {
        y >= self.bar_y() && y < self.bar_y() + self.bar_h()
    }

    fn viewport_px(&self) -> (i32, i32) {
        ((self.width * self.scale).round() as i32, (self.page_h() * self.scale).round() as i32)
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    /// A window point on the page, in the page's device pixels.
    fn page_px(&self, x: f32, y: f32) -> (i32, i32) {
        (self.px(x), self.px(y - self.page_y()))
    }

    /// Back, forward and reload of the desktop bar: their centres (bar-local).
    fn nav_center(&self, i: usize) -> (f32, f32) {
        (24.0 + 40.0 * i as f32, self.bar_h() / 2.0)
    }

    fn address_rect(&self) -> Rect {
        if self.wide() {
            let x = self.nav_center(2).0 + 32.0;
            Rect::new(x, 6.0, (self.width - x - 52.0).max(40.0), self.bar_h() - 12.0)
        } else {
            Rect::new(12.0, 8.0, self.width - 12.0 - 96.0, 40.0)
        }
    }

    /// The reload/stop button's centre (bar-local).
    fn button_center(&self) -> (f32, f32) {
        if self.wide() {
            self.nav_center(2)
        } else {
            (self.width - 64.0, BAR_H / 2.0)
        }
    }

    /// The "..." button at the right end of the bar.
    fn more_rect(&self) -> Rect {
        if self.wide() {
            Rect::new(self.width - 44.0, 0.0, 44.0, self.bar_h())
        } else {
            Rect::new(self.width - 36.0, 0.0, 36.0, BAR_H)
        }
    }

    /// What is at window point (x, y) of the bar.
    fn bar_hit(&self, x: f32, y: f32) -> Option<BarHit> {
        if !self.in_bar(y) {
            return None;
        }
        let ly = y - self.bar_y();
        if self.more_rect().contains(x, ly) {
            return Some(BarHit::More);
        }
        if self.wide() {
            for (i, hit) in [BarHit::Back, BarHit::Forward, BarHit::Reload].into_iter().enumerate() {
                let (cx, cy) = self.nav_center(i);
                if (x - cx).abs() <= 20.0 && (ly - cy).abs() <= self.bar_h() / 2.0 {
                    return Some(hit);
                }
            }
        } else {
            let (bx, by) = self.button_center();
            if (x - bx).hypot(ly - by) <= 26.0 {
                return Some(BarHit::Reload);
            }
        }
        let a = self.address_rect();
        if x >= a.x - 8.0 && x < a.right() + 8.0 {
            return Some(BarHit::Address);
        }
        None
    }

    fn menu_w(&self) -> f32 {
        if self.wide() {
            DESKTOP_MENU_W.min(self.width)
        } else {
            self.width
        }
    }

    /// The menu's rect when fully open (window coordinates).
    fn menu_rect(&self) -> Rect {
        if self.wide() {
            Rect::new(self.width - self.menu_w(), self.bar_h(), self.menu_w(), menu_h())
        } else {
            Rect::new(0.0, self.page_h() - menu_h(), self.width, menu_h())
        }
    }

    fn menu_is_open(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| m.open)
    }

    /// How far the menu is open, 0..1 (eased).
    fn menu_progress(&self, now: Instant) -> f32 {
        let Some(m) = &self.menu else { return 0.0 };
        let t = (now.saturating_duration_since(m.since).as_secs_f32() / MENU_SLIDE.as_secs_f32()).clamp(0.0, 1.0);
        let e = 1.0 - (1.0 - t).powi(3);
        if m.open {
            e
        } else {
            1.0 - e
        }
    }

    fn set_menu(&mut self, open: bool, cx: &mut Cx) {
        if self.menu_is_open() == open {
            return;
        }
        if open {
            self.stop_editing(cx);
            if let Some(l) = self.menu_layer {
                cx.invalidate(l, None);
                cx.scene().show(l, true);
            }
        }
        self.menu = Some(MenuState { open, since: cx.now, pressed: None });
    }

    fn place_menu(&mut self, cx: &mut Cx) {
        let Some(l) = self.menu_layer else { return };
        let p = self.menu_progress(cx.now);
        // Out from behind the bar: up on the phone, down on the desktop.
        let r = self.menu_rect();
        let y = if self.wide() { r.y - menu_h() * (1.0 - p) } else { self.page_h() - menu_h() * p };
        cx.scene().move_layer(l, r.x, y);
        let done = self.menu.as_ref().is_some_and(|m| cx.now.saturating_duration_since(m.since) >= MENU_SLIDE);
        if done && !self.menu_is_open() {
            self.menu = None;
            cx.scene().show(l, false);
        }
    }

    /// The menu row under (x, y) (window coordinates), when the menu is open.
    fn menu_row_at(&self, x: f32, y: f32) -> Option<usize> {
        let r = self.menu_rect();
        if x < r.x {
            return None;
        }
        let top = r.y + MENU_PAD;
        let i = ((y - top) / MENU_ROW).floor();
        (i >= 0.0 && (i as usize) < MENU.len()).then_some(i as usize)
    }

    fn menu_enabled(&self, item: MenuItem) -> bool {
        match item {
            MenuItem::Forward => self.can_forward,
            MenuItem::Bookmark => self.url.starts_with("http"),
            _ => true,
        }
    }

    fn menu_label(&self, item: MenuItem, label: &'static str) -> &'static str {
        if item == MenuItem::Bookmark && self.shared.borrow().bookmarks.contains(&self.url) {
            "remove bookmark"
        } else {
            label
        }
    }

    fn menu_action(&mut self, item: MenuItem, cx: &mut Cx) {
        self.set_menu(false, cx);
        let library = |section| Box::new(crate::library::Library::new(self.shared.clone(), section));
        match item {
            MenuItem::Settings => return cx.push(Box::new(SettingsPage::new(self.shared.clone()))),
            MenuItem::Bookmarks => return cx.push(library(crate::library::BOOKMARKS)),
            MenuItem::History => return cx.push(library(crate::library::HISTORY)),
            MenuItem::Downloads => return cx.push(library(crate::library::DOWNLOADS)),
            MenuItem::Bookmark => {
                let (url, title) = (self.url.clone(), self.title.clone());
                self.shared.borrow_mut().bookmarks.toggle(&url, &title);
                if let Some(l) = self.menu_layer {
                    cx.invalidate(l, None);
                }
                return;
            }
            _ => {}
        }
        let Some(view) = self.view else { return };
        match item {
            MenuItem::Forward => ffi::history(view, 1),
            _ => {}
        }
    }

    fn menu_touch(&mut self, t: &Touch, cx: &mut Cx) {
        let in_menu = self.menu_rect().contains(t.start_x, t.start_y);
        if !in_menu {
            // Anywhere else closes the menu (and does nothing more), except the "..." button, which toggles it.
            if t.phase == Phase::Up && t.is_tap() && self.bar_hit(t.x, t.y) != Some(BarHit::More) {
                self.set_menu(false, cx);
            } else if self.in_bar(t.start_y) {
                self.bar_touch(t, cx);
            }
            return;
        }
        let row = self.menu_row_at(t.x, t.y).filter(|&i| self.menu_enabled(MENU[i].0));
        let pressed = match t.phase {
            Phase::Down => row,
            Phase::Move if t.axis.is_some() => None,
            Phase::Move => self.menu.as_ref().and_then(|m| m.pressed),
            _ => None,
        };
        if let Some(m) = &mut self.menu {
            if m.pressed != pressed {
                m.pressed = pressed;
                if let Some(l) = self.menu_layer {
                    cx.invalidate(l, None);
                }
            }
        }
        if t.phase == Phase::Up && t.is_tap() {
            if let Some(i) = row {
                self.menu_action(MENU[i].0, cx);
            }
        }
    }

    fn paint_menu(&self, c: &mut Canvas) {
        let pressed = self.menu.as_ref().and_then(|m| m.pressed);
        for (i, (item, label)) in MENU.iter().enumerate() {
            let y = MENU_PAD + i as f32 * MENU_ROW;
            if pressed == Some(i) {
                c.fill_rect(Rect::new(0.0, y, self.menu_w(), MENU_ROW), color::STATE_PRESSED);
            }
            let col = if self.menu_enabled(*item) { color::FOREGROUND } else { color::DISABLED };
            c.text_styled(self.menu_label(*item, label), 24.0, y + MENU_ROW / 2.0, typo::LARGE.with(col));
        }
    }

    /// In window coordinates, for the keyboard.
    fn address_window_rect(&self) -> Rect {
        let r = self.address_rect();
        Rect::new(r.x, self.bar_y() + r.y, r.w, r.h)
    }

    fn redraw_bar(&self, cx: &mut Cx) {
        if let Some(bar) = self.bar {
            cx.invalidate(bar, None);
        }
    }

    fn key_for(&mut self, page_id: u64, bitmap_id: i32) -> u64 {
        if let Some(k) = self.keys.get(&(page_id, bitmap_id)) {
            return *k;
        }
        let k = self.next_key;
        self.next_key += 1;
        self.keys.insert((page_id, bitmap_id), k);
        self.images.insert(k, (page_id, bitmap_id));
        k
    }

    fn forget(&mut self, cx: &mut Cx, page_id: u64, bitmap_id: Option<i32>) {
        let gone: Vec<(u64, i32)> = self.keys.keys().filter(|(p, b)| *p == page_id && bitmap_id.is_none_or(|id| id == *b)).copied().collect();
        for img in gone {
            if let Some(k) = self.keys.remove(&img) {
                self.images.remove(&k);
                cx.scene().forget_external(k);
            }
        }
    }

    fn set_loading(&mut self, loading: bool, cx: &mut Cx) {
        if self.loading == loading {
            return;
        }
        self.loading = loading;
        if loading {
            let g = cx.page_group();
            let y = if self.wide() { self.page_y() } else { self.page_h() - 4.0 };
            self.dots.attach(cx, g, Rect::new(0.0, y, self.width, 4.0), 20);
        } else {
            self.dots.stop(cx);
        }
        self.redraw_bar(cx);
    }

    fn end_fling(&mut self) {
        if let (Some(f), Some(view)) = (self.fling.take(), self.view) {
            ffi::scroll(view, f.x, f.y, 0.0, 0.0, ScrollPhase::Ended);
        }
    }

    /// Edit the address: the whole URL selected, so typing replaces it (a hold, the handles and the
    /// edit bar work as in any text field).
    fn start_editing(&mut self, cx: &mut Cx) {
        self.address.text = self.url.clone();
        let r = self.address_window_rect();
        self.address.focus(r, cx);
        self.address.select_all();
        self.address.focus(r, cx);
        self.redraw_bar(cx);
    }

    fn show_page_keyboard(&mut self, cx: &mut Cx) {
        let rect = self.page_caret.unwrap_or(Rect::new(0.0, self.page_y() + self.page_h() / 2.0, self.width, 40.0));
        cx.keyboard(Some(TextState { text: String::new(), cursor: 0, purpose: Purpose::Normal, rect }));
        self.page_keyboard = true;
    }

    fn stop_editing(&mut self, cx: &mut Cx) {
        if self.address.blur(cx) {
            self.redraw_bar(cx);
        }
    }

    fn handle(&mut self, event: Event, cx: &mut Cx) {
        match event {
            Event::ViewCreated { view } => {
                if self.view.is_none() {
                    self.view = Some(view);
                    self.sync_user_agent();
                    ffi::set_visible(view, true);
                    let url = self.initial_url.take().unwrap_or_else(|| START_PAGE.to_owned());
                    ffi::load(view, &url);
                }
            }
            Event::Frame { view, frame } if Some(view) == self.view => {
                if let Some(s) = &mut self.stats {
                    s.frame(Instant::now());
                }
                let key = self.key_for(frame.page_id, frame.bitmap_id);
                if let Some(page) = self.page {
                    cx.scene().set_external_frame(page, ExternalFrame { key, width: frame.width, height: frame.height, image: frame.image });
                } else {
                    ffi::release_frame(frame.page_id, frame.bitmap_id);
                }
            }
            Event::ImagesRetired { page_id, bitmap_id, .. } => self.forget(cx, page_id, bitmap_id),
            Event::Title { title, .. } => {
                // The window's title too (the desktop's title bar and taskbar).
                cx.set_title(if title.is_empty() { "Browser" } else { &title });
                self.title = title;
                self.redraw_bar(cx);
            }
            Event::Url { url, .. } => {
                self.url = url;
                self.redraw_bar(cx);
            }
            Event::Loading { loading, .. } => {
                if let Some(s) = &mut self.stats {
                    match (loading, s.load_started) {
                        (true, _) => s.load_started = Some(Instant::now()),
                        (false, Some(t)) => {
                            eprintln!("kite-browser: page loaded in {} ms", t.elapsed().as_millis());
                            s.load_started = None;
                        }
                        _ => {}
                    }
                }
                // KITE_BROWSER_TEST_PINCH=<scale>: once the first page has loaded, zoom by that factor in one pinch step
                // at the middle of the page (a check of how the engine applies pinches; the test tool has one finger).
                if !loading && self.test_input.is_none() && std::env::var_os("KITE_BROWSER_TEST_INPUT").is_some() {
                    std::env::remove_var("KITE_BROWSER_TEST_INPUT");
                    self.test_input = Some((0, Instant::now() + Duration::from_millis(1500)));
                    cx.wake_after(Duration::from_millis(1500));
                }
                if !loading {
                    if let (Some(view), Some(scale)) = (self.view, std::env::var("KITE_BROWSER_TEST_PINCH").ok().and_then(|v| v.parse::<f64>().ok())) {
                        std::env::remove_var("KITE_BROWSER_TEST_PINCH");
                        let (x, y) = (self.px(self.width / 2.0), self.px(self.page_h() / 2.0));
                        ffi::pinch(view, x, y, scale - 1.0, false);
                    }
                }
                self.set_loading(loading, cx)
            }
            Event::History { back, forward, .. } => {
                if self.wide() && (self.can_back != back || self.can_forward != forward) {
                    self.redraw_bar(cx);
                }
                self.can_back = back;
                if self.can_forward != forward {
                    self.can_forward = forward;
                    if let Some(l) = self.menu_layer {
                        cx.invalidate(l, None);
                    }
                }
            }
            Event::TextInput { focused, caret, .. } => {
                self.page_text = focused;
                if focused {
                    self.stop_editing(cx);
                    let page_y = self.page_y();
                    let rect = caret.map_or(Rect::new(0.0, page_y + self.page_h() / 2.0, self.width, 40.0), |(x, y, w, h)| {
                        Rect::new(x as f32 / self.scale, page_y + y as f32 / self.scale, w as f32 / self.scale, h.max(1) as f32 / self.scale)
                    });
                    self.page_caret = Some(rect);
                    let tapped = self.last_page_tap.is_some_and(|t| t.elapsed() < TAP_FOCUS);
                    if tapped || self.page_keyboard {
                        self.show_page_keyboard(cx);
                    }
                } else {
                    self.page_caret = None;
                    if self.page_keyboard && !self.address.focused {
                        cx.keyboard(None);
                    }
                    self.page_keyboard = false;
                }
            }
            Event::Alert { text, .. } => eprintln!("kite-browser: page alert: {text}"),
            Event::Crashed { view } => {
                eprintln!("kite-browser: the page crashed; reloading");
                ffi::reload(view);
            }
            Event::PageBackground { .. } => {}
            Event::Settings { .. } => {
                let first = self.shared.borrow().settings.is_null();
                let _ = crate::settings::apply_library_event(&self.shared, event);
                if first && !self.shared.borrow().settings.is_null() {
                    crate::settings::repair_blocker(&self.shared);
                }
            }
            Event::Visited { .. } | Event::VisitTitle { .. } | Event::Download(_) | Event::DownloadRemoved { .. } => {
                let _ = crate::settings::apply_library_event(&self.shared, event);
            }
            Event::OpenUrl { url } => match self.view {
                Some(view) => {
                    self.stop_editing(cx);
                    ffi::load(view, &url);
                }
                None => self.initial_url = Some(url),
            },
            Event::Cursor { cursor, .. } => {
                if self.stats.is_some() || self.test_input.is_some() {
                    eprintln!("kite-browser: the page asks for the {cursor:?} cursor");
                }
                self.page_cursor = cursor;
                if self.mouse_in_page {
                    cx.set_cursor(cursor);
                }
            }
            Event::Quit => cx.exit(),
            _ => {}
        }
    }

    fn page_touch(&mut self, t: &Touch, view: u64, cx: &mut Cx) {
        let (x, y) = self.page_px(t.x, t.y);
        match t.phase {
            Phase::Down => {
                // A touch that stops a fling only stops it; any other gives the page the press at once, so links and
                // buttons show they are pressed while the finger is down, not after it lifts.
                let was_flinging = self.fling.is_some();
                self.end_fling();
                self.scrolling = None;
                self.tracker.clear();
                self.tracker.push(t.time, t.x, t.y);
                if self.address.focused {
                    self.stop_editing(cx);
                }
                if !was_flinging {
                    ffi::touch(view, Pointer::Down, x, y, 0);
                    self.pressing = true;
                }
            }
            Phase::Move => {
                if t.axis.is_none() || self.pinch_scale.is_some() {
                    return;
                }
                // It became a scroll: the page loses the press. Frames scroll it (see `frame`).
                self.cancel_press(view, x, y);
                self.tracker.push(t.time, t.x, t.y);
                if self.scrolling.is_none() {
                    self.scrolling = Some((t.start_x, t.start_y));
                }
            }
            Phase::Up => {
                if t.is_tap() && self.scrolling.is_none() {
                    self.last_page_tap = Some(Instant::now());
                    // A tap on a field the page focused by itself: the keyboard comes up now (if the tap moves the
                    // focus elsewhere instead, the page says so first).
                    if self.page_text && !self.page_keyboard {
                        cx.wake_after(TAP_FOCUS_CHECK);
                    }
                    if std::mem::take(&mut self.pressing) {
                        if let Some(s) = &mut self.stats {
                            s.tap_sent = Some(Instant::now());
                        }
                        ffi::touch(view, Pointer::Up, x, y, 0);
                    }
                    return;
                }
                self.cancel_press(view, x, y);
                if self.scrolling.is_some() {
                    // Catch up with where the finger lifted, then coast at its speed over the last moments.
                    self.tracker.push(t.time, t.x, t.y);
                    self.scroll_to(view, (t.x, t.y), (x, y));
                    self.scrolling = None;
                    let (vx, vy) = self.tracker.velocity(t.time);
                    let (vx, vy) = (-vx, -vy);
                    if vx.hypot(vy) > FLING_START && std::env::var_os("KITE_BROWSER_NO_FLING").is_none() {
                        self.fling = Some(Fling { curve: scroll::Fling::new(vx, vy, t.time), x, y });
                    } else {
                        ffi::scroll(view, x, y, 0.0, 0.0, ScrollPhase::Ended);
                    }
                }
            }
            Phase::Cancel => {
                self.cancel_press(view, x, y);
                if self.scrolling.take().is_some() {
                    ffi::scroll(view, x, y, 0.0, 0.0, ScrollPhase::Ended);
                }
            }
        }
    }

    fn cancel_press(&mut self, view: u64, x: i32, y: i32) {
        if std::mem::take(&mut self.pressing) {
            ffi::touch(view, Pointer::Cancel, x, y, 0);
        }
    }

    /// Scroll the page as the finger moved from where it last scrolled to `to` (dp); `at` is where (device px).
    /// Ladybird takes scroll distances in CSS pixels, which are our dp on pages laid out at the phone's width: the page
    /// moves exactly with the finger. (Device pixels moved it three times as far.)
    fn scroll_to(&mut self, view: u64, to: (f32, f32), at: (i32, i32)) {
        let Some(from) = self.scrolling else { return };
        let (dx, dy) = (from.0 - to.0, from.1 - to.1);
        self.scrolling = Some(to);
        if dx.abs() < 0.01 && dy.abs() < 0.01 {
            return;
        }
        if let Some(s) = &mut self.stats {
            s.scroll_sent.get_or_insert(Instant::now());
        }
        ffi::scroll(view, at.0, at.1, dx as f64, dy as f64, ScrollPhase::Ongoing);
    }

    fn bar_touch(&mut self, t: &Touch, cx: &mut Cx) {
        let hit = self.bar_hit(t.x, t.y);
        match t.phase {
            Phase::Down => {
                if hit.is_some_and(|h| h != BarHit::Address) {
                    self.pressed = hit;
                    self.redraw_bar(cx);
                }
            }
            Phase::Up | Phase::Cancel => {
                if self.pressed.take().is_some() {
                    self.redraw_bar(cx);
                }
                if t.phase == Phase::Cancel || !t.is_tap() {
                    return;
                }
                self.bar_action(hit, cx);
            }
            _ => {}
        }
    }

    /// A tap or click on the bar.
    fn bar_action(&mut self, hit: Option<BarHit>, cx: &mut Cx) {
        match hit {
            Some(BarHit::More) => {
                let open = !self.menu_is_open();
                self.set_menu(open, cx);
            }
            Some(BarHit::Reload) => {
                if let Some(view) = self.view {
                    if self.loading {
                        ffi::stop(view);
                    } else {
                        ffi::reload(view);
                    }
                }
            }
            Some(BarHit::Back) => self.go(-1),
            Some(BarHit::Forward) => self.go(1),
            // The phone's bar edits the address from anywhere else on it; the desktop's from the field only.
            Some(BarHit::Address) | None if hit.is_some() || !self.wide() => {
                if !self.address.focused {
                    self.start_editing(cx);
                }
            }
            _ => {}
        }
    }

    fn go(&mut self, delta: i32) {
        let can = if delta < 0 { self.can_back } else { self.can_forward };
        if let (true, Some(view)) = (can, self.view) {
            ffi::history(view, delta);
        }
    }

    /// The engine's user agent for the layout: a desktop one in a wide window (from the next load on).
    fn sync_user_agent(&mut self) {
        let wide = self.wide();
        if self.view.is_some() && self.desktop_ua != Some(wide) {
            self.desktop_ua = Some(wide);
            ffi::set_user_agent(if wide { DESKTOP_UA } else { MOBILE_UA });
        }
    }

    /// The cursor for where the mouse is: the page's own over the page, a hand over buttons, the I-beam over the address.
    fn cursor_for(&self, x: f32, y: f32) -> Cursor {
        if self.menu_is_open() && self.menu_rect().contains(x, y) {
            return Cursor::Default;
        }
        match self.bar_hit(x, y) {
            Some(BarHit::Address) => Cursor::Text,
            Some(_) => Cursor::Pointer,
            None if self.in_bar(y) => Cursor::Default,
            None => self.page_cursor,
        }
    }

    /// The mouse moved over the window (or left it: `None`).
    fn mouse_moved(&mut self, at: Option<(f32, f32)>, cx: &mut Cx) {
        let over_page = at.is_some_and(|(x, y)| !self.in_bar(y) && !(self.menu_is_open() && self.menu_rect().contains(x, y)));
        if let Some(view) = self.view {
            if over_page || self.mouse_buttons != 0 {
                if let Some((x, y)) = at {
                    let (px, py) = self.page_px(x, y);
                    ffi::mouse(view, ffi::Pointer::Move, px, py, 0, self.mouse_buttons, cx.mods, 0);
                }
            } else if self.mouse_in_page {
                ffi::mouse(view, ffi::Pointer::Cancel, 0, 0, 0, 0, cx.mods, 0);
            }
        }
        self.mouse_in_page = over_page;
        let hover = at.and_then(|(x, y)| self.bar_hit(x, y));
        if hover != self.hover {
            self.hover = hover;
            self.redraw_bar(cx);
        }
        cx.set_cursor(at.map_or(Cursor::Default, |(x, y)| self.cursor_for(x, y)));
    }

    /// A mouse button over the page: it gets the press and release as a mouse's (text selection, double clicks).
    fn page_mouse_button(&mut self, view: u64, x: f32, y: f32, button: i32, pressed: bool, cx: &mut Cx) {
        let (px, py) = self.page_px(x, y);
        if pressed {
            self.end_fling();
            if self.address.focused {
                self.stop_editing(cx);
            }
            let now = Instant::now();
            let count = match self.last_click {
                Some((t, lx, ly, n)) if now.duration_since(t) < MULTI_CLICK && (lx - x).abs() < 4.0 && (ly - y).abs() < 4.0 => n + 1,
                _ => 1,
            };
            self.last_click = Some((now, x, y, count));
            self.mouse_buttons |= button;
            if button == ffi::BUTTON_LEFT {
                self.last_page_tap = Some(now);
            }
            ffi::mouse(view, ffi::Pointer::Down, px, py, button, self.mouse_buttons, cx.mods, count);
        } else {
            self.mouse_buttons &= !button;
            let count = self.last_click.map_or(1, |c| c.3);
            ffi::mouse(view, ffi::Pointer::Up, px, py, button, self.mouse_buttons, cx.mods, count);
        }
    }

    /// KITE_BROWSER_TEST_INPUT=1: after the first load, drive the desktop input paths as a mouse and a keyboard would
    /// (through [`Page::pointer`] and [`Page::key`]): wheel down, hover the page's top left, click there, type
    /// "kite", Ctrl+L and type an address. Each step is logged; screenshots (SIGUSR2) show the results.
    fn test_input_step(&mut self, cx: &mut Cx) {
        let Some((step, due)) = self.test_input else { return };
        if Instant::now() < due {
            return;
        }
        let (x, y) = (self.width / 2.0, self.page_y() + self.page_h() / 2.0);
        let (fx, fy) = (60.0, self.page_y() + 30.0);
        let key = |code: u32, ch: Option<char>, pressed: bool| Key { code, ch, pressed, repeat: false, mods: metro_ui::Mods::default() };
        let type_text = |b: &mut Self, cx: &mut Cx, text: &str| {
            for c in text.chars() {
                let code = match c {
                    'k' => 37,
                    'i' => 23,
                    't' => 20,
                    'e' => 18,
                    'x' => 45,
                    'a' => 30,
                    'm' => 50,
                    'p' => 25,
                    'l' => 38,
                    '.' => 52,
                    'c' => 46,
                    'o' => 24,
                    _ => 0,
                };
                b.key(&key(code, Some(c), true), cx);
                b.key(&key(code, Some(c), false), cx);
            }
        };
        let next = match step {
            0 => {
                eprintln!("kite-browser: test: wheel down 4 notches at {x},{y}");
                for _ in 0..4 {
                    self.pointer(&PointerEvent::Wheel { x, y, dx: 0.0, dy: 15.0, discrete: true }, cx);
                }
                2500
            }
            1 => {
                let (lx, ly) = (40.0, self.page_y() + 80.0);
                eprintln!("kite-browser: test: wheel back up, hover the link at {lx},{ly}");
                for _ in 0..4 {
                    self.pointer(&PointerEvent::Wheel { x, y, dx: 0.0, dy: -15.0, discrete: true }, cx);
                }
                self.pointer(&PointerEvent::Motion { x: lx, y: ly }, cx);
                1500
            }
            2 => {
                eprintln!("kite-browser: test: hover the field, click at {fx},{fy}, type \"kite\"");
                self.pointer(&PointerEvent::Motion { x: fx, y: fy }, cx);
                self.pointer(&PointerEvent::Button { x: fx, y: fy, button: keys::BTN_LEFT, pressed: true }, cx);
                self.pointer(&PointerEvent::Button { x: fx, y: fy, button: keys::BTN_LEFT, pressed: false }, cx);
                type_text(self, cx, "kite");
                2500
            }
            3 => {
                eprintln!("kite-browser: test: Ctrl+L, type example.com, Enter");
                let ctrl = metro_ui::Mods { ctrl: true, ..Default::default() };
                self.key(&Key { code: 38, ch: Some('l'), pressed: true, repeat: false, mods: ctrl }, cx);
                for c in "example.com".chars() {
                    // Typing in the address comes back from the toolkit as text (the key is not the page's).
                    if !self.key(&key(0, Some(c), true), cx) {
                        self.text(TextEvent::Insert(c.to_string()), cx);
                    }
                }
                if !self.key(&key(keys::ENTER, None, true), cx) {
                    self.text(TextEvent::Enter, cx);
                }
                eprintln!("kite-browser: test: done");
                self.test_input = None;
                return;
            }
            _ => return,
        };
        self.test_input = Some((step + 1, Instant::now() + Duration::from_millis(next)));
        cx.wake_after(Duration::from_millis(next));
    }

    /// Paint the desktop bar's buttons (back, forward, reload/stop), flat, with hover and press states.
    fn paint_nav(&self, c: &mut Canvas) {
        let h = self.bar_h();
        for (i, hit) in [BarHit::Back, BarHit::Forward, BarHit::Reload].into_iter().enumerate() {
            let (x, y) = self.nav_center(i);
            let enabled = match hit {
                BarHit::Back => self.can_back,
                BarHit::Forward => self.can_forward,
                _ => self.view.is_some(),
            };
            let cell = Rect::new(x - 18.0, 4.0, 36.0, h - 8.0);
            if enabled && self.pressed == Some(hit) {
                c.fill_rect(cell, color::STATE_PRESSED);
            } else if enabled && self.hover == Some(hit) {
                c.fill_rect(cell, color::TRACK);
            }
            let col = if !enabled {
                color::DISABLED
            } else if self.pressed == Some(hit) {
                theme::accent()
            } else {
                color::FOREGROUND
            };
            match hit {
                BarHit::Back => glyph::back(c, x, y, col),
                BarHit::Forward => forward_glyph(c, x, y, col),
                _ if self.loading => glyph::close(c, x, y, col),
                _ => glyph::refresh(c, x, y, col),
            }
        }
    }
}

/// The back glyph mirrored: an arrow pointing right.
fn forward_glyph(c: &mut Canvas, x: f32, y: f32, col: metro_ui::Color) {
    use metro_ui::tiny_skia::{LineCap, PathBuilder, Transform};
    let mut pb = PathBuilder::new();
    pb.move_to(-8.0, 0.0);
    pb.line_to(7.5, 0.0);
    pb.move_to(1.0, -6.5);
    pb.line_to(7.5, 0.0);
    pb.line_to(1.0, 6.5);
    if let Some(p) = pb.finish() {
        c.stroke_path_cap(&p, theme::size::GLYPH_STROKE, col, LineCap::Butt, Transform::from_translate(x, y));
    }
}

/// What the address bar shows while not editing: the host, without "www.".
fn display_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

impl Page for Browser {
    fn init(&mut self, cx: &mut Cx) {
        self.width = cx.width;
        self.height = cx.height;
        self.scale = cx.scene().scale();
        let g = cx.page_group();
        let page_h = self.page_h();
        self.page = Some(cx.layer_in(g, "page", Rect::new(0.0, self.page_y(), self.width, page_h), 0, Fill::External));
        self.bar = Some(cx.layer("bar", Rect::new(0.0, self.bar_y(), self.width, self.bar_h()), 10));
        // A band that floats over the page for a moment: CHROME, per the OLED rule.
        let r = self.menu_rect();
        let menu = cx.layer_in(g, "menu", Rect::new(r.x, r.y, r.w, menu_h()), 5, Fill::Painted(Some(color::CHROME)));
        cx.scene().show(menu, self.menu.is_some());
        self.menu_layer = Some(menu);
        self.place_menu(cx);
        if self.loading {
            self.loading = false;
            self.set_loading(true, cx);
        }
        // The address field follows the bar (a resized window).
        if self.address.focused {
            let r = self.address_window_rect();
            self.address.focus(r, cx);
        }
        self.sync_user_agent();
        match self.view {
            Some(view) => {
                let (w, h) = self.viewport_px();
                ffi::set_viewport(view, w, h, self.scale as f64);
            }
            None => self.request_view(),
        }
    }

    fn paint(&mut self, layer: LayerId, c: &mut Canvas, _area: Rect, _cx: &mut Cx) {
        if self.address.paint_overlay(layer, c) {
            return;
        }
        if Some(layer) == self.menu_layer {
            self.paint_menu(c);
            return;
        }
        if Some(layer) != self.bar {
            return;
        }
        let r = self.address_rect();
        let cy = r.y + r.h / 2.0;
        if self.wide() {
            self.paint_nav(c);
        }
        if self.address.focused {
            // A Metro text box while editing (as Internet Explorer's was): its own caret, selection and hit-testing.
            self.address.paint(c, r);
        } else if self.wide() {
            // The desktop shows the whole address, as desktop browsers do.
            let style = if self.url.is_empty() { typo::MEDIUM.with(color::SUBTLE) } else { typo::MEDIUM.with(color::FOREGROUND) };
            let text = if self.url.is_empty() { self.address.placeholder.as_str() } else { self.url.as_str() };
            // A dark field on the black bar (OLED rule: chrome greys); lighter under the mouse.
            let fill = if self.hover == Some(BarHit::Address) { color::TRACK } else { color::CHROME_HIGH };
            c.fill_rect(r, fill);
            c.text_styled(text, r.x + 8.0, cy, style.max_width(r.w - 16.0));
        } else {
            let host = display_host(&self.url);
            if host.is_empty() {
                c.text_styled(&self.address.placeholder, r.x, cy, typo::MEDIUM_LARGE.with(color::SUBTLE).max_width(r.w));
            } else {
                c.text_styled(host, r.x, cy, typo::MEDIUM_LARGE.with(color::FOREGROUND).max_width(r.w));
            }
            c.fill_rect(Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0), color::TRACK);
        }
        let (bx, by) = self.button_center();
        let loading = self.loading;
        if !self.wide() {
            controls::round_button(c, bx, by, self.pressed == Some(BarHit::Reload), |c, x, y, col| {
                if loading {
                    glyph::close(c, x, y, col)
                } else {
                    glyph::refresh(c, x, y, col)
                }
            });
        }
        let m = self.more_rect();
        if self.wide() && self.hover == Some(BarHit::More) && self.pressed != Some(BarHit::More) {
            c.fill_rect(Rect::new(m.x + 4.0, 4.0, m.w - 8.0, m.h - 8.0), color::TRACK);
        }
        let dots = if self.pressed == Some(BarHit::More) { theme::accent() } else { color::FOREGROUND };
        glyph::more(c, m.x + m.w / 2.0, by, dots);
    }

    fn frame(&mut self, cx: &mut Cx) {
        self.dots.frame(cx);
        // A drag: the page follows where the finger was at this frame (resampled), so it moves evenly.
        if let (Some(view), Some(_)) = (self.view, self.scrolling) {
            if let Some(p) = self.tracker.position_at(cx.now - scroll::RESAMPLE_DELAY) {
                let at = self.page_px(p.0, p.1);
                self.scroll_to(view, p, at);
            }
        }
        if self.menu.is_some() {
            self.place_menu(cx);
        }
        if let (Some(f), Some(view)) = (&mut self.fling, self.view) {
            let ((dx, dy), over) = f.curve.step(cx.now);
            if dx != 0.0 || dy != 0.0 {
                ffi::scroll(view, f.x, f.y, dx as f64, dy as f64, ScrollPhase::Momentum);
            }
            if over {
                self.end_fling();
            }
        }
    }

    fn animating(&self, now: Instant) -> bool {
        self.scrolling.is_some()
            || self.fling.is_some() || self.dots.running() || self.menu.as_ref().is_some_and(|m| now.saturating_duration_since(m.since) < MENU_SLIDE + Duration::from_millis(20))
    }

    fn touch(&mut self, t: &Touch, cx: &mut Cx) {
        // The address while editing: the cursor, selection handles and the edit bar above it.
        if self.address.focused && !self.menu_is_open() {
            let r = self.address_window_rect();
            if self.address.touch(t, r, cx) {
                self.redraw_bar(cx);
                return;
            }
        }
        if self.menu_is_open() {
            self.menu_touch(t, cx);
        } else if self.in_bar(t.start_y) {
            self.bar_touch(t, cx);
        } else if let Some(view) = self.view {
            self.page_touch(t, view, cx);
        }
    }

    fn pinch(&mut self, p: &Pinch, cx: &mut Cx) {
        let Some(view) = self.view else { return };
        let _ = cx;
        let (x, y) = self.page_px(p.x, p.y);
        match p.phase {
            Phase::Down => {
                self.end_fling();
                self.cancel_press(view, x, y);
                if self.scrolling.take().is_some() {
                    ffi::scroll(view, x, y, 0.0, 0.0, ScrollPhase::Ended);
                }
                self.pinch_scale = Some(p.scale);
            }
            Phase::Move => {
                let last = self.pinch_scale.unwrap_or(1.0);
                if last > 0.0 && (p.scale - last).abs() > 0.001 {
                    ffi::pinch(view, x, y, (p.scale / last - 1.0) as f64, true);
                    self.pinch_scale = Some(p.scale);
                }
            }
            Phase::Up | Phase::Cancel => self.pinch_scale = None,
        }
    }

    fn back(&mut self, cx: &mut Cx) -> bool {
        if self.menu_is_open() {
            self.set_menu(false, cx);
            return true;
        }
        if self.address.focused {
            self.stop_editing(cx);
            return true;
        }
        if let (true, Some(view)) = (self.can_back, self.view) {
            ffi::history(view, -1);
            return true;
        }
        false
    }

    fn text(&mut self, e: TextEvent, cx: &mut Cx) {
        if self.address.focused {
            let r = self.address_window_rect();
            if self.address.apply(&e, r, cx) == Some(true) {
                let input = self.address.text.trim().to_owned();
                self.stop_editing(cx);
                if let (false, Some(view)) = (input.is_empty(), self.view) {
                    ffi::load(view, &input);
                }
            }
            self.redraw_bar(cx);
            return;
        }
        let Some(view) = self.view else { return };
        if !self.page_text {
            return;
        }
        match e {
            TextEvent::Insert(s) => ffi::commit_text(view, &s),
            TextEvent::DeleteBefore(n) => {
                for _ in 0..n {
                    ffi::key(view, PageKey::Backspace);
                }
            }
            TextEvent::Backspace => ffi::key(view, PageKey::Backspace),
            TextEvent::Enter => ffi::key(view, PageKey::Enter),
        }
    }

    fn wake(&mut self, cx: &mut Cx) {
        self.request_view();
        self.test_input_step(cx);
        if self.page_text && !self.page_keyboard && self.last_page_tap.is_some_and(|t| t.elapsed() >= TAP_FOCUS_CHECK && t.elapsed() < TAP_FOCUS) {
            self.show_page_keyboard(cx);
        }
        // The address field's hold timer.
        if self.address.wake(cx) {
            self.redraw_bar(cx);
        }
        // Links handed over by later launches (search results, other apps).
        for url in crate::instance::take_requests() {
            match self.view {
                Some(view) => {
                    self.stop_editing(cx);
                    self.set_menu(false, cx);
                    ffi::load(view, &url);
                }
                None => self.initial_url = Some(url),
            }
        }
        // What came while another page (settings) was on top, then what is new.
        loop {
            let pending = self.shared.borrow_mut().pending.pop_front();
            match pending {
                Some(event) => self.handle(event, cx),
                None => break,
            }
        }
        while let Some(event) = ffi::next_event() {
            self.handle(event, cx);
        }
        for key in cx.scene().take_released_external() {
            if let Some(s) = &mut self.stats {
                s.released += 1;
            }
            if let Some((page_id, bitmap_id)) = self.images.get(&key) {
                ffi::release_frame(*page_id, *bitmap_id);
            }
        }
    }

    fn timer(&self) -> Option<Duration> {
        None
    }

    /// A hardware keyboard (a docked desktop): browser shortcuts, then the address field or the page.
    fn key(&mut self, k: &Key, cx: &mut Cx) -> bool {
        let m = k.mods;
        let letter = k.ch.map(|c| c.to_ascii_lowercase());
        if k.pressed && !k.repeat {
            let shortcut = match k.code {
                keys::F6 => Some("address"),
                keys::F5 | keys::REFRESH => Some("reload"),
                keys::BACK => Some("back"),
                keys::FORWARD => Some("forward"),
                keys::LEFT if m.alt => Some("back"),
                keys::RIGHT if m.alt => Some("forward"),
                _ if m.ctrl && !m.alt && letter == Some('l') => Some("address"),
                _ if m.ctrl && !m.alt && letter == Some('r') => Some("reload"),
                _ => None,
            };
            match shortcut {
                Some("address") => {
                    self.set_menu(false, cx);
                    if self.address.focused {
                        self.address.select_all();
                        let r = self.address_window_rect();
                        self.address.focus(r, cx);
                    } else {
                        self.start_editing(cx);
                    }
                    self.redraw_bar(cx);
                    return true;
                }
                Some("reload") => {
                    if let Some(view) = self.view {
                        ffi::reload(view);
                    }
                    return true;
                }
                Some("back") => {
                    self.go(-1);
                    return true;
                }
                Some("forward") => {
                    self.go(1);
                    return true;
                }
                _ => {}
            }
        } else if matches!(k.code, keys::F5 | keys::F6 | keys::REFRESH | keys::BACK | keys::FORWARD) {
            return true;
        }
        // Escape is "back" (kite's nav bar sends it too): it closes the menu, ends editing, goes back.
        if k.code == keys::ESC || self.menu_is_open() {
            return false;
        }
        if self.address.focused {
            let r = self.address_window_rect();
            if self.address.key(k, r, cx) {
                self.redraw_bar(cx);
                return true;
            }
            // Typing, Backspace and Enter come back as text edits.
            return false;
        }
        // Everything else is the page's, as real key presses: typing into its fields, shortcuts, arrow-key and space
        // scrolling.
        let Some(view) = self.view else { return false };
        ffi::keyboard(view, k);
        true
    }

    /// The mouse (a docked desktop): over the page it is a mouse, not a finger.
    fn pointer(&mut self, e: &PointerEvent, cx: &mut Cx) -> bool {
        match *e {
            PointerEvent::Motion { x, y } => {
                self.mouse_moved(Some((x, y)), cx);
                // Hovering needs no frame of ours; a held button keeps its page.
                self.mouse_buttons != 0
            }
            PointerEvent::Leave => {
                self.mouse_moved(None, cx);
                self.mouse_buttons = 0;
                false
            }
            PointerEvent::Button { x, y, button, pressed } => {
                let b = match button {
                    keys::BTN_LEFT => ffi::BUTTON_LEFT,
                    keys::BTN_RIGHT => ffi::BUTTON_RIGHT,
                    keys::BTN_MIDDLE => ffi::BUTTON_MIDDLE,
                    keys::BTN_SIDE | keys::BTN_EXTRA => {
                        if pressed {
                            self.go(if button == keys::BTN_SIDE { -1 } else { 1 });
                        }
                        return true;
                    }
                    _ => return false,
                };
                // A release goes where the press went.
                let on_page = if pressed {
                    !self.menu_is_open() && !self.in_bar(y) && !(self.address.focused && self.address.menu_open())
                } else {
                    self.mouse_buttons & b != 0
                };
                let Some(view) = self.view.filter(|_| on_page) else { return false };
                self.page_mouse_button(view, x, y, b, pressed, cx);
                true
            }
            PointerEvent::Wheel { x, y, dx, dy, discrete } => {
                if self.menu_is_open() || self.in_bar(y) {
                    return false;
                }
                let Some(view) = self.view else { return false };
                let k = if discrete { WHEEL_NOTCH_SCALE } else { 1.0 };
                let (px, py) = self.page_px(x, y);
                self.end_fling();
                ffi::wheel(view, px, py, (dx * k) as f64, (dy * k) as f64, discrete, cx.mods);
                true
            }
        }
    }

    /// Back from the settings or the library: catch up on what happened meanwhile, open what the library picked.
    fn shown(&mut self, cx: &mut Cx) {
        self.wake(cx);
        let url = self.shared.borrow_mut().open_url.take();
        if let (Some(url), Some(view)) = (url, self.view) {
            ffi::load(view, &url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{display_host, menu_h, Browser, BAR_H, MENU_PAD, MENU_ROW};
    use metro_ui::Harness;

    /// The "..." button opens the menu over the page; back closes it. `BROWSER_SNAPSHOT_DIR` saves pictures.
    /// A tap on the address edits it with the URL selected; typing replaces it; a hold selects a word and shows
    /// the edit bar.
    #[test]
    fn address_editing() {
        use metro_ui::{Phase, TextEvent};
        let mut b = Browser::new(None);
        b.url = "https://en.wikipedia.org/wiki/Coccinellidae".into();
        let mut h = Harness::new(Box::new(b));
        let (w, wh) = (360.0, 720.0);
        let save = |h: &mut Harness, name: &str| {
            if let Ok(dir) = std::env::var("BROWSER_SNAPSHOT_DIR") {
                h.save(&format!("{dir}/{name}.png"));
            }
        };
        h.frame();
        let y = wh - BAR_H / 2.0;
        h.tap(60.0, y);
        h.advance(100);
        save(&mut h, "address-selected");
        h.text(TextEvent::Insert("lady".into()));
        h.advance(16);
        save(&mut h, "address-typed");
        h.text(TextEvent::Insert(" beetles".into()));
        h.touch(Phase::Down, 30.0, y);
        h.advance(700);
        h.wake();
        h.touch(Phase::Up, 30.0, y);
        h.advance(100);
        save(&mut h, "address-hold");
        let _ = w;
    }

    #[test]
    fn menu_opens_and_closes() {
        let mut h = Harness::new(Box::new(Browser::new(None)));
        let (w, wh) = (360.0, 720.0);
        let save = |h: &mut Harness, name: &str| {
            if let Ok(dir) = std::env::var("BROWSER_SNAPSHOT_DIR") {
                h.save(&format!("{dir}/{name}.png"));
            }
        };
        h.frame();
        save(&mut h, "bar");
        h.tap(w - 18.0, wh - BAR_H / 2.0);
        h.advance(300);
        save(&mut h, "menu");
        let browser_menu_top = wh - BAR_H - menu_h();
        assert!(browser_menu_top > 0.0);
        // A tap above the menu closes it.
        h.tap(w / 2.0, 40.0);
        h.advance(300);
        save(&mut h, "menu-closed");
        // Open again, then back closes it.
        h.tap(w - 18.0, wh - BAR_H / 2.0);
        h.advance(300);
        h.back();
        h.advance(300);
        let _ = (MENU_PAD, MENU_ROW);
    }

    /// A wide window (a docked desktop at scale 1): the bar along the top with back, forward and reload, the menu
    /// dropping down at the right; a click on the address edits it, hardware keys type into it.
    #[test]
    fn desktop_layout() {
        use metro_ui::{Key, Mods, PointerEvent};
        let mut b = Browser::new(None);
        b.url = "https://en.wikipedia.org/wiki/Coccinellidae".into();
        b.can_back = true;
        let (w, wh) = (1280.0, 800.0);
        let mut h = Harness::with_size(Box::new(b), w, wh, 1.0);
        let save = |h: &mut Harness, name: &str| {
            if let Ok(dir) = std::env::var("BROWSER_SNAPSHOT_DIR") {
                h.save(&format!("{dir}/{name}.png"));
            }
        };
        h.frame();
        save(&mut h, "desktop-bar");
        // The menu at the top right.
        h.tap(w - 20.0, super::DESKTOP_BAR_H / 2.0);
        h.advance(300);
        save(&mut h, "desktop-menu");
        h.tap(w / 2.0, 400.0);
        h.advance(300);
        // A click on the address, then typing on a keyboard.
        h.tap(400.0, super::DESKTOP_BAR_H / 2.0);
        h.advance(100);
        h.text(metro_ui::TextEvent::Insert("ladybird".into()));
        let k = Key { code: metro_ui::keys::LEFT, ch: None, pressed: true, repeat: false, mods: Mods { shift: true, ..Default::default() } };
        h.key(&k);
        h.advance(16);
        save(&mut h, "desktop-address");
        let _ = PointerEvent::Leave;
    }

    #[test]
    fn hosts() {
        assert_eq!(display_host("https://www.example.com/a?b"), "example.com");
        assert_eq!(display_host("https://en.wikipedia.org/wiki/X"), "en.wikipedia.org");
        assert_eq!(display_host("about:blank"), "about:blank");
        assert_eq!(display_host(""), "");
    }
}
