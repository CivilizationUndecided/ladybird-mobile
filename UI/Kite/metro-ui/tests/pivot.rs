//! Pivot behaviour: swipes between many sections, wrap-around headers,
//! header taps, opening on a section, axis locking and held touches.

use std::{cell::RefCell, rc::Rc, time::Instant};

use metro_ui::{
    harness::snap_dir,
    theme::{color, layout, space},
    Canvas, Cx, Fill, Harness, LayerId, Page, Phase, Pivot, Rect, Touch,
};

const NAMES: [&str; 7] = ["system", "start+theme", "display", "lock", "location", "weather", "about"];

#[derive(Default)]
struct Log {
    /// Per frame: selected section, selected header x, content offset.
    frames: Vec<(usize, f32, f32)>,
    /// Touches the page passed on to its section (the pivot did not take them).
    section_touches: Vec<Phase>,
}

struct Sections {
    pivot: Pivot,
    layers: Vec<LayerId>,
    log: Rc<RefCell<Log>>,
    /// Touches starting below this y are "on a slider" (held).
    slider_y: f32,
}

impl Sections {
    fn new(n: usize, open: usize, log: Rc<RefCell<Log>>) -> Self {
        Sections { pivot: Pivot::new("pivot test", &NAMES[..n]).with_selected(open), layers: Vec::new(), log, slider_y: f32::MAX }
    }
}

impl Page for Sections {
    fn init(&mut self, cx: &mut Cx) {
        self.pivot.attach(cx);
        let r = Rect::new(0.0, layout::CONTENT_TOP, cx.width, cx.height - layout::CONTENT_TOP);
        self.layers = (0..self.pivot.items.len()).map(|i| cx.layer_in(self.pivot.section(i), "section", r, 0, Fill::Painted(Some(color::BACKGROUND)))).collect();
    }

    fn paint(&mut self, layer: LayerId, c: &mut Canvas, _area: Rect, _cx: &mut Cx) {
        if self.pivot.paint(layer, c) {
            return;
        }
        if let Some(i) = self.layers.iter().position(|l| *l == layer) {
            c.text_styled(&format!("section {i}"), space::PAGE, 40.0, metro_ui::theme::typo::LARGE.with(color::FOREGROUND));
        }
    }

    fn frame(&mut self, cx: &mut Cx) {
        self.pivot.frame(cx);
        self.log.borrow_mut().frames.push((self.pivot.selected(), self.pivot.header_x(cx.now), self.pivot.offset(cx.now)));
    }

    fn touch(&mut self, t: &Touch, cx: &mut Cx) {
        if t.phase == Phase::Down && t.y > self.slider_y {
            self.pivot.hold(t);
        }
        if !self.pivot.touch(t, cx) {
            self.log.borrow_mut().section_touches.push(t.phase);
        }
    }

    fn animating(&self, now: Instant) -> bool {
        self.pivot.animating(now)
    }
}

fn harness(n: usize, open: usize) -> (Harness, Rc<RefCell<Log>>) {
    let log = Rc::new(RefCell::new(Log::default()));
    let mut h = Harness::new(Box::new(Sections::new(n, open, log.clone())));
    h.advance(50);
    (h, log)
}

fn last(log: &Rc<RefCell<Log>>) -> (usize, f32, f32) {
    *log.borrow().frames.last().unwrap()
}

fn swipe_left(h: &mut Harness) {
    h.drag(300.0, 500.0, 60.0, 505.0, 120);
    h.advance(500);
}

fn swipe_right(h: &mut Harness) {
    h.drag(60.0, 500.0, 300.0, 505.0, 120);
    h.advance(500);
}

#[test]
fn swipes_cycle_through_many_sections() {
    let (mut h, log) = harness(7, 0);
    for k in 1..=7 {
        swipe_left(&mut h);
        let (sel, x, off) = last(&log);
        assert_eq!(sel, k % 7);
        assert!((x - space::PAGE).abs() < 0.01 && off.abs() < 0.01, "{x} {off}");
    }
    swipe_right(&mut h);
    assert_eq!(last(&log).0, 6, "wraps backwards too");
    for i in 0..7 {
        let path = format!("{}/pivot-7-{i}.png", snap_dir());
        if i == 0 || i == 6 {
            h.save(&path);
        }
        swipe_left(&mut h);
    }
}

