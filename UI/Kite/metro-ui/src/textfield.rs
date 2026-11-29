//! The text box with phone-style editing.
//!
//! - Tap: focus and put the cursor where tapped. Drag the cursor to move it.
//! - Hold on a word, or double-tap it: select it. Two accent handles under
//!   the ends drag the selection; holding and dragging extends it.
//! - Edit bar (a CHROME_HIGH band of lowercase words above the field): "cut",
//!   "copy", "paste", "select all" on a selection; "paste" and
//!   "select all" after a hold or a tap on the cursor with nothing selected.
//!   Passwords cannot be cut or copied.
//! - Typing replaces the selection, backspace deletes it. The keyboard sees
//!   the text, the cursor and the selection (text-input surrounding text).
//!
//! The field is painted by the page into its own layer (`paint`); the
//! handles and the edit bar are small layers of their own, painted once and
//! moved. The page forwards `touch`, `wake` (hold timer) and
//! `paint_overlay`; `touch` returns `true` when the field needs repainting.

use std::time::{Duration, Instant};

use crate::{
    controls,
    scene::{Fill, LayerId},
    stack::{keys, Cx, Key, Phase, Purpose, TextEvent, TextState, Touch},
    text,
    theme::{self, color, space, typo},
    Canvas, Rect,
};

/// Hold this long on a word to select it.
pub const HOLD: Duration = Duration::from_millis(450);
const DOUBLE_TAP: Duration = Duration::from_millis(320);
/// Text inset inside the box.
const PAD: f32 = 10.0;
/// Handles: layer size and where the circle sits.
const HANDLE_W: f32 = 30.0;
const HANDLE_H: f32 = 26.0;
const HANDLE_R: f32 = 7.0;
/// Edit bar height and item padding.
const BAR_H: f32 = 44.0;
const BAR_PAD: f32 = 14.0;
/// A finger within this of the cursor drags it.
const NEAR: f32 = 22.0;
const SLOPX: f32 = crate::stack::TOUCH_SLOP;

/// What the edit bar offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditAction {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl EditAction {
    pub fn label(self) -> &'static str {
        match self {
            EditAction::Cut => "cut",
            EditAction::Copy => "copy",
            EditAction::Paste => "paste",
            EditAction::SelectAll => "select all",
        }
    }
}

// ---- text helpers (byte offsets) -------------------------------------------------

fn prev_boundary(s: &str, i: usize) -> usize {
    s[..i].char_indices().next_back().map_or(0, |(j, _)| j)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '\'' || c == '_'
}

