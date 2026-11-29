//! The Wayland side: one xdg toplevel whose content is retained layers as
//! subsurfaces (see `wl_layers`), touch input, the Escape key (kite's nav
//! bar "back"), text-input-v3 (kite's on-screen keyboard), fractional
//! scale. The window's own surface is a 1x1 black buffer stretched by the
//! viewport.
//!
//! A frame runs only when the [`Stack`] has something new (a touch, a key,
//! a wake-up, a timer, an accent change) or animates; while animating,
//! frames are paced by frame callbacks. Idle = blocked in `poll`.
//! `METRO_STATS=1` logs every frame's painted layers and pixels.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    data_device_manager::{
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{CopyPasteSource, DataSourceHandler},
        DataDeviceManagerState, WritePipe,
    },
    delegate_compositor, delegate_data_device, delegate_output, delegate_registry, delegate_seat, delegate_shm, delegate_subcompositor, delegate_touch,
    delegate_xdg_shell, delegate_xdg_window,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{self, EventLoop},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{touch::TouchHandler, Capability, SeatHandler, SeatState},
    shell::{
        xdg::{
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgShell,
        },
        WaylandSurface,
    },
    shm::{
        slot::{Buffer, SlotPool},
        Shm, ShmHandler,
    },
    subcompositor::SubcompositorState,
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_buffer, wl_data_device, wl_data_device_manager::DndAction, wl_data_source, wl_keyboard, wl_output, wl_seat, wl_shm, wl_shm_pool, wl_surface, wl_touch},
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::{
        wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
        wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
    },
    linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1},
    alpha_modifier::v1::client::{wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1, wp_alpha_modifier_v1::WpAlphaModifierV1},
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    text_input::zv3::client::{
        zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        zwp_text_input_v3::{self, ContentHint, ContentPurpose, ZwpTextInputV3},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

use crate::{
    stack::{keys, Cursor, Key, Mods, Page, Phase, PointerEvent, Purpose, Stack, TextEvent, TextState, Waker},
    theme,
    wl_layers::{ExternalBufferKey, WlBackend},
};

/// Evdev key codes the shell sends.
const KEY_ESC: u32 = 1;
const KEY_BACKSPACE: u32 = 14;
const KEY_ENTER: u32 = 28;

/// (evdev code, unshifted, shifted): the US layout's character keys, as kite's seat keymap has them.
const US_KEYS: &[(u32, char, char)] = &[
    (2, '1', '!'), (3, '2', '@'), (4, '3', '#'), (5, '4', '$'), (6, '5', '%'),
    (7, '6', '^'), (8, '7', '&'), (9, '8', '*'), (10, '9', '('), (11, '0', ')'),
    (12, '-', '_'), (13, '=', '+'),
    (16, 'q', 'Q'), (17, 'w', 'W'), (18, 'e', 'E'), (19, 'r', 'R'), (20, 't', 'T'),
    (21, 'y', 'Y'), (22, 'u', 'U'), (23, 'i', 'I'), (24, 'o', 'O'), (25, 'p', 'P'),
    (26, '[', '{'), (27, ']', '}'),
    (30, 'a', 'A'), (31, 's', 'S'), (32, 'd', 'D'), (33, 'f', 'F'), (34, 'g', 'G'),
    (35, 'h', 'H'), (36, 'j', 'J'), (37, 'k', 'K'), (38, 'l', 'L'),
    (39, ';', ':'), (40, '\'', '"'), (41, '`', '~'), (43, '\\', '|'),
    (44, 'z', 'Z'), (45, 'x', 'X'), (46, 'c', 'C'), (47, 'v', 'V'), (48, 'b', 'B'),
    (49, 'n', 'N'), (50, 'm', 'M'), (51, ',', '<'), (52, '.', '>'), (53, '/', '?'),
    (57, ' ', ' '),
    // Keypad (Num Lock on).
    (55, '*', '*'), (71, '7', '7'), (72, '8', '8'), (73, '9', '9'), (74, '-', '-'), (75, '4', '4'), (76, '5', '5'),
    (77, '6', '6'), (78, '+', '+'), (79, '1', '1'), (80, '2', '2'), (81, '3', '3'), (82, '0', '0'), (83, '.', '.'),
    (98, '/', '/'),
];

/// The character a key types on the US layout.
fn us_char(code: u32, shift: bool, caps: bool) -> Option<char> {
    let &(_, lo, hi) = US_KEYS.iter().find(|k| k.0 == code)?;
    let upper = if lo.is_ascii_alphabetic() { shift != caps } else { shift };
    Some(if upper { hi } else { lo })
}

fn cursor_shape(c: Cursor) -> Shape {
    match c {
        Cursor::Default | Cursor::Hidden => Shape::Default,
        Cursor::Pointer => Shape::Pointer,
        Cursor::Text => Shape::Text,
        Cursor::Crosshair => Shape::Crosshair,
        Cursor::Move => Shape::Move,
        Cursor::Wait => Shape::Wait,
        Cursor::Progress => Shape::Progress,
        Cursor::NotAllowed => Shape::NotAllowed,
        Cursor::EwResize => Shape::EwResize,
        Cursor::NsResize => Shape::NsResize,
        Cursor::NwseResize => Shape::NwseResize,
        Cursor::NeswResize => Shape::NeswResize,
        Cursor::Grab => Shape::Grab,
        Cursor::Grabbing => Shape::Grabbing,
        Cursor::Help => Shape::Help,
        Cursor::ZoomIn => Shape::ZoomIn,
        Cursor::ZoomOut => Shape::ZoomOut,
    }
}

pub fn set_uclamp_min(value: u32) -> std::io::Result<()> {
    #[repr(C)]
    struct SchedAttr {
        size: u32,
        sched_policy: u32,
        sched_flags: u64,
        sched_nice: i32,
        sched_priority: u32,
        sched_runtime: u64,
        sched_deadline: u64,
        sched_period: u64,
        sched_util_min: u32,
        sched_util_max: u32,
    }
    const SCHED_FLAG_KEEP_POLICY: u64 = 0x08;
    const SCHED_FLAG_KEEP_PARAMS: u64 = 0x10;
    const SCHED_FLAG_UTIL_CLAMP_MIN: u64 = 0x20;
    let attr = SchedAttr {
        size: std::mem::size_of::<SchedAttr>() as u32,
        sched_policy: 0,
        sched_flags: SCHED_FLAG_KEEP_POLICY | SCHED_FLAG_KEEP_PARAMS | SCHED_FLAG_UTIL_CLAMP_MIN,
        sched_nice: 0,
        sched_priority: 0,
        sched_runtime: 0,
        sched_deadline: 0,
        sched_period: 0,
        sched_util_min: value.min(1024),
        sched_util_max: 0,
    };
    // SAFETY: pid 0 = the calling thread; attr is a valid, sized sched_attr.
    let r = unsafe { libc::syscall(libc::SYS_sched_setattr, 0, &attr as *const SchedAttr, 0) };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Open the window and run the app until it quits. `make` builds the first
/// page; it gets the [`Waker`] for threads that produce data.
pub fn run(app_id: &str, title: &str, make: impl FnOnce(Waker) -> Box<dyn Page>) {
    let conn = match Connection::connect_to_env() {
        Ok(conn) => conn,
        Err(err) => {
            eprintln!("{app_id}: no Wayland display: {err}");
            std::process::exit(1);
        }
    };
    let (globals, event_queue) = registry_queue_init(&conn).expect("registry");
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<Win> = EventLoop::try_new().expect("event loop");
    WaylandSource::new(conn.clone(), event_queue).insert(event_loop.handle()).expect("wayland source");

    let woken = Arc::new(AtomicBool::new(false));
    let (ping, ping_source) = calloop::ping::make_ping().expect("ping");
    event_loop.handle().insert_source(ping_source, |_, _, _| {}).expect("ping source");
    // Pasted text read by a helper thread arrives here.
    let pasted: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (paste_ping, paste_source) = calloop::ping::make_ping().expect("ping");
    event_loop.handle().insert_source(paste_source, |_, _, _| {}).expect("ping source");
    let waker = {
        let woken = woken.clone();
        let ping = Mutex::new(ping);
        Waker::new(move || {
            if !woken.swap(true, Ordering::AcqRel) {
                if let Ok(p) = ping.lock() {
                    p.ping();
                }
            }
        })
    };

    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let subcompositor = SubcompositorState::bind(compositor.wl_compositor().clone(), &globals, &qh).expect("wl_subcompositor");
    let xdg_shell = XdgShell::bind(&globals, &qh).expect("xdg_wm_base");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm");
    let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()).ok();
    let fractional_manager = globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ()).ok();
    let alpha = globals.bind::<WpAlphaModifierV1, _, _>(&qh, 1..=1, ()).ok();
    let text_input_manager = globals.bind::<ZwpTextInputManagerV3, _, _>(&qh, 1..=1, ()).ok();
    let data_device_manager = DataDeviceManagerState::bind(&globals, &qh).ok();
    let cursor_shape_manager = globals.bind::<WpCursorShapeManagerV1, _, _>(&qh, 1..=1, ()).ok();
    if alpha.is_none() {
        eprintln!("{app_id}: no wp_alpha_modifier_v1: layers will not fade");
    }

    let surface = compositor.create_surface(&qh);
    let viewport = viewporter.as_ref().map(|v| v.get_viewport(&surface, &qh, ()));
    let fractional = match (&viewport, &fractional_manager) {
        (Some(_), Some(m)) => Some(m.get_fractional_scale(&surface, &qh, ())),
        _ => None,
    };
    let window = xdg_shell.create_window(surface.clone(), WindowDecorations::RequestServer, &qh);
    window.set_title(title);
    window.set_app_id(app_id);
    window.commit();

    crate::text::preload();
    theme::poll();
    let now = Instant::now();
    let root = make(waker.clone());
    let pool = SlotPool::new(1080 * 2400 * 4, &shm).expect("shm pool");
    let mut backend = WlBackend::new(pool, &compositor, subcompositor, viewporter, alpha, surface, qh.clone());
    backend.set_shm(shm.wl_shm().clone());
    // GPU images from other processes (the browser's pages), imported as they are. v3: modifiers, no feedback objects.
    if let Ok(dmabuf) = globals.bind::<ZwpLinuxDmabufV1, _, _>(&qh, 3..=3, ()) {
        backend.set_dmabuf(dmabuf);
    }
    let mut stack = Stack::new(root, waker, now);
    stack.set_has_viewport(backend.has_viewport());
    let mut win = Win {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        shm,
        backend,
        background: None,
        window,
        viewport,
        _fractional: fractional,
        touch: None,
        touch_id: None,
        pointer: None,
        pointer_pos: (0.0, 0.0),
        pointer_down: false,
        pointer_native: false,
        pointer_serial: None,
        axis_discrete: true,
        cursor_shape_manager,
        cursor_device: None,
        cursor: Cursor::Default,
        mods: Mods::default(),
        caps: false,
        repeat_rate: 25,
        repeat_delay: 600,
        repeating: None,
        touch_id2: None,
        keyboard: None,
        scale120: None,
        int_scale: 3,
        text_input_manager,
        text_input: None,
        ti_entered: false,
        ti_enabled: false,
        ti_wanted: None,
        ti_pending: Vec::new(),
        data_device_manager,
        data_device: None,
        copy_source: None,
        copied: String::new(),
        last_serial: 0,
        pasted,
        paste_ping,
        width: 360,
        height: 730,
        configured: false,
        exit: false,
        frame_pending: false,
        stack,
        stats: std::env::var_os("METRO_STATS").is_some(),
        frame_no: 0,
    };

    if let Err(err) = set_uclamp_min(768) {
        eprintln!("{app_id}: no CPU boost: {err}");
    }
    while !win.exit {
        let now = Instant::now();
        let timeout = if !win.frame_pending && win.configured && win.stack.needs_frame(now) {
            Some(Duration::from_millis(4))
        } else {
            win.stack.timer(now)
        };
        // A held key repeats.
        let timeout = match (timeout, win.repeating.as_ref().map(|r| r.1.saturating_duration_since(now))) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if event_loop.dispatch(timeout, &mut win).is_err() {
            break;
        }
        let now = Instant::now();
        // External frames the compositor let go of go back to the page.
        let released = std::mem::take(&mut win.backend.released);
        let external_released = !released.is_empty();
        if external_released {
            win.stack.scene_mut().external_released(released);
        }
        if woken.swap(false, Ordering::AcqRel) || external_released {
            win.stack.wake(now);
        }
        let paste = win.pasted.lock().ok().and_then(|mut p| p.take());
        if let Some(text) = paste {
            win.stack.text(TextEvent::Insert(text), now);
        }
        win.stack.poll_timer(now);
        win.repeat_key(now);
        win.after_events();
        if win.stack.exit_requested() {
            break;
        }
    }
}

