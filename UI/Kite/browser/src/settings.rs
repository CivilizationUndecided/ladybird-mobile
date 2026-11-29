//! The browser's settings: a Metro pivot over the Hub's settings JSON. Every
//! section is laid out to fit the phone's screen, so nothing scrolls; lists
//! of choices open as full-screen pickers, as in kite's Settings app.
//!
//! Changes go to the Hub (it owns the settings and saves them) and show here
//! at once; the Hub's next settings JSON confirms them.

use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use metro_ui::{
    controls,
    theme::{self, color, layout, size, space, typo},
    Canvas, Cx, Fill, LayerId, MessageBox, Page, Phase, Pivot, Rect, Switch, Touch,
};
use serde_json::{json, Value};

use crate::ffi::{self, Event};

/// What the browser page and its settings share: the settings, and bridge
/// events that arrive while the settings are on top (the browser takes them
/// when it is shown again).
#[derive(Default)]
pub struct Shared {
    pub settings: Value,
    pub pending: VecDeque<Event>,
    pub history: crate::store::History,
    pub bookmarks: crate::store::Bookmarks,
    /// Downloads by id, oldest first.
    pub downloads: std::collections::BTreeMap<u64, ffi::Download>,
    /// A page another page (the library) asks the browser to open when it is shown again.
    pub open_url: Option<String>,
}

/// Record what an event says about history, downloads or settings; `None` if it was one of those, else the event.
pub fn apply_library_event(shared: &SharedRef, event: Event) -> Option<Event> {
    let mut s = shared.borrow_mut();
    match event {
        Event::Visited { url, title } => s.history.visit(&url, &title, crate::store::now()),
        Event::VisitTitle { url, title } => s.history.set_title(&url, &title),
        Event::Download(d) => {
            s.downloads.insert(d.id, d);
        }
        Event::DownloadRemoved { id } => {
            s.downloads.remove(&id);
        }
        Event::Settings { json } => {
            if let Ok(v) = serde_json::from_str::<Value>(&json) {
                s.settings = v;
            }
        }
        other => return Some(other),
    }
    None
}

pub type SharedRef = Rc<RefCell<Shared>>;

/// Apply `changes` (as sent to the Hub) to `settings`, the way the Hub does.
pub fn merge(settings: &mut Value, changes: &Value) {
    let (Some(target), Some(changes)) = (settings.as_object_mut(), changes.as_object()) else { return };
    for (k, v) in changes {
        if v.is_null() {
            target.remove(k);
        } else if v.is_object() {
            let entry = target.entry(k.clone()).or_insert_with(|| json!({}));
            if !entry.is_object() {
                *entry = json!({});
            }
            merge(entry, v);
        } else {
            target.insert(k.clone(), v.clone());
        }
    }
}

/// Send `changes` to the Hub and show them here at once.
fn change(shared: &SharedRef, changes: Value) {
    merge(&mut shared.borrow_mut().settings, &changes);
    ffi::update_settings(&changes.to_string());
}

// ---------------------------------------------------------------------------
// What can be set

