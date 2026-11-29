//! TextField editing through the harness: tap to place the cursor, drag it,
//! hold / double-tap to select a word, handles, the edit bar (cut, copy,
//! paste, select all), typing over a selection, keyboard sync, repaints.

use std::{cell::RefCell, rc::Rc};

use metro_ui::{
    harness::snap_dir,
    text,
    theme::{color, typo},
    Canvas, Cx, Harness, LayerId, Page, Phase, Purpose, Rect, TextEvent, TextField, Touch,
};

const FIELD: Rect = Rect { x: 18.0, y: 300.0, w: 324.0, h: 40.0 };

struct FieldPage {
    field: Rc<RefCell<TextField>>,
    layer: Option<LayerId>,
}

impl Page for FieldPage {
    fn init(&mut self, cx: &mut Cx) {
        self.layer = Some(cx.layer("page", Rect::new(0.0, 0.0, cx.width, cx.height), 0));
    }
    fn paint(&mut self, layer: LayerId, c: &mut Canvas, _: Rect, _: &mut Cx) {
        let f = self.field.borrow();
        if f.paint_overlay(layer, c) {
            return;
        }
        c.text_styled("field test", 18.0, 260.0, typo::MEDIUM.with(color::FOREGROUND));
        f.paint(c, FIELD);
    }
    fn touch(&mut self, t: &Touch, cx: &mut Cx) {
        let changed = self.field.borrow_mut().touch(t, FIELD, cx);
        if changed {
            cx.invalidate(self.layer.unwrap(), Some(FIELD));
        } else if t.is_tap() {
            // A tap elsewhere ends editing, as apps do.
            if self.field.borrow_mut().blur(cx) {
                cx.invalidate(self.layer.unwrap(), Some(FIELD));
            }
        }
    }
    fn wake(&mut self, cx: &mut Cx) {
        if self.field.borrow_mut().wake(cx) {
            cx.invalidate(self.layer.unwrap(), Some(FIELD));
        }
    }
    fn text(&mut self, e: TextEvent, cx: &mut Cx) {
        if self.field.borrow_mut().apply(&e, FIELD, cx).is_some() {
            cx.invalidate(self.layer.unwrap(), Some(FIELD));
        }
    }
}

fn rig(text: &str, purpose: Purpose) -> (Harness, Rc<RefCell<TextField>>) {
    let mut f = TextField::new("type here", purpose);
    f.text = text.into();
    let field = Rc::new(RefCell::new(f));
    let h = Harness::new(Box::new(FieldPage { field: field.clone(), layer: None }));
    (h, field)
}

/// Window x of byte offset `i` of `s` in the field (not scrolled).
fn x_at(s: &str, i: usize) -> f32 {
    FIELD.x + 10.0 + text::width(&s[..i], typo::MEDIUM.size, typo::MEDIUM.weight)
}

const Y: f32 = FIELD.y + 20.0;

fn hold(h: &mut Harness, x: f32, y: f32) {
    h.touch(Phase::Down, x, y);
    h.frame();
    h.advance(520);
    h.touch(Phase::Up, x, y);
    h.frame();
}

fn bar_rect(h: &Harness) -> Option<Rect> {
    let scene = h.stack.scene();
    scene.layer_ids().find(|l| scene.layer_name(*l) == "edit-bar").map(|l| scene.layer_rect(l))
}

/// Tap the edit bar item `label` (items laid out left to right).
fn tap_bar(h: &mut Harness, labels: &[&str], label: &str) {
    let r = bar_rect(h).expect("edit bar shown");
    let mut x = r.x;
    for l in labels {
        let w = text::width(l, typo::MEDIUM.size, typo::MEDIUM.weight) + 28.0;
        if *l == label {
            h.tap(x + w / 2.0, r.y + r.h / 2.0);
            return;
        }
        x += w;
    }
    panic!("no {label}");
}

fn handles(h: &Harness) -> Vec<Rect> {
    let scene = h.stack.scene();
    scene
        .layer_ids()
        .filter(|l| scene.layer_name(*l) == "text-handle" && scene.placement(*l).is_some())
        .map(|l| scene.layer_rect(l))
        .collect()
}

#[test]
fn tap_places_the_cursor_and_drag_moves_it() {
    let s = "hello wide world";
    let (mut h, f) = rig(s, Purpose::Normal);
    h.tap(x_at(s, 7) + 1.0, Y);
    assert!(f.borrow().focused);
    assert_eq!(f.borrow().cursor, 7, "where tapped, not the end");
    assert_eq!(h.keyboard.as_ref().map(|k| k.cursor), Some(7), "keyboard told");
    h.save(&format!("{}/field_cursor.png", snap_dir()));
    // Drag the cursor from where it is to the start of "world".
    h.drag(x_at(s, 7), Y, x_at(s, 11), Y, 200);
    assert_eq!(f.borrow().cursor, 11);
    assert!(!f.borrow().has_selection());
    // Typing goes in at the cursor.
    h.text(TextEvent::Insert("big ".into()));
    assert_eq!(f.borrow().text, "hello wide big world");
}