struct Win {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    backend: WlBackend<Win>,
    /// The window's own 1x1 black buffer (stretched) or full-size without a viewport.
    background: Option<(Buffer, (u32, u32))>,
    window: Window,
    viewport: Option<WpViewport>,
    /// Kept alive: dropping it would stop preferred-scale events.
    _fractional: Option<WpFractionalScaleV1>,
    touch: Option<wl_touch::WlTouch>,
    touch_id: Option<i32>,
    /// The mouse (a docked desktop): where it is, and whether the left button drives a
    /// touch (a click is a tap, a drag a finger drag).
    pointer: Option<wayland_client::protocol::wl_pointer::WlPointer>,
    pointer_pos: (f32, f32),
    pointer_down: bool,
    /// The page handles the held left button itself ([`Page::pointer`]), not as a touch.
    pointer_native: bool,
    /// The pointer's enter serial while it is over the window (cursor changes need it).
    pointer_serial: Option<u32>,
    /// The wheel events of this pointer frame come from a notched wheel.
    axis_discrete: bool,
    cursor_shape_manager: Option<WpCursorShapeManagerV1>,
    cursor_device: Option<WpCursorShapeDeviceV1>,
    cursor: Cursor,
    /// Hardware keyboard: modifiers held, Caps Lock, key repeat (per second, ms) and the key repeating (next time).
    mods: Mods,
    caps: bool,
    repeat_rate: i32,
    repeat_delay: i32,
    repeating: Option<(u32, Instant)>,
    /// A second finger (pinch).
    touch_id2: Option<i32>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    scale120: Option<u32>,
    int_scale: i32,
    text_input_manager: Option<ZwpTextInputManagerV3>,
    text_input: Option<ZwpTextInputV3>,
    ti_entered: bool,
    ti_enabled: bool,
    ti_wanted: Option<TextState>,
    ti_pending: Vec<TextEvent>,
    data_device_manager: Option<DataDeviceManagerState>,
    data_device: Option<DataDevice>,
    /// What we offer as the clipboard while we own it.
    copy_source: Option<CopyPasteSource>,
    copied: String,
    /// Serial of the last touch down (selection requests need one).
    last_serial: u32,
    pasted: Arc<Mutex<Option<String>>>,
    paste_ping: calloop::ping::Ping,
    width: u32,
    height: u32,
    configured: bool,
    exit: bool,
    frame_pending: bool,
    stack: Stack,
    stats: bool,
    frame_no: u64,
}