/// Ladybird's built-in search engines (LibWebView/SearchEngine.cpp).
pub const ENGINES: [&str; 11] = ["Bing", "Brave", "DuckDuckGo", "Ecosia", "Google", "Kagi", "Mojeek", "Qwant", "Startpage", "Yahoo", "Yandex"];
const COLORS: [(&str, &str); 3] = [("system", "follow the system"), ("light", "light"), ("dark", "dark")];
const ZOOMS: [f64; 9] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5];
const AUTOPLAY: [(&str, &str); 3] = [("allow-audio-and-video", "allow"), ("block-audio", "block sound"), ("block-audio-and-video", "block sound and video")];
const PERMISSION: [(&str, &str); 2] = [("ask", "ask"), ("block", "block")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Engine,
    Colors,
    Zoom,
    Autoplay,
    Permission(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Tog {
    ForceDark,
    Blocker,
    /// Fanboy's Annoyance List: "get our app" banners, newsletter and sign-up pop-ups, social widgets.
    Annoyances,
    Gpc,
}

fn get<'a>(s: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(s, |v, k| v.get(*k))
}

fn engine(s: &Value) -> String {
    get(s, &["searchEngine", "engine"]).and_then(Value::as_str).unwrap_or("DuckDuckGo").to_owned()
}

fn toggle_value(s: &Value, t: Tog) -> bool {
    match t {
        Tog::ForceDark => get(s, &["content", "enableForceDark"]).and_then(Value::as_bool).unwrap_or(false),
        // On only when it blocks something: Ladybird starts with every filter list off.
        Tog::Blocker => blocker_enabled(s) && BLOCKER_LISTS.iter().any(|l| get(s, &["contentBlockers", "builtInLists", l]).and_then(Value::as_bool) == Some(true)),
        Tog::Annoyances => blocker_enabled(s) && get(s, &["contentBlockers", "builtInLists", "fanboyAnnoyances"]).and_then(Value::as_bool) == Some(true),
        Tog::Gpc => get(s, &["globalPrivacyControl"]).and_then(Value::as_bool).unwrap_or(false),
    }
}

fn toggle_change(t: Tog, on: bool) -> Value {
    match t {
        Tog::ForceDark => json!({ "content": { "enableForceDark": on } }),
        Tog::Blocker if on => json!({
            "contentBlockers": { "enabled": true, "builtInLists": { "easyList": true, "easyPrivacy": true, "easyListCookie": true } },
            "backgroundNetworking": { "enabled": true, "features": { "contentBlockerSubscriptionUpdates": true } },
        }),
        Tog::Blocker => json!({ "contentBlockers": { "enabled": false } }),
        // Needs the blocker on: turning this on turns it on too.
        Tog::Annoyances if on => json!({
            "contentBlockers": { "enabled": true, "builtInLists": { "fanboyAnnoyances": true } },
            "backgroundNetworking": { "enabled": true, "features": { "contentBlockerSubscriptionUpdates": true } },
        }),
        Tog::Annoyances => json!({ "contentBlockers": { "builtInLists": { "fanboyAnnoyances": false } } }),
        Tog::Gpc => json!({ "globalPrivacyControl": on }),
    }
}

/// The lists "Block ads and trackers" turns on: ads, trackers, cookie notices.
const BLOCKER_LISTS: [&str; 3] = ["easyList", "easyPrivacy", "easyListCookie"];

/// Filters for "get our app" banners and pop-ups that the annoyance lists miss, kept as a marked block in the
/// engine's custom filters while "Block pop-ups and app banners" is on (any filters of the user's own stay as they are).
const APP_BANNER_FILTERS: &str = "! kite: app banners (Browser > settings > privacy)
##.smartbanner
##.smart-banner
##[id^=\"smartbanner\"]
##[class*=\"app-banner\"]
##[class*=\"AppBanner\"]
##[class*=\"open-in-app\"]
##[class*=\"get-the-app\"]
##[class*=\"app-download-banner\"]
speedtest.net##.MuiDialog-root:has(.rounded-4xl)
! kite: end
";

/// `filters` with the app-banner block in it (`on`) or taken out.
fn with_app_banner_filters(filters: &str, on: bool) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in filters.lines() {
        if line.starts_with("! kite: app banners") {
            skipping = true;
        } else if skipping && line == "! kite: end" {
            skipping = false;
        } else if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    if on {
        out.push_str(APP_BANNER_FILTERS);
    }
    out
}

/// Keep the app-banner filters in step with the annoyances switch.
fn sync_app_banner_filters(shared: &SharedRef) {
    let (current, on) = {
        let s = &shared.borrow().settings;
        (get(s, &["contentBlockers", "customFilters"]).and_then(Value::as_str).unwrap_or("").to_owned(), toggle_value(s, Tog::Annoyances))
    };
    let wanted = with_app_banner_filters(&current, on);
    if wanted.trim_end() != current.trim_end() {
        change(shared, json!({ "contentBlockers": { "customFilters": wanted } }));
    }
}

fn blocker_enabled(s: &Value) -> bool {
    get(s, &["contentBlockers", "enabled"]).and_then(Value::as_bool).unwrap_or(false)
}

/// The blocker is on but blocks nothing (Ladybird's defaults): turn its lists on and fetch them. Once, at start.
pub fn repair_blocker(shared: &SharedRef) {
    let needed = {
        let s = &shared.borrow().settings;
        blocker_enabled(s) && !toggle_value(s, Tog::Blocker)
    };
    if needed {
        change(shared, toggle_change(Tog::Blocker, true));
    }
    sync_app_banner_filters(shared);
    // Lists turned on but never fetched (a download cut short, a list enabled elsewhere): fetch them. Lists already
    // downloaded are skipped, and kept up to date by the engine.
    ffi::download_content_blocker_lists();
}

fn zoom_label(z: f64) -> String {
    format!("{}%", (z * 100.0).round())
}

/// The choices of a picker (labels) and which one is set.
fn options(s: &Value, p: Pick) -> (Vec<String>, Option<usize>) {
    let str_at = |path: &[&str]| get(s, path).and_then(Value::as_str).map(str::to_owned);
    match p {
        Pick::Engine => {
            let current = engine(s);
            (ENGINES.iter().map(|e| e.to_string()).collect(), ENGINES.iter().position(|e| *e == current))
        }
        Pick::Colors => {
            let current = str_at(&["appearance", "websiteColorScheme"]).unwrap_or_else(|| "system".into());
            (COLORS.iter().map(|(_, l)| l.to_string()).collect(), COLORS.iter().position(|(k, _)| *k == current))
        }
        Pick::Zoom => {
            let current = get(s, &["content", "defaultZoomLevelFactor"]).and_then(Value::as_f64).unwrap_or(1.0);
            (ZOOMS.iter().map(|z| zoom_label(*z)).collect(), ZOOMS.iter().position(|z| (z - current).abs() < 0.005))
        }
        Pick::Autoplay => {
            let current = str_at(&["autoplay", "policy"]).unwrap_or_else(|| "block-audio".into());
            (AUTOPLAY.iter().map(|(_, l)| l.to_string()).collect(), AUTOPLAY.iter().position(|(k, _)| *k == current))
        }
        Pick::Permission(name) => {
            let current = str_at(&[name, "policy"]).unwrap_or_else(|| "ask".into());
            (PERMISSION.iter().map(|(_, l)| l.to_string()).collect(), PERMISSION.iter().position(|(k, _)| *k == current))
        }
    }
}

/// What a picker box shows.
fn value_label(s: &Value, p: Pick) -> String {
    let (labels, i) = options(s, p);
    match (p, i) {
        (_, Some(i)) => labels[i].clone(),
        (Pick::Zoom, None) => zoom_label(get(s, &["content", "defaultZoomLevelFactor"]).and_then(Value::as_f64).unwrap_or(1.0)),
        (Pick::Engine, None) => engine(s),
        _ => String::new(),
    }
}

fn pick_change(p: Pick, i: usize) -> Value {
    match p {
        Pick::Engine => json!({ "searchEngine": { "engine": ENGINES[i] } }),
        Pick::Colors => json!({ "appearance": { "websiteColorScheme": COLORS[i].0 } }),
        Pick::Zoom => json!({ "content": { "defaultZoomLevelFactor": ZOOMS[i] } }),
        Pick::Autoplay => json!({ "autoplay": { "policy": AUTOPLAY[i].0 } }),
        Pick::Permission(name) => json!({ name: { "policy": PERMISSION[i].0 } }),
    }
}

fn pick_title(p: Pick) -> &'static str {
    match p {
        Pick::Engine => "search engine",
        Pick::Colors => "website colours",
        Pick::Zoom => "page zoom",
        Pick::Autoplay => "autoplay",
        Pick::Permission("geolocation") => "location",
        Pick::Permission("microphone") => "microphone",
        Pick::Permission(_) => "notifications",
    }
}