#[test]
fn hold_selects_a_word_with_handles_and_the_edit_bar() {
    let s = "hello wide world";
    let (mut h, f) = rig(s, Purpose::Normal);
    hold(&mut h, x_at(s, 8), Y);
    assert_eq!(f.borrow().selected_text(), "wide");
    assert_eq!(h.keyboard_anchor, Some(6), "the keyboard sees the selection");
    assert_eq!(h.keyboard.as_ref().map(|k| k.cursor), Some(10));
    assert_eq!(handles(&h).len(), 2);
    assert!(bar_rect(&h).is_some(), "edit bar");
    h.save(&format!("{}/field_selected.png", snap_dir()));
    // Copy, then the bar goes; paste at the end.
    tap_bar(&mut h, &["cut", "copy", "select all"], "copy");
    assert_eq!(h.clipboard.as_deref(), Some("wide"));
    assert!(bar_rect(&h).is_none() && handles(&h).is_empty());
    h.tap(x_at(s, s.len()) + 30.0, Y);
    assert_eq!(f.borrow().cursor, s.len());
    // A tap on the cursor offers paste.
    h.now += std::time::Duration::from_millis(400);
    h.tap(x_at(s, s.len()) + 30.0, Y);
    assert!(bar_rect(&h).is_some(), "paste bar");
    h.save(&format!("{}/field_paste_bar.png", snap_dir()));
    tap_bar(&mut h, &["paste", "select all"], "paste");
    assert_eq!(f.borrow().text, "hello wide worldwide");
}

#[test]
fn handles_drag_and_typing_replaces_the_selection() {
    let s = "hello wide world";
    let (mut h, f) = rig(s, Purpose::Normal);
    hold(&mut h, x_at(s, 2), Y);
    assert_eq!(f.borrow().selected_text(), "hello");
    // Drag the right handle to the end of "wide".
    let r = handles(&h).into_iter().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    h.drag(r.x + r.w / 2.0, r.y + 16.0, x_at(s, 10), r.y + 16.0, 200);
    assert_eq!(f.borrow().selected_text(), "hello wide");
    h.text(TextEvent::Insert("goodbye".into()));
    assert_eq!(f.borrow().text, "goodbye world");
    assert!(!f.borrow().has_selection());
    // Double-tap selects a word; backspace deletes it.
    h.tap(x_at("goodbye world", 10), Y);
    h.now += std::time::Duration::from_millis(100);
    h.tap(x_at("goodbye world", 10), Y);
    assert_eq!(f.borrow().selected_text(), "world");
    h.text(TextEvent::Backspace);
    assert_eq!(f.borrow().text, "goodbye ");
}

#[test]
fn select_all_and_cut() {
    let s = "cut me";
    let (mut h, f) = rig(s, Purpose::Normal);
    hold(&mut h, x_at(s, 1), Y);
    tap_bar(&mut h, &["cut", "copy", "select all"], "select all");
    assert_eq!(f.borrow().selected_text(), "cut me");
    tap_bar(&mut h, &["cut", "copy"], "cut");
    assert_eq!(f.borrow().text, "");
    assert_eq!(h.clipboard.as_deref(), Some("cut me"));
    // A hold in the empty field: paste only.
    hold(&mut h, FIELD.x + 100.0, Y);
    assert!(bar_rect(&h).is_some());
    tap_bar(&mut h, &["paste"], "paste");
    assert_eq!(f.borrow().text, "cut me");
}

#[test]
fn passwords_cannot_be_copied() {
    let (mut h, f) = rig("secret", Purpose::Password);
    hold(&mut h, FIELD.x + 30.0, Y);
    assert!(!f.borrow().has_selection(), "no word selection in a password");
    let r = bar_rect(&h);
    // Nothing on the clipboard yet: only "select all".
    assert!(r.is_some());
    tap_bar(&mut h, &["select all"], "select all");
    assert_eq!(f.borrow().selected_text(), "secret");
    assert!(h.clipboard.is_none());
    h.text(TextEvent::Insert("x".into()));
    assert_eq!(f.borrow().text, "x");
}

#[test]
fn editing_repaints_only_the_field_and_its_overlays() {
    let s = "hello wide world";
    let (mut h, _f) = rig(s, Purpose::Normal);
    h.tap(x_at(s, 3), Y);
    let from = h.frames.len();
    h.text(TextEvent::Insert("p".into()));
    let px: u64 = h.frames_since(from).iter().map(|f| f.pixels()).sum();
    // The field is 324 x 40 dp at scale 3.
    assert!(px <= (324 * 3 * 40 * 3) as u64, "{px} px painted");
    // Idle: no frames.
    let from = h.frames.len();
    h.advance(500);
    assert!(h.frames_since(from).iter().all(|f| f.pixels() == 0));
}

#[test]
fn a_shaky_hold_keeps_the_word_and_dragging_extends_by_words() {
    let s = "hello wide world";
    let (mut h, f) = rig(s, Purpose::Normal);
    h.touch(Phase::Down, x_at(s, 7), Y);
    h.frame();
    h.advance(520);
    h.touch(Phase::Move, x_at(s, 7) + 3.0, Y + 1.0);
    h.frame();
    assert_eq!(f.borrow().selected_text(), "wide", "a jitter does not shrink it");
    h.touch(Phase::Move, x_at(s, 13), Y);
    h.frame();
    assert_eq!(f.borrow().selected_text(), "wide world", "extends to whole words");
    h.touch(Phase::Up, x_at(s, 13), Y);
    h.frame();
    assert!(bar_rect(&h).is_some());
}
