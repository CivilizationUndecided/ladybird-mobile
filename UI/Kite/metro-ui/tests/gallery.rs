//! The gallery in several states (PNGs, see `harness::snap_dir`) and the
//! paint budget: animations move layers and repaint only what changed.
#[path = "../examples/demo/mod.rs"]
mod demo;

use metro_ui::{controls, harness::snap_dir, theme::layout, Harness, Rect, TextEvent};

fn snap(h: &mut Harness, name: &str) {
    let path = format!("{}/metro-ui-{name}.png", snap_dir());
    h.save(&path);
    eprintln!("wrote {path}");
}

fn gallery() -> Harness {
    let mut g = demo::Gallery::new();
    g.show_dots = false;
    let mut h = Harness::new(Box::new(g));
    h.advance(50);
    h
}

fn px(r: Rect) -> u64 {
    ((r.w * 3.0).round() * (r.h * 3.0).round()) as u64
}

#[test]
fn first_frame_paints_only_what_shows() {
    let h = gallery();
    let first = &h.frames[0];
    // Title, header strip, controls section, app bar; not the list or text sections.
    let names: Vec<&str> = first.painted.iter().map(|p| p.1).collect();
    assert!(names.contains(&"controls") && names.contains(&"pivot-headers") && names.contains(&"appbar"), "{names:?}");
    assert!(!names.contains(&"text") && !names.contains(&"slice"), "{names:?}");
    // Nothing after that while idle.
    assert!(h.frames[1..].iter().all(|f| f.pixels() == 0));
}

#[test]
fn toggle_flip_paints_only_the_toggle() {
    let mut h = gallery();
    let from = h.frames.len();
    h.tap(300.0, 210.0); // Bluetooth row
    h.advance(400);
    let frames = h.frames_since(from);
    let painted: Vec<u64> = frames.iter().map(|f| f.pixels()).filter(|p| *p > 0).collect();
    let row = Rect::new(18.0, 176.0 - layout::CONTENT_TOP, 324.0, 64.0);
    let switch = px(controls::toggle_row_switch(row));
    assert!(painted.len() > 3, "{painted:?}");
    // The tap frame repaints the row once (the label changes); then only the switch.
    assert!(painted[0] <= px(row) + switch, "{painted:?}");
    assert!(painted[1..].iter().all(|p| *p == switch), "switch {switch}: {painted:?}");
    eprintln!("toggle: first frame {} px, then {} frames x {} px", painted[0], painted.len() - 1, switch);
}

#[test]
fn pivot_swipe_moves_layers_only() {
    let mut h = gallery();
    let from = h.frames.len();
    h.drag(300.0, 620.0, 120.0, 625.0, 160);
    let after_release = h.frames.len();
    h.advance(400);
    let drag = &h.frames[from..after_release - 1];
    let settle = h.frames_since(after_release);
    let drag_px: Vec<u64> = drag.iter().map(|f| f.pixels()).collect();
    // The neighbouring section is painted once when it first shows, then nothing.
    let first_show = drag_px.iter().position(|p| *p > 0).unwrap();
    assert!(drag[first_show].painted.iter().all(|p| p.1 == "slice"), "{:?}", drag[first_show]);
    assert!(drag_px[first_show + 1..].iter().all(|p| *p == 0), "{drag_px:?}");
    // After the release: the header strip once (new colours), then nothing.
    let settle_px: Vec<u64> = settle.iter().map(|f| f.pixels()).collect();
    assert!(settle_px.iter().all(|p| *p == 0), "{settle_px:?}");
    let release = &h.frames[after_release - 1];
    assert!(release.painted.iter().all(|p| p.1 == "pivot-headers" || p.1 == "slice"), "{release:?}");
    eprintln!("pivot swipe: {} drag frames {:?}, {} settle frames, all 0 px after the first", drag.len(), drag_px, settle.len());
}