impl Win {
    fn scale(&self) -> f32 {
        match (self.scale120, &self.viewport) {
            (Some(s), Some(_)) => s as f32 / 120.0,
            _ => self.int_scale as f32,
        }
    }

    fn resized(&mut self) {
        self.backend.int_scale = self.int_scale;
        let s = self.scale();
        self.stack.resize(self.width as f32, self.height as f32, s, Instant::now());
    }

    fn after_events(&mut self) {
        if let Some(title) = self.stack.take_title() {
            self.window.set_title(title);
        }
        if let Some(c) = self.stack.take_cursor() {
            if c != self.cursor {
                self.cursor = c;
                self.apply_cursor();
            }
        }
        if let Some(kbd) = self.stack.take_keyboard() {
            self.ti_wanted = kbd;
            self.sync_text_input();
        }
        if let Some(text) = self.stack.take_clipboard() {
            self.copy(text);
        }
        if self.stack.take_paste() {
            self.paste();
        }
        if self.stack.exit_requested() {
            self.exit = true;
        }
        self.maybe_frame();
    }

    /// Show the page's cursor while the pointer is over the window.
    fn apply_cursor(&self) {
        let (Some(serial), Some(pointer)) = (self.pointer_serial, &self.pointer) else { return };
        if self.cursor == Cursor::Hidden {
            pointer.set_cursor(serial, None, 0, 0);
        } else if let Some(dev) = &self.cursor_device {
            dev.set_shape(serial, cursor_shape(self.cursor));
        }
    }