#[test]
fn headers_carry_on_from_the_finger_on_release() {
    let (mut h, log) = harness(7, 0);
    for (x0, x1) in [(300.0, 60.0), (60.0, 300.0)] {
        let from = log.borrow().frames.len();
        h.drag(x0, 500.0, x1, 505.0, 120);
        h.advance(500);
        let frames = log.borrow().frames[from..].to_vec();
        // The header strip never jumps: the selected header's x moves
        // smoothly, through the selection change, to the margin.
        let release = frames.iter().position(|f| f.0 != frames[0].0).expect("selection changed");
        let (before, after) = (frames[release - 1], frames[release]);
        // Positions are of different headers: the new one sits next to the old one.
        let step = (after.1 - before.1).abs();
        let w_gap = if x1 < x0 { after.1 - before.1 } else { before.1 - after.1 };
        assert!(w_gap > 0.0, "new header on the correct side: {before:?} -> {after:?}");
        assert!(step < 260.0, "{before:?} -> {after:?}");
        // Then it eases to the margin without overshoot.
        let xs: Vec<f32> = frames[release..].iter().map(|f| f.1).collect();
        if x1 < x0 {
            assert!(xs.windows(2).all(|w| w[1] <= w[0] + 0.01), "slides left: {xs:?}");
        } else {
            assert!(xs.windows(2).all(|w| w[1] >= w[0] - 0.01), "slides right: {xs:?}");
        }
        assert!((xs.last().unwrap() - space::PAGE).abs() < 0.01);
    }
}

#[test]
fn tapping_a_header_slides_it_to_the_margin() {
    let (mut h, log) = harness(7, 0);
    // "system" at 18, then "start+theme": tap the second header.
    let from = log.borrow().frames.len();
    h.tap(250.0, layout::HEADER_Y);
    let frames = log.borrow().frames[from..].to_vec();
    h.advance(400);
    let (sel, x, _) = last(&log);
    assert_eq!(sel, 1);
    assert!((x - space::PAGE).abs() < 0.01);
    // It starts where it was (right of "system") and slides left.
    let first = frames.iter().find(|f| f.0 == 1).unwrap();
    assert!(first.1 > 150.0, "{first:?}");
    let path = format!("{}/pivot-tap.png", snap_dir());
    h.save(&path);
}

#[test]
fn opens_on_a_section_painting_only_it() {
    let log = Rc::new(RefCell::new(Log::default()));
    let mut h = Harness::new(Box::new(Sections::new(7, 4, log.clone())));
    let names: Vec<&str> = h.frames[0].painted.iter().map(|p| p.1).collect();
    assert_eq!(names.iter().filter(|n| **n == "section").count(), 1, "{names:?}");
    assert_eq!(last(&log).0, 4);
    h.advance(100);
    assert!(h.frames[1..].iter().all(|f| f.pixels() == 0), "idle");
    assert_eq!(Pivot::new("x", &NAMES).index_of("Location"), Some(4));
}

#[test]
fn vertical_drags_are_not_swipes() {
    let (mut h, log) = harness(7, 2);
    let from = h.frames.len();
    // Diagonal, but more vertical than horizontal at the slop.
    h.drag(200.0, 600.0, 120.0, 250.0, 150);
    h.advance(400);
    assert_eq!(last(&log).0, 2);
    assert!(log.borrow().frames.iter().all(|f| f.2 == 0.0), "content never moved sideways");
    assert!(h.frames_since(from).iter().all(|f| f.pixels() == 0));
    assert!(log.borrow().section_touches.contains(&Phase::Up));
}

#[test]
fn held_touches_do_not_swipe() {
    let log = Rc::new(RefCell::new(Log::default()));
    let mut page = Sections::new(7, 0, log.clone());
    page.slider_y = 400.0;
    let mut h = Harness::new(Box::new(page));
    h.advance(50);
    h.drag(300.0, 450.0, 40.0, 450.0, 120);
    h.advance(400);
    assert_eq!(last(&log).0, 0, "the slider kept the drag");
    assert!(log.borrow().section_touches.iter().filter(|p| **p == Phase::Move).count() > 3);
    // The next touch is free again.
    h.drag(300.0, 300.0, 40.0, 300.0, 120);
    h.advance(400);
    assert_eq!(last(&log).0, 1);
}

#[test]
fn selection_change_repaints_only_the_visible_strip() {
    let (mut h, _log) = harness(7, 0);
    let from = h.frames.len();
    swipe_left(&mut h);
    let strip: u64 = h.frames_since(from).iter().map(|f| f.layers_named("pivot-headers")).sum();
    // At most a screen plus two headers wide, 60 dp tall, once.
    assert!(strip > 0 && strip <= ((360.0 + 2.0 * 260.0) * 3.0 * 180.0) as u64, "{strip}");
    let sections: u64 = h.frames_since(from).iter().map(|f| f.layers_named("section")).sum();
    assert_eq!(sections, 1080 * ((720.0 - layout::CONTENT_TOP) * 3.0) as u64, "the new section painted once");
}