#[test]
fn scrolling_paints_only_new_slices() {
    let mut h = gallery();
    h.tap(250.0, 62.0); // "list" header
    h.advance(400);
    assert!(h.frames.iter().any(|f| f.layers_named("slice") > 0));
    let from = h.frames.len();
    h.drag(180.0, 600.0, 180.0, 300.0, 120);
    h.advance(1500);
    let frames = h.frames_since(from);
    let mut seen = std::collections::HashSet::new();
    for f in frames {
        for (id, name, n) in &f.painted {
            assert_eq!(*name, "slice", "{f:?}");
            // A slice is painted when it appears; never again except the
            // pressed row's wash being cleared when the drag starts (one row).
            assert!(seen.insert(*id) || *n <= 1080 * 171, "slice {id:?} repainted: {f:?}");
        }
    }
    let busy = frames.iter().filter(|f| f.pixels() > 0).count();
    eprintln!("scroll: {} frames, {} painted anything ({} new slices)", frames.len(), busy, seen.len());
    assert!(busy <= 4, "{busy}");
}

#[test]
fn push_and_pop_paint_each_page_at_most_once() {
    let mut h = gallery();
    h.tap(250.0, 62.0);
    h.advance(400);
    let from = h.frames.len();
    h.tap(100.0, 200.0); // a list row: pushes a page
    h.advance(600);
    assert_eq!(h.stack.depth(), 2);
    let push: u64 = h.frames_since(from).iter().map(|f| f.layers_named("page")).sum();
    let (w, hgt) = h.stack.size();
    assert_eq!(push, ((w * 3.0) * (hgt * 3.0)) as u64, "detail page painted once");
    let from = h.frames.len();
    h.back();
    h.advance(600);
    assert_eq!(h.stack.depth(), 1);
    let pop: u64 = h.frames_since(from).iter().map(|f| f.pixels()).sum();
    assert_eq!(pop, 0, "the page below was kept: nothing to paint");
}

#[test]
fn gallery_states() {
    let mut h = gallery();
    snap(&mut h, "controls");
    h.tap(300.0, 210.0);
    h.advance(40);
    snap(&mut h, "toggle-mid");
    h.advance(300);
    h.hold_drag(300.0, 620.0, 160.0, 625.0);
    h.advance(16);
    snap(&mut h, "pivot-drag");
    h.stack.touch_up(h.now);
    h.advance(60);
    snap(&mut h, "pivot-settling");
    h.advance(400);
    snap(&mut h, "list");
    h.drag(180.0, 600.0, 180.0, 300.0, 120);
    h.advance(1500);
    snap(&mut h, "list-scrolled");
    h.tap(340.0, 730.0 - 42.0);
    h.advance(300);
    snap(&mut h, "appbar-open");
    h.tap(180.0, 200.0);
    h.advance(300);
    h.tap(100.0, 200.0);
    h.advance(100);
    snap(&mut h, "push-out");
    h.advance(150);
    snap(&mut h, "push-in");
    h.advance(400);
    snap(&mut h, "detail");
    h.back();
    h.advance(80);
    snap(&mut h, "pop-out");
    h.advance(500);
    h.tap(150.0, 62.0);
    h.advance(400);
    snap(&mut h, "text-pivot");
    h.tap(100.0, 150.0);
    assert!(h.keyboard.is_some(), "the field asked for the keyboard");
    h.text(TextEvent::Insert("hello".into()));
    h.text(TextEvent::Backspace);
    h.advance(50);
    snap(&mut h, "text");
    h.tap(100.0, 268.0);
    h.advance(100);
    snap(&mut h, "message-box-in");
    h.advance(300);
    snap(&mut h, "message-box");
    h.back();
    h.advance(50);
    snap(&mut h, "message-box-closed");
    h.back();
    assert!(h.stack.exit_requested());
}

#[test]
fn slider_drag_is_not_a_swipe() {
    let mut h = gallery();
    let from = h.frames.len();
    // A long horizontal drag starting on the slider (window y 384..424).
    h.drag(60.0, 404.0, 330.0, 404.0, 200);
    h.advance(400);
    let frames = h.frames_since(from);
    assert!(frames.iter().all(|f| f.layers_named("slice") == 0 && f.layers_named("pivot-headers") == 0), "no section change");
    let slider_frames = frames.iter().filter(|f| f.layers_named("controls") > 0).count();
    assert!(slider_frames >= 5, "the slider followed the finger: {slider_frames}");
}