    /// A key went down or up: the page first, then the toolkit's own keys.
    fn key(&mut self, code: u32, pressed: bool, repeat: bool, now: Instant) {
        let ch = us_char(code, self.mods.shift, self.caps);
        let k = Key { code, ch, pressed, repeat, mods: self.mods };
        if self.stack.key(&k, now) || !pressed {
            return;
        }
        match code {
            KEY_ESC => self.stack.back(now),
            KEY_BACKSPACE => self.stack.text(TextEvent::Backspace, now),
            KEY_ENTER | keys::KP_ENTER => self.stack.text(TextEvent::Enter, now),
            _ => {
                if let (Some(c), false) = (ch, self.mods.ctrl || self.mods.alt || self.mods.logo) {
                    self.stack.text(TextEvent::Insert(c.to_string()), now);
                }
            }
        }
    }

    fn repeat_key(&mut self, now: Instant) {
        let Some((code, at)) = self.repeating else { return };
        if at > now {
            return;
        }
        let every = Duration::from_millis((1000 / self.repeat_rate.max(1)) as u64);
        self.repeating = Some((code, (at + every).max(now)));
        self.key(code, true, true, now);
    }

    fn sync_text_input(&mut self) {
        let Some(ti) = &self.text_input else { return };
        if !self.ti_entered {
            return;
        }
        match &self.ti_wanted {
            Some(state) => {
                if !self.ti_enabled {
                    ti.enable();
                    self.ti_enabled = true;
                }
                let cursor = state.cursor.min(state.text.len()) as i32;
                let anchor = self.stack.keyboard_anchor().map_or(cursor, |a| a.min(state.text.len()) as i32);
                ti.set_surrounding_text(state.text.clone(), cursor, anchor);
                ti.set_text_change_cause(zwp_text_input_v3::ChangeCause::Other);
                let purpose = match state.purpose {
                    Purpose::Normal => ContentPurpose::Normal,
                    Purpose::Password => ContentPurpose::Password,
                    Purpose::Number => ContentPurpose::Number,
                    Purpose::Url => ContentPurpose::Url,
                    Purpose::Email => ContentPurpose::Email,
                };
                let hint = if state.purpose == Purpose::Password { ContentHint::SensitiveData | ContentHint::HiddenText } else { ContentHint::None };
                ti.set_content_type(hint, purpose);
                let r = state.rect;
                ti.set_cursor_rectangle(r.x as i32, r.y as i32, r.w as i32, r.h as i32);
                ti.commit();
            }
            None => {
                if self.ti_enabled {
                    ti.disable();
                    ti.commit();
                    self.ti_enabled = false;
                }
            }
        }
    }