/// The word around byte offset `i` (empty range between words).
pub fn word_at(s: &str, i: usize) -> (usize, usize) {
    let i = i.min(s.len());
    let start = s[..i].char_indices().rev().take_while(|(_, c)| is_word_char(*c)).last().map_or(i, |(j, _)| j);
    let end = s[i..].char_indices().find(|(_, c)| !is_word_char(*c)).map_or(s.len(), |(j, _)| i + j);
    if start == end {
        // Between words: the word just before, as phones do at a word's end.
        if let Some((j, c)) = s[..i].char_indices().next_back() {
            if is_word_char(c) {
                return word_at(s, j);
            }
        }
    }
    (start, end)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Grab {
    None,
    /// Finger down in the field, not moved yet.
    Press { x: f32, y: f32, at: Instant, near_caret: bool },
    /// Dragging the cursor.
    Caret,
    /// Dragging a selection handle (`end` = the right one).
    Handle { end: bool },
    /// Held on the word `(a, b)` at `x0`; moving the finger extends it by words.
    Extend { x0: f32, a: usize, b: usize },
    /// Finger on the edit bar (item under it).
    Bar(Option<usize>),
}

#[derive(Debug, Clone, Default)]
pub struct TextField {
    pub text: String,
    pub placeholder: String,
    pub purpose: Purpose,
    pub focused: bool,
    /// Cursor and the selection's other end (byte offsets into `text`).
    pub cursor: usize,
    pub anchor: usize,
    /// Characters scrolled off the left edge.
    start: usize,
    grab: Option<Grab>,
    last_tap: Option<(Instant, f32, f32)>,
    menu: bool,
    handles: Option<[LayerId; 2]>,
    bar: Option<(LayerId, Vec<EditAction>)>,
    bar_pressed: Option<usize>,
    bar_rect_cached: Option<Rect>,
    /// Window rect of the field when last used (to place overlays).
    rect: Rect,
}

impl TextField {
    pub fn new(placeholder: &str, purpose: Purpose) -> Self {
        TextField { placeholder: placeholder.to_owned(), purpose, ..Default::default() }
    }

    fn password(&self) -> bool {
        self.purpose == Purpose::Password
    }

    // ---- selection model ----------------------------------------------------------

    /// Keep offsets valid after the app changed `text` directly.
    fn fix(&mut self) {
        let fix = |s: &str, mut i: usize| {
            i = i.min(s.len());
            while !s.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        self.cursor = fix(&self.text, self.cursor);
        self.anchor = fix(&self.text, self.anchor);
    }

    /// The selection as an ordered byte range (empty = just a cursor).
    pub fn selection(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    pub fn has_selection(&self) -> bool {
        self.cursor != self.anchor
    }

    pub fn selected_text(&self) -> &str {
        let (a, b) = self.selection();
        &self.text[a..b]
    }

    pub fn set_cursor(&mut self, i: usize) {
        self.cursor = i;
        self.anchor = i;
        self.fix();
    }

    pub fn select(&mut self, anchor: usize, cursor: usize) {
        self.anchor = anchor;
        self.cursor = cursor;
        self.fix();
    }

    pub fn select_all(&mut self) {
        self.select(0, self.text.len());
    }

    /// Select the word at byte offset `i`; `false` if there is none.
    pub fn select_word(&mut self, i: usize) -> bool {
        let (a, b) = word_at(&self.text, i);
        if a == b {
            return false;
        }
        self.select(a, b);
        true
    }

    /// Replace the selection with `s` (typing, paste).
    pub fn insert(&mut self, s: &str) {
        self.fix();
        let (a, b) = self.selection();
        self.text.replace_range(a..b, s);
        self.set_cursor(a + s.len());
    }

    /// Backspace: the selection, or the character before the cursor.
    pub fn backspace(&mut self) -> bool {
        self.fix();
        let (a, b) = self.selection();
        if a != b {
            self.text.replace_range(a..b, "");
            self.set_cursor(a);
            return true;
        }
        if a == 0 {
            return false;
        }
        let p = prev_boundary(&self.text, a);
        self.text.replace_range(p..a, "");
        self.set_cursor(p);
        true
    }

    /// Text-input `delete_surrounding_text(n, 0)`: `n` bytes before the
    /// selection, and the selection.
    pub fn delete_before(&mut self, n: usize) {
        self.fix();
        let (a, b) = self.selection();
        let mut p = a.saturating_sub(n);
        while !self.text.is_char_boundary(p) {
            p -= 1;
        }
        self.text.replace_range(p..b, "");
        self.set_cursor(p);
    }

    // ---- layout -----------------------------------------------------------------------

    /// What is drawn (bullets for passwords).
    fn shown(&self) -> String {
        if self.password() {
            "•".repeat(self.text.chars().count())
        } else {
            self.text.clone()
        }
    }

    /// Byte offset in `shown` of byte offset `i` in `text`.
    fn shown_index(&self, shown: &str, i: usize) -> usize {
        if !self.password() {
            return i;
        }
        let n = self.text[..i.min(self.text.len())].chars().count();
        shown.char_indices().nth(n).map_or(shown.len(), |(j, _)| j)
    }

    fn text_index(&self, shown: &str, j: usize) -> usize {
        if !self.password() {
            return j;
        }
        let n = shown[..j].chars().count();
        self.text.char_indices().nth(n).map_or(self.text.len(), |(i, _)| i)
    }

    fn width(s: &str) -> f32 {
        text::width(s, typo::MEDIUM.size, typo::MEDIUM.weight)
    }

    /// x (relative to the text origin `rect.x + PAD`) of byte offset `i` of `text`.
    fn x_of(&self, i: usize) -> f32 {
        let shown = self.shown();
        let (s, j) = (self.shown_index(&shown, self.start.min(self.text.len())), self.shown_index(&shown, i));
        if j >= s {
            Self::width(&shown[s..j])
        } else {
            -Self::width(&shown[j..s])
        }
    }

    /// The offset nearest to window x `wx`.
    pub fn index_at(&self, wx: f32) -> usize {
        let shown = self.shown();
        let s = self.shown_index(&shown, self.start.min(self.text.len()));
        let x = wx - (self.rect.x + PAD);
        let mut best = (s, f32::MAX);
        let mut prev_w = 0.0;
        let mut ends: Vec<usize> = shown[s..].char_indices().map(|(k, _)| s + k).skip(1).collect();
        ends.push(shown.len());
        if (x - 0.0).abs() < best.1 {
            best = (s, x.abs());
        }
        for e in ends {
            let w = Self::width(&shown[s..e]);
            let d = (x - w).abs();
            if d < best.1 {
                best = (e, d);
            }
            if w > x && prev_w > x {
                break;
            }
            prev_w = w;
        }
        // Left of the visible start: scroll back.
        if x < 0.0 && s > 0 {
            best.0 = prev_boundary(&shown, s);
        }
        self.text_index(&shown, best.0)
    }

    /// Scroll so the cursor is inside the box.
    fn ensure_visible(&mut self) {
        let max = self.rect.w - 2.0 * PAD;
        if max <= 0.0 {
            return;
        }
        self.start = self.start.min(self.text.len());
        while !self.text.is_char_boundary(self.start) {
            self.start -= 1;
        }
        if self.cursor < self.start {
            self.start = self.cursor;
        }
        while self.x_of(self.cursor) > max - 2.0 && self.start < self.cursor {
            let next = self.text[self.start..].chars().next().map_or(0, char::len_utf8);
            self.start += next;
        }
        // Unscroll when everything fits again.
        if self.start > 0 && Self::width(&self.shown()) <= max - 2.0 {
            self.start = 0;
        }
    }

    // ---- focus and keyboard ----------------------------------------------------------

    fn state(&self, rect: Rect) -> TextState {
        TextState { text: self.text.clone(), cursor: self.cursor, purpose: self.purpose, rect }
    }

    fn send(&self, cx: &mut Cx) {
        cx.keyboard_selection(self.state(self.rect), self.anchor);
    }

    /// Focus it and show the keyboard (`rect` in window coordinates). A
    /// field that was not focused gets the cursor at the end.
    pub fn focus(&mut self, rect: Rect, cx: &mut Cx) {
        self.rect = rect;
        if !self.focused {
            self.focused = true;
            self.set_cursor(self.text.len());
        }
        self.fix();
        self.ensure_visible();
        self.send(cx);
    }

    /// Returns `true` if it was focused.
    pub fn blur(&mut self, cx: &mut Cx) -> bool {
        self.grab = None;
        self.menu = false;
        self.free_overlays(cx);
        if self.focused {
            self.focused = false;
            self.start = 0;
            self.set_cursor(self.text.len());
            cx.keyboard(None);
            return true;
        }
        false
    }

    /// Apply a keyboard edit. `Some(true)` = Enter, `Some(false)` = changed.
    pub fn apply(&mut self, e: &TextEvent, rect: Rect, cx: &mut Cx) -> Option<bool> {
        if !self.focused {
            return None;
        }
        self.rect = rect;
        match e {
            TextEvent::Insert(s) => self.insert(s),
            TextEvent::DeleteBefore(n) => self.delete_before(*n),
            TextEvent::Backspace => {
                if !self.backspace() {
                    return None;
                }
            }
            TextEvent::Enter => return Some(true),
        }
        self.menu = false;
        self.changed(cx);
        Some(false)
    }

    /// A hardware key for the focused field: the caret keys (Shift selects), Home/End, Delete and Ctrl+A/C/X/V.
    /// Typing, Backspace and Enter come as [`TextEvent`]s. Returns `true` if the key was the field's.
    pub fn key(&mut self, k: &Key, rect: Rect, cx: &mut Cx) -> bool {
        if !self.focused || !k.pressed {
            return false;
        }
        self.rect = rect;
        self.fix();
        let m = k.mods;
        let to = |f: &mut Self, i: usize| {
            if m.shift {
                f.cursor = i;
            } else {
                f.set_cursor(i);
            }
        };
        match k.code {
            keys::LEFT => {
                let i = if !m.shift && self.has_selection() { self.selection().0 } else { prev_boundary(&self.text, self.cursor) };
                to(self, i);
            }
            keys::RIGHT => {
                let i = if !m.shift && self.has_selection() {
                    self.selection().1
                } else {
                    self.text[self.cursor..].chars().next().map_or(self.cursor, |c| self.cursor + c.len_utf8())
                };
                to(self, i);
            }
            keys::HOME => to(self, 0),
            keys::END => to(self, self.text.len()),
            keys::DELETE => {
                let (a, b) = self.selection();
                let b = if a == b { self.text[a..].chars().next().map_or(a, |c| a + c.len_utf8()) } else { b };
                self.text.replace_range(a..b, "");
                self.set_cursor(a);
            }
            _ if m.ctrl && !m.alt => match k.ch.map(|c| c.to_ascii_lowercase()) {
                Some('a') => self.select_all(),
                Some('c') if self.has_selection() && !self.password() => cx.set_clipboard(self.selected_text().to_string()),
                Some('x') if self.has_selection() && !self.password() => {
                    cx.set_clipboard(self.selected_text().to_string());
                    let (a, b) = self.selection();
                    self.text.replace_range(a..b, "");
                    self.set_cursor(a);
                }
                Some('v') => cx.paste(),
                Some('c' | 'x') => {}
                _ => return false,
            },
            _ => return false,
        }
        self.menu = false;
        self.changed(cx);
        true
    }

    /// After any change: scroll, overlays, keyboard.
    fn changed(&mut self, cx: &mut Cx) {
        self.ensure_visible();
        self.sync_overlays(cx);
        if self.focused {
            self.send(cx);
        }
    }

    // ---- touch ---------------------------------------------------------------------------

    fn caret_x(&self) -> f32 {
        self.rect.x + PAD + self.x_of(self.cursor)
    }

    /// Window position of a handle's circle centre.
    fn handle_point(&self, end: bool) -> (f32, f32) {
        let (a, b) = self.selection();
        let x = self.rect.x + PAD + self.x_of(if end { b } else { a });
        (x, self.rect.bottom() + HANDLE_H / 2.0 + 2.0)
    }

    fn handle_at(&self, x: f32, y: f32) -> Option<bool> {
        if !self.focused || !self.has_selection() {
            return None;
        }
        let d = |end: bool| {
            let (hx, hy) = self.handle_point(end);
            ((hx - x).powi(2) + (hy - y).powi(2)).sqrt()
        };
        let (ds, de) = (d(false), d(true));
        let best = if de <= ds { (true, de) } else { (false, ds) };
        (best.1 <= NEAR).then_some(best.0)
    }

    fn actions(&self, cx: &Cx) -> Vec<EditAction> {
        let mut v = Vec::new();
        if self.has_selection() && !self.password() {
            v.extend([EditAction::Cut, EditAction::Copy]);
        }
        if cx.can_paste() {
            v.push(EditAction::Paste);
        }
        if !self.text.is_empty() && self.selection() != (0, self.text.len()) {
            v.push(EditAction::SelectAll);
        }
        v
    }

    fn bar_items(actions: &[EditAction]) -> Vec<f32> {
        actions.iter().map(|a| Self::bar_text_width(a.label()) + 2.0 * BAR_PAD).collect()
    }

    fn bar_text_width(s: &str) -> f32 {
        text::width(s, typo::MEDIUM.size, typo::MEDIUM.weight)
    }

    /// Where the edit bar goes (window coordinates).
    fn bar_rect(&self, actions: &[EditAction], screen_w: f32) -> Rect {
        let w: f32 = Self::bar_items(actions).iter().sum::<f32>().ceil();
        let (a, b) = self.selection();
        let mid = self.rect.x + PAD + (self.x_of(a) + self.x_of(b)) / 2.0;
        let x = (mid - w / 2.0).clamp(8.0, (screen_w - w - 8.0).max(8.0));
        let above = self.rect.y - BAR_H - 6.0;
        let y = if above >= 0.0 { above } else { self.rect.bottom() + HANDLE_H + 6.0 };
        Rect::new(x.round(), y.round(), w, BAR_H)
    }

    fn bar_item_at(&self, x: f32, y: f32) -> Option<usize> {
        let (Some((_, actions)), Some(r)) = (&self.bar, self.bar_rect_cached) else { return None };
        if !self.menu || !r.contains(x, y) {
            return None;
        }
        let mut left = r.x;
        for (i, w) in Self::bar_items(actions).into_iter().enumerate() {
            if x < left + w {
                return Some(i);
            }
            left += w;
        }
        Some(actions.len() - 1)
    }

    /// Feed a touch of the page (window coordinates; `rect` = the field).
    /// Returns `true` if the touch was the field's; the field then needs
    /// repainting. A tap outside does not blur (the page decides).
    pub fn touch(&mut self, t: &Touch, rect: Rect, cx: &mut Cx) -> bool {
        self.rect = rect;
        let (x, y) = (t.x, t.y);
        match t.phase {
            Phase::Down => {
                if let Some(i) = self.bar_item_at(x, y) {
                    self.grab = Some(Grab::Bar(Some(i)));
                    self.press_bar(Some(i), cx);
                    return true;
                }
                if let Some(end) = self.handle_at(x, y) {
                    self.grab = Some(Grab::Handle { end });
                    return true;
                }
                if rect.contains(x, y) {
                    let near_caret = self.focused && !self.has_selection() && (x - self.caret_x()).abs() <= NEAR;
                    self.grab = Some(Grab::Press { x, y, at: t.time, near_caret });
                    cx.wake_after(HOLD);
                    return true;
                }
                self.grab = None;
                if self.menu {
                    self.menu = false;
                    self.sync_overlays(cx);
                }
                false
            }
            Phase::Move => match self.grab {
                Some(Grab::Press { x: x0, y: y0, near_caret, .. }) => {
                    if (x - x0).abs() <= crate::stack::TOUCH_SLOP && (y - y0).abs() <= crate::stack::TOUCH_SLOP {
                        return true;
                    }
                    if near_caret {
                        self.grab = Some(Grab::Caret);
                        self.menu = false;
                        self.set_cursor(self.index_at(x));
                        self.changed(cx);
                        true
                    } else {
                        // A scroll or swipe of the page.
                        self.grab = None;
                        false
                    }
                }
                Some(Grab::Caret) => {
                    let i = self.index_at(x);
                    if i != self.cursor || i != self.anchor {
                        self.set_cursor(i);
                        self.changed(cx);
                    }
                    true
                }
                Some(Grab::Handle { end }) => {
                    let (a, b) = self.selection();
                    let i = self.index_at(x);
                    let (keep, moved) = if end { (a, i.max(next_after(&self.text, a))) } else { (b, i.min(prev_boundary(&self.text, b))) };
                    if moved != keep && (self.anchor, self.cursor) != (keep, moved) {
                        self.menu = false;
                        self.select(keep, moved);
                        self.changed(cx);
                    }
                    true
                }
                Some(Grab::Extend { x0, a, b }) => {
                    // Still the held word until the finger really moves.
                    let i = if (x - x0).abs() <= SLOPX { a } else { self.index_at(x) };
                    let (anchor, cursor) = if i >= b {
                        (a, word_at(&self.text, i).1.max(i))
                    } else if i < a {
                        (b, word_at(&self.text, i).0.min(i))
                    } else {
                        (a, b)
                    };
                    if (anchor, cursor) != (self.anchor, self.cursor) {
                        self.select(anchor, cursor);
                        self.menu = false;
                        self.changed(cx);
                    }
                    true
                }
                Some(Grab::Bar(_)) => {
                    let i = self.bar_item_at(x, y);
                    self.press_bar(i, cx);
                    self.grab = Some(Grab::Bar(i));
                    true
                }
                _ => false,
            },
            Phase::Up => {
                let grab = self.grab.take();
                match grab {
                    Some(Grab::Press { x, at, .. }) => {
                        self.tap(x, y, at, cx);
                        true
                    }
                    Some(Grab::Caret) => true,
                    Some(Grab::Handle { .. }) | Some(Grab::Extend { .. }) => {
                        self.menu = true;
                        self.changed(cx);
                        true
                    }
                    Some(Grab::Bar(i)) => {
                        self.press_bar(None, cx);
                        let actions = self.bar.as_ref().map(|b| b.1.clone()).unwrap_or_default();
                        if let Some(a) = i.filter(|_| self.bar_item_at(x, y) == i).and_then(|i| actions.get(i).copied()) {
                            self.edit(a, cx);
                        }
                        true
                    }
                    _ => false,
                }
            }
            Phase::Cancel => {
                let mine = self.grab.take().is_some_and(|g| g != Grab::None);
                self.press_bar(None, cx);
                mine
            }
        }
    }

    fn tap(&mut self, x: f32, y: f32, at: Instant, cx: &mut Cx) {
        let double = self.last_tap.is_some_and(|(t, lx, ly)| at.saturating_duration_since(t) <= DOUBLE_TAP && (lx - x).abs() < 24.0 && (ly - y).abs() < 24.0);
        self.last_tap = Some((at, x, y));
        if !self.focused {
            self.focus(self.rect, cx);
            let i = self.index_at(x);
            self.set_cursor(i);
            self.menu = false;
        } else if double && !self.password() && self.select_word(self.index_at(x)) {
            self.menu = true;
            self.last_tap = None;
        } else {
            let i = self.index_at(x);
            // A tap on the cursor itself offers paste / select all.
            let on_caret = !self.has_selection() && i == self.cursor && !self.menu;
            self.set_cursor(i);
            self.menu = on_caret && !self.actions(cx).is_empty();
        }
        self.changed(cx);
    }

    /// The hold timer (forward the page's `wake`). Returns `true` if the
    /// field changed.
    pub fn wake(&mut self, cx: &mut Cx) -> bool {
        let Some(Grab::Press { x, at, .. }) = self.grab else { return false };
        if cx.now.saturating_duration_since(at) + Duration::from_millis(10) < HOLD {
            return false;
        }
        if !self.focused {
            self.focus(self.rect, cx);
        }
        let i = self.index_at(x);
        let word = !self.password() && self.select_word(i);
        if !word {
            self.set_cursor(if self.password() { self.text.len() } else { i });
        }
        let (a, b) = self.selection();
        self.grab = Some(if word { Grab::Extend { x0: x, a, b } } else { Grab::Caret });
        self.menu = !self.actions(cx).is_empty();
        self.changed(cx);
        true
    }

    /// Do an edit-bar action.
    pub fn edit(&mut self, action: EditAction, cx: &mut Cx) {
        match action {
            EditAction::Cut => {
                cx.set_clipboard(self.selected_text().to_string());
                let (a, b) = self.selection();
                self.text.replace_range(a..b, "");
                self.set_cursor(a);
                self.menu = false;
            }
            EditAction::Copy => {
                cx.set_clipboard(self.selected_text().to_string());
                let (_, b) = self.selection();
                self.set_cursor(b);
                self.menu = false;
            }
            EditAction::Paste => {
                cx.paste();
                self.menu = false;
            }
            EditAction::SelectAll => {
                self.select_all();
                self.menu = true;
            }
        }
        self.changed(cx);
    }

    /// The edit bar is showing.
    pub fn menu_open(&self) -> bool {
        self.menu && self.bar.is_some()
    }

    // ---- overlays --------------------------------------------------------------------------

    fn free_overlays(&mut self, cx: &mut Cx) {
        if let Some(h) = self.handles.take() {
            for l in h {
                cx.scene().free(l);
            }
        }
        if let Some((l, _)) = self.bar.take() {
            cx.scene().free(l);
        }
        self.bar_rect_cached = None;
    }

    fn press_bar(&mut self, i: Option<usize>, cx: &mut Cx) {
        if self.bar_pressed != i {
            self.bar_pressed = i;
            if let Some((l, _)) = self.bar {
                cx.invalidate(l, None);
            }
        }
    }

    /// Create, move, show or hide the handles and the edit bar.
    fn sync_overlays(&mut self, cx: &mut Cx) {
        let sel = self.focused && self.has_selection();
        if sel && self.handles.is_none() {
            let g = cx.page_group();
            let r = Rect::new(0.0, 0.0, HANDLE_W, HANDLE_H);
            let a = cx.layer_in(g, "text-handle", r, 960, Fill::Painted(None));
            let b = cx.layer_in(g, "text-handle", r, 960, Fill::Painted(None));
            self.handles = Some([a, b]);
        }
        if let Some([a, b]) = self.handles {
            for (l, end) in [(a, false), (b, true)] {
                cx.scene().show(l, sel);
                if sel {
                    let (hx, _) = self.handle_point(end);
                    cx.scene().move_layer(l, (hx - HANDLE_W / 2.0).round(), self.rect.bottom() - 2.0);
                }
            }
        }
        let want = if self.focused && self.menu { self.actions(cx) } else { Vec::new() };
        if want.is_empty() {
            if let Some((l, _)) = self.bar.take() {
                cx.scene().free(l);
            }
            self.bar_rect_cached = None;
            self.menu = false;
            return;
        }
        let r = self.bar_rect(&want, cx.width);
        let same = self.bar.as_ref().is_some_and(|(l, a)| *a == want && cx.scene().layer_rect(*l).w == r.w);
        if !same {
            if let Some((l, _)) = self.bar.take() {
                cx.scene().free(l);
            }
            let g = cx.page_group();
            let l = cx.layer_in(g, "edit-bar", Rect::new(r.x, r.y, r.w, r.h), 961, Fill::Painted(Some(color::CHROME_HIGH)));
            self.bar = Some((l, want));
        }
        if let Some((l, _)) = self.bar {
            cx.scene().move_layer(l, r.x, r.y);
        }
        self.bar_rect_cached = Some(r);
    }

    /// Paint the field (into the page's layer; `rect` layer-local).
    pub fn paint(&self, c: &mut Canvas, rect: Rect) {
        let focused = self.focused;
        c.fill_rect(rect, if focused { color::TEXTBOX_FOCUSED } else { color::TEXTBOX });
        if focused {
            controls::outline(c, rect, space::BORDER, theme::accent());
        }
        let (_, y) = rect.center();
        let x0 = rect.x + PAD;
        let max = rect.w - 2.0 * PAD;
        let shown = self.shown();
        if shown.is_empty() {
            if !focused {
                c.text_styled(&self.placeholder, x0, y, typo::MEDIUM.with(color::DISABLED).max_width(max));
            }
        } else {
            let s = self.shown_index(&shown, self.start.min(self.text.len()));
            let visible = &shown[s..];
            if focused && self.has_selection() {
                let (a, b) = self.selection();
                let (xa, xb) = (self.x_of(a).max(0.0), self.x_of(b).min(max));
                if xb > xa {
                    c.fill_rect(Rect::new(x0 + xa, rect.y + 7.0, xb - xa, rect.h - 14.0), theme::accent());
                }
            }
            c.text_styled(visible, x0, y, typo::MEDIUM.with(color::TEXTBOX_TEXT).max_width(max));
            if focused && self.has_selection() {
                // The selected part again, light on the accent.
                let (a, b) = self.selection();
                let (sa, sb) = (self.shown_index(&shown, a).max(s), self.shown_index(&shown, b).max(s));
                let xa = self.x_of(a).max(0.0);
                if sb > sa && xa < max {
                    c.text_styled(&shown[sa..sb], x0 + xa, y, typo::MEDIUM.with(theme::on_accent()).max_width(max - xa));
                }
            }
        }
        if focused && !self.has_selection() {
            let cx = (x0 + self.x_of(self.cursor) + 0.5).clamp(x0, rect.right() - 8.0);
            c.fill_rect(Rect::new(cx, rect.y + 9.0, 1.5, rect.h - 18.0), color::TEXTBOX_TEXT);
        }
    }

    /// Paint a handle or the edit bar; `false` if `layer` is not the field's.
    pub fn paint_overlay(&self, layer: LayerId, c: &mut Canvas) -> bool {
        if self.handles.is_some_and(|h| h.contains(&layer)) {
            let accent = theme::accent();
            let mx = HANDLE_W / 2.0;
            c.fill_rect(Rect::new(mx - 1.0, 0.0, 2.0, HANDLE_H - 2.0 * HANDLE_R), accent);
            c.fill_circle(mx, HANDLE_H - HANDLE_R - 1.0, HANDLE_R, accent);
            return true;
        }
        let Some((l, actions)) = &self.bar else { return false };
        if *l != layer {
            return false;
        }
        let mut x = 0.0;
        for (i, (a, w)) in actions.iter().zip(Self::bar_items(actions)).enumerate() {
            let pressed = self.bar_pressed == Some(i);
            if pressed {
                c.fill_rect(Rect::new(x, 0.0, w, BAR_H), theme::accent());
            }
            let fg = if pressed { theme::on_accent() } else { color::FOREGROUND };
            c.text_styled(a.label(), x + BAR_PAD, BAR_H / 2.0, typo::MEDIUM.with(fg));
            x += w;
        }
        true
    }
}

fn next_after(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(i, |c| i + c.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_boundaries() {
        let s = "hello, wide world";
        assert_eq!(word_at(s, 2), (0, 5));
        assert_eq!(word_at(s, 5), (0, 5), "at a word's end: that word");
        assert_eq!(word_at(s, 6), (6, 6), "after punctuation: no word");
        assert_eq!(word_at(s, 7), (7, 11));
        assert_eq!(word_at(s, s.len()), (12, 17));
        assert_eq!(word_at("", 0), (0, 0));
        assert_eq!(word_at("  ", 1), (1, 1));
        assert_eq!(word_at("don't café", 3), (0, 5));
        assert_eq!(word_at("don't café", 8), (6, 11));
    }

    #[test]
    fn editing_replaces_the_selection() {
        let mut f = TextField::new("", Purpose::Normal);
        f.text = "hello world".into();
        f.select(6, 11);
        assert_eq!(f.selected_text(), "world");
        f.insert("there");
        assert_eq!((f.text.as_str(), f.cursor, f.anchor), ("hello there", 11, 11));
        f.select(0, 6);
        assert!(f.backspace());
        assert_eq!((f.text.as_str(), f.cursor), ("there", 0));
        assert!(!f.backspace(), "nothing before the cursor");
        f.set_cursor(5);
        f.backspace();
        assert_eq!(f.text, "ther");
        // Text-input deletes count from the selection start.
        f.text = "one two three".into();
        f.select(8, 13);
        f.delete_before(4);
        assert_eq!((f.text.as_str(), f.cursor), ("one ", 4));
        // Multi-byte and stale offsets.
        f.text = "café".into();
        f.set_cursor(99);
        assert_eq!(f.cursor, 5);
        f.backspace();
        assert_eq!(f.text, "caf");
        f.text = "x".into();
        f.cursor = 3;
        f.insert("y");
        assert_eq!(f.text, "xy");
        f.select_all();
        assert_eq!(f.selection(), (0, 2));
        assert!(!f.select_word(99) || f.selected_text() == "xy");
    }
}