// ---------------------------------------------------------------------------
// Layout: every section fits the screen (content from y = 100 to ~560 dp).

const TOP: f32 = layout::CONTENT_TOP;
const ROW_H: f32 = 64.0;

#[derive(Debug, Clone, Copy)]
enum Item {
    /// A small SUBTLE label over a picker box.
    Label(f32, &'static str),
    Picker(f32, Pick),
    Toggle(f32, &'static str, Tog),
    Note(f32, &'static str),
    /// The clear-browsing-data button.
    Clear(f32),
    Heading(f32, &'static str),
    Text(f32, &'static str),
}

const SECTIONS: [&str; 5] = ["search", "appearance", "privacy", "permissions", "about"];

fn items(section: usize) -> &'static [Item] {
    use Item::*;
    match section {
        0 => &[
            Label(112.0, "Search engine"),
            Picker(126.0, Pick::Engine),
            Note(186.0, "What you type in the address bar that is not an address is searched for here."),
        ],
        1 => &[
            Label(112.0, "Website colours"),
            Picker(126.0, Pick::Colors),
            Note(186.0, "Sites with a light and a dark design show the one you pick."),
            Toggle(244.0, "Force dark mode", Tog::ForceDark),
            Note(316.0, "Darkens pages that have no dark design of their own."),
            Label(374.0, "Page zoom"),
            Picker(388.0, Pick::Zoom),
        ],
        2 => &[
            Toggle(100.0, "Block ads and trackers", Tog::Blocker),
            Toggle(172.0, "Block pop-ups and app banners", Tog::Annoyances),
            Toggle(244.0, "Global Privacy Control", Tog::Gpc),
            Note(312.0, "Asks the sites you visit not to sell or share your data."),
            Label(368.0, "Autoplay"),
            Picker(382.0, Pick::Autoplay),
            Clear(452.0),
            Note(506.0, "Deletes your history, cookies and site data, and cached files."),
        ],
        3 => &[
            Label(112.0, "Location"),
            Picker(126.0, Pick::Permission("geolocation")),
            Label(190.0, "Microphone"),
            Picker(204.0, Pick::Permission("microphone")),
            Label(268.0, "Notifications"),
            Picker(282.0, Pick::Permission("notifications")),
            Note(346.0, "Sites can't be asked yet: the browser doesn't show permission requests, so a site that asks gets no answer."),
        ],
        _ => &[
            Heading(112.0, "Browser"),
            Text(150.0, "A Metro web browser for kite, on the Ladybird engine."),
            Heading(214.0, "Ladybird"),
            Text(252.0, "An independent web engine, from the ladybird-mobile fork."),
            Text(316.0, "Settings are kept by the engine, in ~/.config/Ladybird."),
        ],
    }
}

fn content_w(w: f32) -> f32 {
    w - 2.0 * space::PAGE
}

fn picker_rect(y: f32, w: f32) -> Rect {
    Rect::new(space::PAGE, y, content_w(w), size::BUTTON_HEIGHT)
}

fn toggle_rect(y: f32, w: f32) -> Rect {
    Rect::new(space::PAGE, y, content_w(w), ROW_H)
}

fn clear_rect(y: f32, w: f32) -> Rect {
    Rect::new(space::PAGE, y, content_w(w), size::BUTTON_HEIGHT)
}

/// A closed list picker: a bordered box with the value (accent while pressed), as in kite's Settings app.
fn picker_box(c: &mut Canvas, r: Rect, value: &str, pressed: bool) {
    if pressed {
        c.fill_rect(r, theme::accent());
    }
    controls::outline(c, r, space::BORDER, if pressed { theme::accent() } else { color::FOREGROUND });
    let fg = if pressed { theme::on_accent() } else { color::FOREGROUND };
    c.text_styled(value, r.x + 12.0, r.y + r.h / 2.0, typo::MEDIUM.with(fg).max_width(r.w - 24.0));
}

/// What a touch is on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    Picker(Pick),
    Toggle(Tog),
    Clear,
}

fn target_at(section: usize, x: f32, y: f32, w: f32) -> Option<(Target, Rect)> {
    for item in items(section) {
        match *item {
            Item::Picker(iy, p) if picker_rect(iy, w).contains(x, y) => return Some((Target::Picker(p), picker_rect(iy, w))),
            Item::Toggle(iy, _, t) if Rect::new(0.0, iy - 4.0, w, ROW_H + 8.0).contains(x, y) => return Some((Target::Toggle(t), toggle_rect(iy, w))),
            Item::Clear(iy) if clear_rect(iy, w).contains(x, y) => return Some((Target::Clear, clear_rect(iy, w))),
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------------------
// The page

pub struct SettingsPage {
    shared: SharedRef,
    pivot: Pivot,
    layers: Vec<LayerId>,
    switches: Vec<(Tog, Switch)>,
    pressed: Option<(usize, Target, Rect)>,
    msg: Option<MessageBox>,
}

impl SettingsPage {
    pub fn new(shared: SharedRef) -> Self {
        let switches = {
            let s = &shared.borrow().settings;
            [Tog::ForceDark, Tog::Blocker, Tog::Annoyances, Tog::Gpc].into_iter().map(|t| (t, Switch::new(toggle_value(s, t)))).collect()
        };
        SettingsPage { shared, pivot: Pivot::new("browser", &SECTIONS), layers: Vec::new(), switches, pressed: None, msg: None }
    }

    fn switch_mut(&mut self, t: Tog) -> &mut Switch {
        &mut self.switches.iter_mut().find(|(k, _)| *k == t).expect("switch").1
    }

    fn invalidate(&self, cx: &mut Cx, section: usize, r: Rect) {
        if let Some(l) = self.layers.get(section) {
            cx.invalidate(*l, Some(r.offset(0.0, -TOP)));
        }
    }

    fn redraw_sections(&self, cx: &mut Cx) {
        for l in &self.layers {
            cx.invalidate(*l, None);
        }
    }

    /// The settings changed under us (the Hub's JSON, or a picker): show them.
    fn reload(&mut self, cx: &mut Cx) {
        let values: Vec<(Tog, bool)> = {
            let s = &self.shared.borrow().settings;
            self.switches.iter().map(|(t, _)| (*t, toggle_value(s, *t))).collect()
        };
        for (t, on) in values {
            let sw = self.switch_mut(t);
            if sw.on != on {
                sw.set(on);
            }
        }
        self.redraw_sections(cx);
    }

    fn paint_section(&self, section: usize, c: &mut Canvas, cx: &Cx) {
        let w = cx.width;
        let s = &self.shared.borrow().settings;
        for item in items(section) {
            match *item {
                Item::Label(y, text) => {
                    c.text_styled(text, space::PAGE, y, typo::NORMAL.with(color::SUBTLE));
                }
                Item::Picker(y, p) => {
                    let pressed = matches!(self.pressed, Some((sec, Target::Picker(q), _)) if sec == section && q == p);
                    picker_box(c, picker_rect(y, w), &value_label(s, p), pressed);
                }
                Item::Toggle(y, label, t) => {
                    let Some(sw) = self.switches.iter().find(|(k, _)| *k == t).map(|(_, sw)| *sw) else { continue };
                    controls::toggle_row(c, toggle_rect(y, w), label, sw.on, sw.t(cx.now), true);
                }
                Item::Note(y, text) => {
                    c.text_wrapped(text, space::PAGE, y, content_w(w), 4, typo::NORMAL.with(color::SUBTLE));
                }
                Item::Clear(y) => {
                    let pressed = matches!(self.pressed, Some((sec, Target::Clear, _)) if sec == section);
                    controls::button(c, clear_rect(y, w), "clear browsing data", pressed, true);
                }
                Item::Heading(y, text) => {
                    c.text_styled(text, space::PAGE, y, typo::LARGE.with(color::FOREGROUND));
                }
                Item::Text(y, text) => {
                    c.text_wrapped(text, space::PAGE, y, content_w(w), 3, typo::NORMAL.with(color::SUBTLE));
                }
            }
        }
    }

    fn set_pressed(&mut self, pressed: Option<(usize, Target, Rect)>, cx: &mut Cx) {
        if pressed.map(|p| (p.0, p.1)) == self.pressed.map(|p| (p.0, p.1)) {
            return;
        }
        for (sec, _, r) in [self.pressed, pressed].into_iter().flatten() {
            self.invalidate(cx, sec, r);
        }
        self.pressed = pressed;
    }

    fn activate(&mut self, section: usize, target: Target, rect: Rect, cx: &mut Cx) {
        match target {
            Target::Toggle(t) => {
                let now = cx.now;
                let on = self.switch_mut(t).toggle(now);
                change(&self.shared, toggle_change(t, on));
                if matches!(t, Tog::Blocker | Tog::Annoyances) && on {
                    ffi::download_content_blocker_lists();
                }
                if t == Tog::Annoyances {
                    sync_app_banner_filters(&self.shared);
                }
                // The two depend on each other: show both as they now are.
                self.reload(cx);
                self.invalidate(cx, section, rect);
            }
            Target::Picker(p) => {
                let (labels, current) = options(&self.shared.borrow().settings, p);
                let shared = self.shared.clone();
                cx.push(Box::new(Picker::new(pick_title(p), labels, current, Box::new(move |i| change(&shared, pick_change(p, i))))));
            }
            Target::Clear => {
                let mut m = MessageBox::new(
                    "clear browsing data",
                    "Your history, cookies and site data, and cached files will be deleted.",
                    &["clear", "cancel"],
                );
                m.attach(cx);
                self.msg = Some(m);
            }
        }
    }
}

impl Page for SettingsPage {
    fn init(&mut self, cx: &mut Cx) {
        self.pivot.attach(cx);
        let r = Rect::new(0.0, TOP, cx.width, cx.height - TOP);
        self.layers = (0..SECTIONS.len()).map(|i| cx.layer_in(self.pivot.section(i), "section", r, 0, Fill::Painted(Some(color::BACKGROUND)))).collect();
        if let Some(m) = self.msg.as_mut() {
            m.attach(cx);
        }
    }

    fn paint(&mut self, layer: LayerId, c: &mut Canvas, _area: Rect, cx: &mut Cx) {
        if self.pivot.paint(layer, c) {
            return;
        }
        if let Some(m) = &self.msg {
            if m.paint(layer, c, cx.width) {
                return;
            }
        }
        if let Some(i) = self.layers.iter().position(|l| *l == layer) {
            c.translated(0.0, -TOP, |c| self.paint_section(i, c, cx));
        }
    }

    fn frame(&mut self, cx: &mut Cx) {
        self.pivot.frame(cx);
        if let Some(m) = self.msg.as_mut() {
            m.frame(cx);
        }
        let w = cx.width;
        let now = cx.now;
        let mut stepped = Vec::new();
        for (t, sw) in self.switches.iter_mut() {
            if sw.step(now) {
                stepped.push(*t);
            }
        }
        for t in stepped {
            for (sec, _) in SECTIONS.iter().enumerate() {
                for item in items(sec) {
                    if let Item::Toggle(y, _, k) = *item {
                        if k == t {
                            self.invalidate(cx, sec, controls::toggle_row_switch(toggle_rect(y, w)));
                        }
                    }
                }
            }
        }
    }

    fn animating(&self, now: std::time::Instant) -> bool {
        self.pivot.animating(now) || self.switches.iter().any(|(_, s)| s.animating(now)) || self.msg.as_ref().is_some_and(|m| m.animating(now))
    }

    fn touch(&mut self, t: &Touch, cx: &mut Cx) {
        if let Some(m) = self.msg.as_mut() {
            if let Some(button) = m.touch(t, cx) {
                if button == 0 {
                    ffi::clear_browsing_data(true, true, true, false);
                    // The browser's own history too (the engine keeps cookies, site data and caches).
                    self.shared.borrow_mut().history.clear();
                }
                if let Some(mut m) = self.msg.take() {
                    m.close(cx);
                }
            }
            return;
        }
        let sel = self.pivot.selected();
        // Horizontal drags and header taps move between sections.
        if self.pivot.touch(t, cx) {
            self.set_pressed(None, cx);
            return;
        }
        if t.start_y < TOP {
            return;
        }
        let hit = target_at(sel, t.x, t.y, cx.width);
        let start_hit = target_at(sel, t.start_x, t.start_y, cx.width);
        match t.phase {
            Phase::Down | Phase::Move => {
                let pressed = (t.is_press() && hit.map(|h| h.0) == start_hit.map(|h| h.0)).then_some(hit).flatten().filter(|(target, _)| !matches!(target, Target::Toggle(_)));
                self.set_pressed(pressed.map(|(target, r)| (sel, target, r)), cx);
            }
            Phase::Up => {
                self.set_pressed(None, cx);
                if let (true, Some((target, r))) = (t.is_tap(), hit) {
                    self.activate(sel, target, r, cx);
                }
            }
            Phase::Cancel => self.set_pressed(None, cx),
        }
    }

    fn back(&mut self, cx: &mut Cx) -> bool {
        if let Some(mut m) = self.msg.take() {
            m.close(cx);
            return true;
        }
        false
    }

    /// Back from a picker: show what it changed.
    fn shown(&mut self, cx: &mut Cx) {
        self.set_pressed(None, cx);
        self.reload(cx);
    }

    /// Bridge events while the settings are on top: settings are ours, the rest wait for the browser.
    fn wake(&mut self, cx: &mut Cx) {
        // A link from elsewhere (search, another app): back to the page, which opens it.
        if let Some(url) = crate::instance::take_requests().pop() {
            self.shared.borrow_mut().open_url = Some(url);
            cx.pop();
        }
        let mut changed = false;
        while let Some(event) = ffi::next_event() {
            let is_settings = matches!(event, Event::Settings { .. });
            match apply_library_event(&self.shared, event) {
                None => changed |= is_settings,
                Some(other) => self.shared.borrow_mut().pending.push_back(other),
            }
        }
        if changed {
            self.reload(cx);
        }
    }
}

// ---------------------------------------------------------------------------
// A full-screen choice (pushed; ends with a pick or back), as in kite's Settings app.

pub struct Picker {
    title: String,
    options: Vec<String>,
    selected: Option<usize>,
    pressed: Option<usize>,
    on_pick: Box<dyn Fn(usize)>,
}

const PICK_TOP: f32 = 64.0;
const PICK_PITCH: f32 = 52.0;

impl Picker {
    fn new(title: &str, options: Vec<String>, selected: Option<usize>, on_pick: Box<dyn Fn(usize)>) -> Self {
        Picker { title: title.to_owned(), options, selected, pressed: None, on_pick }
    }

    fn row(i: usize, w: f32) -> Rect {
        Rect::new(0.0, PICK_TOP + i as f32 * PICK_PITCH, w, PICK_PITCH)
    }
}

impl Page for Picker {
    fn paint(&mut self, _layer: LayerId, c: &mut Canvas, _area: Rect, cx: &mut Cx) {
        controls::app_title(c, space::PAGE, layout::APP_TITLE_Y, &self.title);
        for (i, o) in self.options.iter().enumerate() {
            let r = Self::row(i, cx.width);
            if self.pressed == Some(i) {
                c.fill_rect(r, color::STATE_PRESSED);
            }
            let col = if self.selected == Some(i) { theme::accent() } else { color::FOREGROUND };
            c.text_styled(o, space::PAGE, r.y + PICK_PITCH / 2.0, typo::LARGE.with(col));
        }
    }

    fn touch(&mut self, t: &Touch, cx: &mut Cx) {
        let row = ((t.y - PICK_TOP) / PICK_PITCH).floor();
        let hit = (row >= 0.0 && (row as usize) < self.options.len()).then_some(row as usize);
        let pressed = if t.is_press() { hit } else { None };
        if pressed != self.pressed {
            for i in [self.pressed, pressed].into_iter().flatten() {
                cx.redraw_rect(Self::row(i, cx.width));
            }
            self.pressed = pressed;
        }
        if let (true, Some(i)) = (t.is_tap(), hit) {
            self.selected = Some(i);
            (self.on_pick)(i);
            cx.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_like_the_hub() {
        let mut s = json!({ "content": { "enableForceDark": false, "zoomPerHost": { "a": 1.5 } }, "autoplay": { "policy": "block-audio", "siteFilters": [] } });
        merge(&mut s, &toggle_change(Tog::ForceDark, true));
        merge(&mut s, &pick_change(Pick::Autoplay, 0));
        assert_eq!(s["content"]["enableForceDark"], json!(true));
        assert_eq!(s["content"]["zoomPerHost"]["a"], json!(1.5));
        assert_eq!(s["autoplay"], json!({ "policy": "allow-audio-and-video", "siteFilters": [] }));
    }

    #[test]
    fn app_banner_filters_come_and_go_beside_the_users() {
        let mine = "example.com##.ad\n";
        let with = with_app_banner_filters(mine, true);
        assert!(with.starts_with(mine) && with.contains("speedtest.net##"));
        assert_eq!(with_app_banner_filters(&with, true), with, "not added twice");
        assert_eq!(with_app_banner_filters(&with, false), mine);
    }

    #[test]
    fn blocker_needs_lists() {
        let mut s = json!({ "contentBlockers": { "enabled": true, "builtInLists": { "easyList": false, "easyPrivacy": false } } });
        assert!(!toggle_value(&s, Tog::Blocker));
        merge(&mut s, &toggle_change(Tog::Blocker, true));
        assert!(toggle_value(&s, Tog::Blocker));
        assert_eq!(s["backgroundNetworking"]["features"]["contentBlockerSubscriptionUpdates"], json!(true));
        merge(&mut s, &toggle_change(Tog::Blocker, false));
        assert!(!toggle_value(&s, Tog::Blocker));
        assert_eq!(s["contentBlockers"]["builtInLists"]["easyList"], json!(true));
    }

    #[test]
    fn values_and_options() {
        let s = json!({ "searchEngine": { "engine": "Kagi" }, "content": { "defaultZoomLevelFactor": 1.1 }, "geolocation": { "policy": "block" } });
        assert_eq!(value_label(&s, Pick::Engine), "Kagi");
        assert_eq!(value_label(&s, Pick::Zoom), "110%");
        assert_eq!(value_label(&s, Pick::Permission("geolocation")), "block");
        assert_eq!(value_label(&s, Pick::Permission("microphone")), "ask");
        assert_eq!(value_label(&json!({}), Pick::Engine), "DuckDuckGo");
        assert_eq!(pick_change(Pick::Permission("notifications"), 1), json!({ "notifications": { "policy": "block" } }));
    }

    /// Every section, and a picker, rendered (`BROWSER_SNAPSHOT_DIR` saves them).
    #[test]
    fn snapshots() {
        let shared = SharedRef::default();
        shared.borrow_mut().settings = json!({ "searchEngine": { "engine": "DuckDuckGo" }, "contentBlockers": { "enabled": true } });
        let mut h = metro_ui::Harness::new(Box::new(SettingsPage::new(shared)));
        let dir = std::env::var("BROWSER_SNAPSHOT_DIR").ok();
        h.frame();
        for (i, name) in SECTIONS.iter().enumerate() {
            if let Some(d) = &dir {
                h.save(&format!("{d}/settings-{i}-{name}.png"));
            }
            h.drag(300.0, 400.0, 40.0, 400.0, 200);
            h.advance(400);
        }
        // Back on "search": open the engine picker.
        h.tap(180.0, 126.0 + 20.0);
        h.advance(400);
        if let Some(d) = &dir {
            h.save(&format!("{d}/settings-picker.png"));
        }
    }

    /// Nothing in a section reaches the bottom of the screen (720 dp window): no scrolling.
    #[test]
    fn sections_fit_the_screen() {
        for (i, _) in SECTIONS.iter().enumerate() {
            let bottom = items(i)
                .iter()
                .map(|it| match *it {
                    Item::Picker(y, _) | Item::Clear(y) => y + size::BUTTON_HEIGHT,
                    Item::Toggle(y, _, _) => y + ROW_H,
                    Item::Note(y, _) | Item::Text(y, _) => y + 3.0 * typo::NORMAL.line_height,
                    Item::Label(y, _) | Item::Heading(y, _) => y + 20.0,
                })
                .fold(0.0, f32::max);
            assert!(bottom < 700.0, "section {i} ends at {bottom}");
        }
    }
}