    /// Own the clipboard with `text`.
    fn copy(&mut self, text: String) {
        let (Some(m), Some(dev)) = (&self.data_device_manager, &self.data_device) else { return };
        let qh = self.stack_qh();
        let source = m.create_copy_paste_source(&qh, ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "TEXT", "STRING"]);
        source.set_selection(dev, self.last_serial);
        self.copy_source = Some(source);
        self.copied = text;
    }

    /// Read the clipboard on a helper thread; it arrives as an insert.
    fn paste(&mut self) {
        let Some(dev) = &self.data_device else { return };
        let Some(offer) = dev.data().selection_offer() else { return };
        let mime = offer.with_mime_types(|m| {
            ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"].into_iter().find(|t| m.iter().any(|x| x == t)).map(str::to_owned)
        });
        let Some(mime) = mime else { return };
        let Ok(pipe) = offer.receive(mime) else { return };
        let (slot, ping) = (self.pasted.clone(), self.paste_ping.clone());
        std::thread::spawn(move || {
            use std::io::Read;
            let mut file = std::fs::File::from(std::os::fd::OwnedFd::from(pipe));
            let mut buf = Vec::new();
            if file.by_ref().take(1 << 20).read_to_end(&mut buf).is_ok() && !buf.is_empty() {
                if let Ok(mut s) = slot.lock() {
                    *s = Some(String::from_utf8_lossy(&buf).into_owned());
                }
                ping.ping();
            }
        });
    }

    fn update_can_paste(&mut self) {
        let can = self.data_device.as_ref().and_then(|d| d.data().selection_offer()).is_some_and(|o| {
            o.with_mime_types(|m| m.iter().any(|t| t.starts_with("text/") || t == "UTF8_STRING" || t == "STRING" || t == "TEXT"))
        });
        self.stack.set_can_paste(can);
    }

    fn maybe_frame(&mut self) {
        if !self.configured || self.frame_pending {
            return;
        }
        theme::poll();
        let now = Instant::now();
        if self.stack.needs_frame(now) {
            self.run_frame(now);
        }
    }

    /// The window's background buffer (once per size).
    fn background(&mut self) {
        let size = if self.viewport.is_some() { (1, 1) } else { (self.width * self.int_scale as u32, self.height * self.int_scale as u32) };
        if self.background.as_ref().is_some_and(|b| b.1 == size) {
            return;
        }
        let Ok((b, data)) = self.backend.pool.create_buffer(size.0 as i32, size.1 as i32, size.0 as i32 * 4, wl_shm::Format::Argb8888) else { return };
        for px in data.chunks_exact_mut(4) {
            px.copy_from_slice(&[0, 0, 0, 255]);
        }
        let surface = self.window.wl_surface();
        match &self.viewport {
            Some(vp) => {
                surface.set_buffer_scale(1);
                vp.set_destination(self.width as i32, self.height as i32);
            }
            None => surface.set_buffer_scale(self.int_scale),
        }
        if b.attach_to(surface).is_ok() {
            surface.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        }
        self.background = Some((b, size));
    }

    fn run_frame(&mut self, now: Instant) {
        self.stack.frame(now, &mut self.backend);
        self.background();
        let external = self.stack.scene_mut().take_external_updates();
        self.backend.apply_external(external);
        let changed = self.backend.present(self.stack.scene());
        let animating = self.stack.animating(now);
        if self.stats {
            self.frame_no += 1;
            let st = self.stack.scene().stats();
            if !st.painted.is_empty() || changed {
                let list: Vec<String> = st.painted.iter().map(|(id, n, px)| format!("{n}#{} {px}", id.0)).collect();
                eprintln!("frame {}: {} px painted [{}] layers={}", self.frame_no, st.pixels(), list.join(", "), self.backend.layer_count());
            }
        }
        let surface = self.window.wl_surface();
        if animating {
            surface.frame(&self.stack_qh(), surface.clone());
            self.frame_pending = true;
        }
        if changed || animating {
            surface.commit();
        }
    }

    fn stack_qh(&self) -> QueueHandle<Win> {
        self.backend.qh().clone()
    }
}

