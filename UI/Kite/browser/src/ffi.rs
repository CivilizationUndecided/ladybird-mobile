//! The C interface of libladybird-bridge (apps/ladybird/UI/Wayland/LadybirdBridge.h). Keep in sync.

use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    os::fd::{FromRawFd, OwnedFd},
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RawEvent {
    pub kind: c_int,
    pub view: u64,
    pub fd: c_int,
    pub page_id: u64,
    pub bitmap_id: i32,
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub buffer_height: i32,
    pub dmabuf: i32,
    pub buffer_width: i32,
    pub drm_format: u32,
    pub modifier: u64,
    pub plane_count: i32,
    pub plane_fd: [i32; 4],
    pub plane_offset: [u32; 4],
    pub plane_stride: [u32; 4],
    pub text: *mut c_char,
    pub a: i64,
    pub b: i64,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub type WakeFn = extern "C" fn(*mut c_void);

#[cfg(bridge)]
extern "C" {
    fn lb_set_presentation_modifiers(modifiers: *const u64, count: c_int);
    fn lb_start(argc: c_int, argv: *const *const c_char, wake: WakeFn, user: *mut c_void) -> c_int;
    fn lb_next_event(out: *mut RawEvent) -> c_int;
    fn lb_free(text: *mut c_char);
    fn lb_create_view(width: c_int, height: c_int, dpr: f64);
    fn lb_set_viewport(view: u64, width: c_int, height: c_int, dpr: f64);
    fn lb_set_visible(view: u64, visible: c_int);
    fn lb_load(view: u64, input: *const c_char);
    fn lb_history(view: u64, delta: c_int);
    fn lb_reload(view: u64);
    fn lb_stop(view: u64);
    fn lb_touch(view: u64, kind: c_int, x: c_int, y: c_int, id: c_int);
    fn lb_scroll(view: u64, x: c_int, y: c_int, dx: f64, dy: f64, phase: c_int);
    fn lb_pinch(view: u64, x: c_int, y: c_int, scale_delta: f64, continues: c_int);
    fn lb_commit_text(view: u64, text: *const c_char);
    fn lb_key(view: u64, key: c_int);
    fn lb_mouse(view: u64, kind: c_int, x: c_int, y: c_int, button: c_int, buttons: c_int, modifiers: c_int, click_count: c_int);
    fn lb_wheel(view: u64, x: c_int, y: c_int, dx: f64, dy: f64, discrete: c_int, modifiers: c_int);
    fn lb_keyboard(view: u64, down: c_int, evdev_code: c_int, code_point: u32, modifiers: c_int, repeat: c_int);
    fn lb_set_user_agent(preset: *const c_char);
    fn lb_release_frame(page_id: u64, bitmap_id: i32);
    fn lb_update_settings(changes_json: *const c_char);
    fn lb_clear_browsing_data(history: c_int, site_data: c_int, cached_files: c_int, download_history: c_int);
    fn lb_download_content_blocker_lists();
    fn lb_download(id: u64, action: c_int);
    fn lb_prune_downloads();
    fn lb_quit();
}

#[cfg(not(bridge))]
#[allow(clippy::missing_safety_doc)]
mod host {
    use super::*;
    pub unsafe fn lb_set_presentation_modifiers(_modifiers: *const u64, _count: c_int) {}
    pub unsafe fn lb_start(_argc: c_int, _argv: *const *const c_char, _wake: WakeFn, _user: *mut c_void) -> c_int { -1 }
    pub unsafe fn lb_next_event(_out: *mut RawEvent) -> c_int { 0 }
    pub unsafe fn lb_free(_text: *mut c_char) {  }
    pub unsafe fn lb_create_view(_width: c_int, _height: c_int, _dpr: f64) {  }
    pub unsafe fn lb_set_viewport(_view: u64, _width: c_int, _height: c_int, _dpr: f64) {  }
    pub unsafe fn lb_set_visible(_view: u64, _visible: c_int) {  }
    pub unsafe fn lb_load(_view: u64, _input: *const c_char) {  }
    pub unsafe fn lb_history(_view: u64, _delta: c_int) {  }
    pub unsafe fn lb_reload(_view: u64) {  }
    pub unsafe fn lb_stop(_view: u64) {  }
    pub unsafe fn lb_touch(_view: u64, _kind: c_int, _x: c_int, _y: c_int, _id: c_int) {  }
    pub unsafe fn lb_scroll(_view: u64, _x: c_int, _y: c_int, _dx: f64, _dy: f64, _phase: c_int) {  }
    pub unsafe fn lb_pinch(_view: u64, _x: c_int, _y: c_int, _scale_delta: f64, _continues: c_int) {  }
    pub unsafe fn lb_commit_text(_view: u64, _text: *const c_char) {  }
    pub unsafe fn lb_key(_view: u64, _key: c_int) {  }
    pub unsafe fn lb_mouse(_view: u64, _kind: c_int, _x: c_int, _y: c_int, _button: c_int, _buttons: c_int, _modifiers: c_int, _click_count: c_int) {}
    pub unsafe fn lb_wheel(_view: u64, _x: c_int, _y: c_int, _dx: f64, _dy: f64, _discrete: c_int, _modifiers: c_int) {}
    pub unsafe fn lb_keyboard(_view: u64, _down: c_int, _evdev_code: c_int, _code_point: u32, _modifiers: c_int, _repeat: c_int) {}
    pub unsafe fn lb_set_user_agent(_preset: *const c_char) {}
    pub unsafe fn lb_release_frame(_page_id: u64, _bitmap_id: i32) {  }
    pub unsafe fn lb_quit() {  }
    pub unsafe fn lb_download(_id: u64, _action: c_int) {}
    pub unsafe fn lb_prune_downloads() {}
    pub unsafe fn lb_update_settings(_changes_json: *const c_char) {}
    pub unsafe fn lb_clear_browsing_data(_history: c_int, _site_data: c_int, _cached_files: c_int, _download_history: c_int) {}
    pub unsafe fn lb_download_content_blocker_lists() {}
}
#[cfg(not(bridge))]
use host::*;

/// A frame to show (see `LB_EVENT_FRAME`).
#[derive(Debug)]
pub struct Frame {
    pub page_id: u64,
    pub bitmap_id: i32,
    pub width: i32,
    pub height: i32,
    pub image: metro_ui::ExternalImage,
}

// Some fields are for later (tabs, forward), kept so the events say all the bridge sends.
#[allow(dead_code)]
#[derive(Debug)]
pub enum Event {
    ViewCreated { view: u64 },
    Frame { view: u64, frame: Frame },
    /// `bitmap_id` None = every image of the page.
    ImagesRetired { view: u64, page_id: u64, bitmap_id: Option<i32> },
    Title { view: u64, title: String },
    Url { view: u64, url: String },
    Loading { view: u64, loading: bool },
    History { view: u64, back: bool, forward: bool },
    /// A page text field took focus (`Some(caret)`, device px, maybe empty) or lost it.
    TextInput { view: u64, focused: bool, caret: Option<(i32, i32, i32, i32)> },
    Alert { view: u64, text: String },
    Crashed { view: u64 },
    PageBackground { view: u64, argb: u32 },
    /// Open this URL here (another launch handed it over, or a link wants a new tab).
    OpenUrl { url: String },
    /// The browser's settings (the Hub's JSON), at start and after every change.
    Settings { json: String },
    /// A page was visited (history).
    Visited { url: String, title: String },
    VisitTitle { url: String, title: String },
    Download(Download),
    DownloadRemoved { id: u64 },
    /// The cursor the page wants over it (a mouse).
    Cursor { view: u64, cursor: metro_ui::Cursor },
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStatus {
    InProgress,
    Paused,
    Completed,
    Canceled,
    Failed,
}

#[derive(Debug, Clone)]
pub struct Download {
    pub id: u64,
    pub status: DownloadStatus,
    pub done: u64,
    pub total: Option<u64>,
    pub url: String,
    pub destination: String,
    pub error: String,
}

#[derive(Debug, Clone, Copy)]
pub enum DownloadAction {
    Cancel = 0,
    Pause = 1,
    Resume = 2,
}

pub fn download(id: u64, action: DownloadAction) {
    unsafe { lb_download(id, action as c_int) }
}

/// Forget finished, canceled and failed downloads.
pub fn prune_downloads() {
    unsafe { lb_prune_downloads() }
}

/// How starting went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    Running,
    /// A browser was already running and took our URLs.
    HandedOff,
    Failed,
}

fn take_text(raw: &RawEvent) -> String {
    if raw.text.is_null() {
        return String::new();
    }
    // SAFETY: the bridge gives a NUL-terminated malloc'd string that we own.
    let s = unsafe { CStr::from_ptr(raw.text) }.to_string_lossy().into_owned();
    unsafe { lb_free(raw.text) };
    s
}

static ENGINE_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the engine has started (calls before then are dropped by the bridge).
pub fn engine_up() -> bool {
    ENGINE_UP.load(std::sync::atomic::Ordering::Acquire)
}

pub fn set_engine_up() {
    ENGINE_UP.store(true, std::sync::atomic::Ordering::Release);
}

/// The dma-buf layouts the Wayland compositor imports: pages are then painted on the GPU and shown without copies.
pub fn set_presentation_modifiers(modifiers: &[u64]) {
    unsafe { lb_set_presentation_modifiers(modifiers.as_ptr(), modifiers.len() as c_int) }
}

/// Start Ladybird (the Hub and its helpers). `wake` is called from the bridge thread whenever events are waiting.
pub fn start(args: &[String], wake: Box<dyn Fn() + Send + Sync>) -> Started {
    extern "C" fn trampoline(user: *mut c_void) {
        // SAFETY: `user` is the leaked box below, alive for the whole process.
        let f = unsafe { &*(user as *const Box<dyn Fn() + Send + Sync>) };
        f();
    }
    let user = Box::into_raw(Box::new(wake)) as *mut c_void;
    let cargs: Vec<CString> = args.iter().map(|a| CString::new(a.as_str()).unwrap_or_default()).collect();
    let ptrs: Vec<*const c_char> = cargs.iter().map(|c| c.as_ptr()).collect();
    let rc = unsafe { lb_start(ptrs.len() as c_int, ptrs.as_ptr(), trampoline, user) };
    match rc {
        0 => Started::Running,
        1 => Started::HandedOff,
        _ => Started::Failed,
    }
}

pub fn next_event() -> Option<Event> {
    let mut raw = RawEvent {
        kind: 0,
        view: 0,
        fd: -1,
        page_id: 0,
        bitmap_id: 0,
        width: 0,
        height: 0,
        stride: 0,
        buffer_height: 0,
        dmabuf: 0,
        buffer_width: 0,
        drm_format: 0,
        modifier: 0,
        plane_count: 0,
        plane_fd: [-1; 4],
        plane_offset: [0; 4],
        plane_stride: [0; 4],
        text: std::ptr::null_mut(),
        a: 0,
        b: 0,
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
    loop {
        if unsafe { lb_next_event(&mut raw) } == 0 {
            return None;
        }
        let view = raw.view;
        let event = match raw.kind {
            1 => Event::ViewCreated { view },
            2 => {
                // SAFETY: the bridge hands us fresh descriptors for frame events.
                let image = if raw.dmabuf != 0 {
                    let planes = (0..raw.plane_count.clamp(0, 4) as usize)
                        .map(|i| metro_ui::DmaBufPlane {
                            fd: unsafe { OwnedFd::from_raw_fd(raw.plane_fd[i]) },
                            offset: raw.plane_offset[i],
                            stride: raw.plane_stride[i],
                        })
                        .collect();
                    metro_ui::ExternalImage::DmaBuf {
                        format: raw.drm_format,
                        modifier: raw.modifier,
                        buffer_width: raw.buffer_width,
                        buffer_height: raw.buffer_height,
                        planes,
                    }
                } else {
                    metro_ui::ExternalImage::Shm { fd: unsafe { OwnedFd::from_raw_fd(raw.fd) }, stride: raw.stride, buffer_height: raw.buffer_height }
                };
                Event::Frame { view, frame: Frame { page_id: raw.page_id, bitmap_id: raw.bitmap_id, width: raw.width, height: raw.height, image } }
            }
            3 => Event::ImagesRetired { view, page_id: raw.page_id, bitmap_id: (raw.bitmap_id >= 0).then_some(raw.bitmap_id) },
            4 => Event::Title { view, title: take_text(&raw) },
            5 => Event::Url { view, url: take_text(&raw) },
            6 => Event::Loading { view, loading: raw.a != 0 },
            7 => Event::History { view, back: raw.a != 0, forward: raw.b != 0 },
            8 => Event::TextInput { view, focused: raw.a != 0, caret: (raw.w > 0).then_some((raw.x, raw.y, raw.w, raw.h)) },
            9 => Event::Alert { view, text: take_text(&raw) },
            10 => Event::Crashed { view },
            11 => Event::PageBackground { view, argb: raw.a as u32 },
            12 => Event::Quit,
            13 => Event::OpenUrl { url: take_text(&raw) },
            14 => Event::Settings { json: take_text(&raw) },
            15 | 16 => {
                let text = take_text(&raw);
                let (url, title) = text.split_once('\n').unwrap_or((&text, ""));
                let (url, title) = (url.to_owned(), title.to_owned());
                if raw.kind == 15 {
                    Event::Visited { url, title }
                } else {
                    Event::VisitTitle { url, title }
                }
            }
            17 => {
                let text = take_text(&raw);
                let mut parts = text.splitn(3, '\n');
                let url = parts.next().unwrap_or("").to_owned();
                let destination = parts.next().unwrap_or("").to_owned();
                let error = parts.next().unwrap_or("").to_owned();
                Event::Download(Download {
                    id: raw.page_id,
                    status: match raw.bitmap_id {
                        0 => DownloadStatus::InProgress,
                        1 => DownloadStatus::Paused,
                        2 => DownloadStatus::Completed,
                        3 => DownloadStatus::Canceled,
                        _ => DownloadStatus::Failed,
                    },
                    done: raw.a.max(0) as u64,
                    total: (raw.b >= 0).then_some(raw.b as u64),
                    url,
                    destination,
                    error,
                })
            }
            18 => Event::DownloadRemoved { id: raw.page_id },
            19 => {
                use metro_ui::Cursor as C;
                let cursor = match raw.a {
                    1 => C::Pointer,
                    2 => C::Text,
                    3 => C::Crosshair,
                    4 => C::Move,
                    5 => C::Wait,
                    6 => C::Progress,
                    7 => C::NotAllowed,
                    8 => C::EwResize,
                    9 => C::NsResize,
                    10 => C::NwseResize,
                    11 => C::NeswResize,
                    12 => C::Grab,
                    13 => C::Grabbing,
                    14 => C::Help,
                    15 => C::Hidden,
                    16 => C::ZoomIn,
                    17 => C::ZoomOut,
                    _ => C::Default,
                };
                Event::Cursor { view, cursor }
            }
            _ => {
                if !raw.text.is_null() {
                    unsafe { lb_free(raw.text) };
                }
                continue;
            }
        };
        return Some(event);
    }
}

pub fn create_view(width: i32, height: i32, dpr: f64) {
    unsafe { lb_create_view(width, height, dpr) }
}
pub fn set_viewport(view: u64, width: i32, height: i32, dpr: f64) {
    unsafe { lb_set_viewport(view, width, height, dpr) }
}
pub fn set_visible(view: u64, visible: bool) {
    unsafe { lb_set_visible(view, visible as c_int) }
}
pub fn load(view: u64, input: &str) {
    if let Ok(c) = CString::new(input) {
        unsafe { lb_load(view, c.as_ptr()) }
    }
}
pub fn history(view: u64, delta: i32) {
    unsafe { lb_history(view, delta) }
}
pub fn reload(view: u64) {
    unsafe { lb_reload(view) }
}
pub fn stop(view: u64) {
    unsafe { lb_stop(view) }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub enum Pointer {
    Down = 0,
    Up = 1,
    Move = 2,
    Cancel = 3,
}
pub fn touch(view: u64, kind: Pointer, x: i32, y: i32, id: i32) {
    unsafe { lb_touch(view, kind as c_int, x, y, id) }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollPhase {
    Ongoing = 1,
    Momentum = 2,
    Ended = 3,
}
pub fn scroll(view: u64, x: i32, y: i32, dx: f64, dy: f64, phase: ScrollPhase) {
    unsafe { lb_scroll(view, x, y, dx, dy, phase as c_int) }
}
pub fn pinch(view: u64, x: i32, y: i32, scale_delta: f64, continues: bool) {
    unsafe { lb_pinch(view, x, y, scale_delta, continues as c_int) }
}
pub fn commit_text(view: u64, text: &str) {
    if let Ok(c) = CString::new(text) {
        unsafe { lb_commit_text(view, c.as_ptr()) }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Key {
    Backspace = 1,
    Enter = 2,
}
pub fn key(view: u64, key: Key) {
    unsafe { lb_key(view, key as c_int) }
}
/// Mouse buttons (`lb_mouse_button`).
pub const BUTTON_LEFT: i32 = 1;
pub const BUTTON_RIGHT: i32 = 2;
pub const BUTTON_MIDDLE: i32 = 4;

/// Modifier keys as the bridge takes them (`lb_modifier`).
pub fn modifiers(m: metro_ui::Mods) -> i32 {
    (m.shift as i32) | (m.ctrl as i32) << 1 | (m.alt as i32) << 2 | (m.logo as i32) << 3
}

/// The mouse over the page (device px): `button` = the button that went down or up, `buttons` = those held after.
#[allow(clippy::too_many_arguments)]
pub fn mouse(view: u64, kind: Pointer, x: i32, y: i32, button: i32, buttons: i32, mods: metro_ui::Mods, click_count: i32) {
    unsafe { lb_mouse(view, kind as c_int, x, y, button, buttons, modifiers(mods), click_count) }
}
/// A mouse wheel (discrete notches) or touchpad scroll, by (dx, dy) CSS px.
pub fn wheel(view: u64, x: i32, y: i32, dx: f64, dy: f64, discrete: bool, mods: metro_ui::Mods) {
    unsafe { lb_wheel(view, x, y, dx, dy, discrete as c_int, modifiers(mods)) }
}
/// A hardware key, down or up.
pub fn keyboard(view: u64, k: &metro_ui::Key) {
    let code_point = k.ch.map_or(0, |c| c as u32);
    unsafe { lb_keyboard(view, k.pressed as c_int, k.code as c_int, code_point, modifiers(k.mods), k.repeat as c_int) }
}
/// The user agent from the next load on: a preset name of Ladybird's.
pub fn set_user_agent(preset: &str) {
    if let Ok(c) = CString::new(preset) {
        unsafe { lb_set_user_agent(c.as_ptr()) }
    }
}
pub fn release_frame(page_id: u64, bitmap_id: i32) {
    unsafe { lb_release_frame(page_id, bitmap_id) }
}
/// Change settings: `changes` holds the members to change, nested as in the settings JSON.
pub fn update_settings(changes: &str) {
    if let Ok(c) = CString::new(changes) {
        unsafe { lb_update_settings(c.as_ptr()) }
    }
}
pub fn clear_browsing_data(history: bool, site_data: bool, cached_files: bool, download_history: bool) {
    unsafe { lb_clear_browsing_data(history as c_int, site_data as c_int, cached_files as c_int, download_history as c_int) }
}
/// Download the enabled content blocker lists that were never downloaded.
pub fn download_content_blocker_lists() {
    unsafe { lb_download_content_blocker_lists() }
}
pub fn quit() {
    unsafe { lb_quit() }
}