impl CompositorHandler for Win {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, factor: i32) {
        if surface == self.window.wl_surface() && factor >= 1 && factor != self.int_scale {
            self.int_scale = factor;
            self.resized();
        }
    }

    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _time: u32) {
        self.frame_pending = false;
        self.maybe_frame();
    }

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Win {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for Win {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.exit = true;
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, configure: WindowConfigure, _serial: u32) {
        if let (Some(w), Some(h)) = configure.new_size {
            self.width = w.get();
            self.height = h.get();
        }
        self.resized();
        if configure.is_activated() {
            theme::poll();
        }
        self.configured = true;
        self.stack.mark_dirty();
        self.frame_pending = false;
        if let Some(vp) = &self.viewport {
            vp.set_destination(self.width as i32, self.height as i32);
        }
        self.maybe_frame();
        // The first configure must be answered with a commit.
        self.window.wl_surface().commit();
    }
}

impl SeatHandler for Win {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Touch && self.touch.is_none() {
            self.touch = self.seat_state.get_touch(qh, &seat).ok();
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = Some(seat.get_keyboard(qh, ()));
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            let pointer = seat.get_pointer(qh, ());
            self.cursor_device = self.cursor_shape_manager.as_ref().map(|m| m.get_pointer(&pointer, qh, ()));
            self.pointer = Some(pointer);
        }
        if self.data_device.is_none() {
            if let Some(m) = &self.data_device_manager {
                self.data_device = Some(m.get_data_device(qh, &seat));
            }
        }
        if self.text_input.is_none() {
            if let Some(m) = &self.text_input_manager {
                self.text_input = Some(m.get_text_input(&seat, qh, ()));
            }
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Touch {
            if let Some(touch) = self.touch.take() {
                touch.release();
            }
        }
        if capability == Capability::Keyboard {
            if let Some(k) = self.keyboard.take() {
                k.release();
            }
        }
        if capability == Capability::Pointer {
            if let Some(d) = self.cursor_device.take() {
                d.destroy();
            }
            if let Some(p) = self.pointer.take() {
                p.release();
            }
            self.pointer_serial = None;
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl TouchHandler for Win {
    #[allow(clippy::too_many_arguments)]
    fn down(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        serial: u32,
        _time: u32,
        _surface: wl_surface::WlSurface,
        id: i32,
        position: (f64, f64),
    ) {
        self.last_serial = serial;
        if self.touch_id.is_none() {
            self.touch_id = Some(id);
            self.stack.touch(Phase::Down, position.0 as f32, position.1 as f32, Instant::now());
        } else if self.touch_id2.is_none() {
            self.touch_id2 = Some(id);
            self.stack.touch2(Phase::Down, position.0 as f32, position.1 as f32, Instant::now());
        }
    }

    fn up(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _serial: u32, _time: u32, id: i32) {
        if self.touch_id == Some(id) {
            self.touch_id = None;
            self.stack.touch_up(Instant::now());
        } else if self.touch_id2 == Some(id) {
            self.touch_id2 = None;
            self.stack.touch2(Phase::Up, f32::NAN, f32::NAN, Instant::now());
        }
    }

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _time: u32, id: i32, position: (f64, f64)) {
        if self.touch_id == Some(id) {
            self.stack.touch(Phase::Move, position.0 as f32, position.1 as f32, Instant::now());
        } else if self.touch_id2 == Some(id) {
            self.stack.touch2(Phase::Move, position.0 as f32, position.1 as f32, Instant::now());
        }
    }

    fn shape(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _id: i32, _major: f64, _minor: f64) {}

    fn orientation(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _id: i32, _orientation: f64) {}

    fn cancel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch) {
        let second = self.touch_id2.take().is_some();
        if self.touch_id.take().is_some() || second {
            self.stack.touch_cancel(Instant::now());
        }
    }
}

/// The mouse goes to the page first ([`Page::pointer`]). What it leaves drives the same input path as touch: the
/// left button down/up is a finger down/up at the pointer, moving with it held is a drag; the wheel scrolls (a short
/// drag).
impl Dispatch<wayland_client::protocol::wl_pointer::WlPointer, ()> for Win {
    fn event(
        state: &mut Self,
        _: &wayland_client::protocol::wl_pointer::WlPointer,
        event: wayland_client::protocol::wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState, Event};
        const BTN_LEFT: u32 = 0x110;
        let now = Instant::now();
        match event {
            Event::Enter { serial, surface_x, surface_y, .. } => {
                state.last_serial = serial;
                state.pointer_serial = Some(serial);
                state.pointer_pos = (surface_x as f32, surface_y as f32);
                state.apply_cursor();
                let (x, y) = state.pointer_pos;
                state.stack.pointer(&PointerEvent::Motion { x, y }, now);
            }
            Event::Leave { .. } => {
                state.pointer_serial = None;
                if std::mem::take(&mut state.pointer_down) && !std::mem::take(&mut state.pointer_native) && state.touch_id.is_none() {
                    state.stack.touch_cancel(now);
                }
                state.pointer_native = false;
                state.stack.pointer(&PointerEvent::Leave, now);
            }
            Event::Motion { surface_x, surface_y, .. } => {
                state.pointer_pos = (surface_x as f32, surface_y as f32);
                let (x, y) = state.pointer_pos;
                if state.pointer_down && !state.pointer_native {
                    state.stack.touch(Phase::Move, x, y, now);
                } else {
                    state.stack.pointer(&PointerEvent::Motion { x, y }, now);
                }
            }
            Event::Button { serial, button, state: WEnum::Value(b), .. } => {
                state.last_serial = serial;
                let (x, y) = state.pointer_pos;
                let pressed = b == ButtonState::Pressed;
                if button != BTN_LEFT {
                    state.stack.pointer(&PointerEvent::Button { x, y, button, pressed }, now);
                    return;
                }
                // A real finger already down owns the touch path.
                if state.touch_id.is_some() {
                    return;
                }
                match b {
                    ButtonState::Pressed if !state.pointer_down => {
                        state.pointer_down = true;
                        state.pointer_native = state.stack.pointer(&PointerEvent::Button { x, y, button, pressed }, now);
                        if !state.pointer_native {
                            state.stack.touch(Phase::Down, x, y, now);
                        }
                    }
                    ButtonState::Released if state.pointer_down => {
                        state.pointer_down = false;
                        if std::mem::take(&mut state.pointer_native) {
                            state.stack.pointer(&PointerEvent::Button { x, y, button, pressed }, now);
                        } else {
                            state.stack.touch_up(now);
                        }
                    }
                    _ => {}
                }
            }
            Event::AxisSource { axis_source: WEnum::Value(source) } => {
                state.axis_discrete = source == AxisSource::Wheel || source == AxisSource::WheelTilt;
            }
            Event::Frame => state.axis_discrete = true,
            Event::Axis { axis: WEnum::Value(axis), value, .. } => {
                if state.touch_id.is_some() || value == 0.0 {
                    return;
                }
                let (x, y) = state.pointer_pos;
                let v = value as f32;
                let (dx, dy) = if axis == Axis::VerticalScroll { (0.0, v) } else { (v, 0.0) };
                if state.stack.pointer(&PointerEvent::Wheel { x, y, dx, dy, discrete: state.axis_discrete }, now) || state.pointer_down {
                    return;
                }
                // A quick drag the other way: content follows the wheel, without a fling.
                let (dx, dy) = (-dx * 3.0, -dy * 3.0);
                state.stack.touch(Phase::Down, x, y, now);
                state.stack.touch(Phase::Move, x + dx * 0.5, y + dy * 0.5, now + std::time::Duration::from_millis(60));
                state.stack.touch(Phase::Move, x + dx, y + dy, now + std::time::Duration::from_millis(120));
                state.stack.touch(Phase::Move, x + dx, y + dy, now + std::time::Duration::from_millis(400));
                state.stack.touch_up(now + std::time::Duration::from_millis(400));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Win {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Enter { .. } => {
                // Focus: pick up an accent changed while we were away.
                theme::poll();
            }
            wl_keyboard::Event::Leave { .. } => state.repeating = None,
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.repeat_rate = rate;
                state.repeat_delay = delay;
            }
            // xkb's real modifiers have fixed indices: Shift 0, Lock 1, Control 2, Mod1 (Alt) 3, Mod4 (Super) 6.
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, .. } => {
                let m = mods_depressed | mods_latched;
                state.mods = Mods { shift: m & 1 != 0, ctrl: m & 4 != 0, alt: m & 8 != 0, logo: m & 0x40 != 0 };
                state.caps = mods_locked & 2 != 0;
                state.stack.set_mods(state.mods);
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(key_state), .. } => {
                let now = Instant::now();
                let pressed = key_state == wl_keyboard::KeyState::Pressed;
                if pressed {
                    if state.repeat_rate > 0 && !keys::is_modifier(key) && key != KEY_ESC {
                        state.repeating = Some((key, now + Duration::from_millis(state.repeat_delay.max(0) as u64)));
                    }
                } else if state.repeating.is_some_and(|r| r.0 == key) {
                    state.repeating = None;
                }
                state.key(key, pressed, false, now);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for Win {
    fn event(state: &mut Self, _: &ZwpTextInputV3, event: zwp_text_input_v3::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwp_text_input_v3::Event::Enter { surface } => {
                if surface.id() == state.window.wl_surface().id() {
                    state.ti_entered = true;
                    state.ti_enabled = false;
                    state.sync_text_input();
                }
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                state.ti_entered = false;
                state.ti_enabled = false;
            }
            zwp_text_input_v3::Event::CommitString { text: Some(text) } => state.ti_pending.push(TextEvent::Insert(text)),
            zwp_text_input_v3::Event::DeleteSurroundingText { before_length, .. } if before_length > 0 => {
                state.ti_pending.insert(0, TextEvent::DeleteBefore(before_length as usize));
            }
            zwp_text_input_v3::Event::Done { .. } => {
                let now = Instant::now();
                for e in std::mem::take(&mut state.ti_pending) {
                    state.stack.text(e, now);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for Win {
    fn event(state: &mut Self, _: &WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            if state.scale120 != Some(scale) && scale > 0 {
                state.scale120 = Some(scale);
                state.resized();
            }
        }
    }
}

/// linux-dmabuf: the formats it lists (v3) are not needed; params are made with create_immed.
impl Dispatch<ZwpLinuxDmabufV1, ()> for Win {
    fn event(_: &mut Self, _: &ZwpLinuxDmabufV1, _: <ZwpLinuxDmabufV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwpLinuxBufferParamsV1, ()> for Win {
    fn event(_: &mut Self, _: &ZwpLinuxBufferParamsV1, _: <ZwpLinuxBufferParamsV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// Pools of external frames have no events.
impl Dispatch<wl_shm_pool::WlShmPool, ()> for Win {
    fn event(_: &mut Self, _: &wl_shm_pool::WlShmPool, _: wl_shm_pool::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// An external frame's buffer the compositor is done reading.
impl Dispatch<wl_buffer::WlBuffer, ExternalBufferKey> for Win {
    fn event(state: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, key: &ExternalBufferKey, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            state.backend.external_buffer_released(key.0);
        }
    }
}

/// Globals and objects without events.
macro_rules! no_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for Win {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
no_events!(WpViewporter, WpViewport, WpFractionalScaleManagerV1, ZwpTextInputManagerV3, WpAlphaModifierV1, WpAlphaModifierSurfaceV1, WpCursorShapeManagerV1, WpCursorShapeDeviceV1);

impl ShmHandler for Win {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl DataDeviceHandler for Win {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice, _: f64, _: f64, _: &wl_surface::WlSurface) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {}
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice, _: f64, _: f64) {}
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {
        self.update_can_paste();
    }
    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {}
}

impl DataOfferHandler for Win {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

impl DataSourceHandler for Win {
    fn accept_mime(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_source::WlDataSource, _: Option<String>) {}
    fn send_request(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_source::WlDataSource, _: String, pipe: WritePipe) {
        // A helper thread: a slow reader must not stall the UI.
        let text = self.copied.clone();
        std::thread::spawn(move || {
            use std::io::Write;
            let mut file = std::fs::File::from(std::os::fd::OwnedFd::from(pipe));
            let _ = file.write_all(text.as_bytes());
        });
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &wl_data_source::WlDataSource) {
        if self.copy_source.as_ref().is_some_and(|s| s.inner() == source) {
            self.copy_source = None;
        }
    }
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_source::WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_source::WlDataSource) {}
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_source::WlDataSource, _: DndAction) {}
}

delegate_data_device!(Win);
delegate_compositor!(Win);
delegate_subcompositor!(Win);
delegate_output!(Win);
delegate_shm!(Win);
delegate_seat!(Win);
delegate_touch!(Win);
delegate_xdg_shell!(Win);
delegate_xdg_window!(Win);
delegate_registry!(Win);

impl ProvidesRegistryState for Win {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}
