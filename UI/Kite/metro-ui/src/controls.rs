//! Metro controls: the same code as kite's `src/ui/metro.rs`, so apps and
//! shell look identical. All are flat, square and stateless: the caller
//! keeps the state (pressed, on, value) and repaints when it changes.
//! Lengths in dp.

use crate::{
    text::FontWeight,
    theme::{self, color, size, space, typo},
    Canvas, Color, Rect, TextAlign,
};

/// Square outline of `width` inside `rect`.
pub fn outline(c: &mut Canvas, rect: Rect, width: f32, col: Color) {
    let w = width;
    c.fill_rect(Rect::new(rect.x, rect.y, rect.w, w), col);
    c.fill_rect(Rect::new(rect.x, rect.bottom() - w, rect.w, w), col);
    c.fill_rect(Rect::new(rect.x, rect.y + w, w, rect.h - 2.0 * w), col);
    c.fill_rect(Rect::new(rect.right() - w, rect.y + w, w, rect.h - 2.0 * w), col);
}

/// Toggle switch with its top-left at `(x, y)`. `t` = thumb position 0 (off) .. 1 (on).
pub fn toggle(c: &mut Canvas, x: f32, y: f32, t: f32, enabled: bool) {
    let (w, h, tw) = (size::TOGGLE_W, size::TOGGLE_H, size::TOGGLE_THUMB_W);
    let fg = if enabled { color::FOREGROUND } else { color::DISABLED };
    let r = Rect::new(x, y, w, h);
    c.fill_rect(r, color::BACKGROUND);
    outline(c, r, space::BORDER, fg);
    let t = t.clamp(0.0, 1.0);
    let thumb_x = x + (w - tw) * t;
    if t > 0.0 {
        let inner = r.inset(space::BORDER * 2.0);
        let fill_w = (thumb_x - inner.x).max(0.0);
        let fill = if enabled { theme::accent() } else { color::DISABLED };
        c.fill_rect(Rect::new(inner.x, inner.y, fill_w, inner.h), fill.fade(t.min(1.0)));
    }
    c.fill_rect(Rect::new(thumb_x, y, tw, h), fg);
}

/// Where [`toggle_row`] puts the switch for a row `rect`.
pub fn toggle_row_switch(rect: Rect) -> Rect {
    let mid = rect.y + 20.0 + (rect.h - 20.0) / 2.0;
    Rect::new(rect.right() - size::TOGGLE_W, mid - size::TOGGLE_H / 2.0, size::TOGGLE_W, size::TOGGLE_H)
}

/// Label (NORMAL, SUBTLE) above "On"/"Off" (LARGE Light) with the switch at
/// the right edge of `rect`. Returns the toggle's rect.
pub fn toggle_row(c: &mut Canvas, rect: Rect, label: &str, on: bool, t: f32, enabled: bool) -> Rect {
    let fg = if enabled { color::FOREGROUND } else { color::DISABLED };
    let sub = if enabled { color::SUBTLE } else { color::DISABLED };
    c.text_styled(label, rect.x, rect.y + 10.0, typo::NORMAL.with(sub));
    let mid = rect.y + 20.0 + (rect.h - 20.0) / 2.0;
    c.text_styled(if on { "On" } else { "Off" }, rect.x, mid, typo::LARGE.with(fg));
    let tx = rect.right() - size::TOGGLE_W;
    let ty = mid - size::TOGGLE_H / 2.0;
    toggle(c, tx, ty, t, enabled);
    Rect::new(tx, ty, size::TOGGLE_W, size::TOGGLE_H)
}

/// Push button: 2 dp border, centred label; pressed = accent fill.
pub fn button(c: &mut Canvas, rect: Rect, label: &str, pressed: bool, enabled: bool) {
    let fg = if enabled { color::FOREGROUND } else { color::DISABLED };
    if pressed && enabled {
        c.fill_rect(rect, theme::accent());
    }
    outline(c, rect, space::BORDER, if pressed && enabled { theme::accent() } else { fg });
    let fg = if pressed && enabled { theme::on_accent() } else { fg };
    let (x, y) = rect.center();
    c.text_styled(label, x, y, typo::MEDIUM.with(fg).align(TextAlign::Center).max_width(rect.w - 12.0));
}

/// Checkbox: 2 dp border; checked = accent fill + tick.
pub fn checkbox(c: &mut Canvas, x: f32, y: f32, checked: bool, pressed: bool) {
    let s = size::CHECKBOX;
    let r = Rect::new(x, y, s, s);
    if checked || pressed {
        c.fill_rect(r, if pressed { color::STATE_PRESSED } else { theme::accent() });
    }
    outline(c, r, space::BORDER, color::BORDER);
    if checked {
        let k = s / 24.0;
        let fg = theme::on_accent();
        c.line(x + 6.0 * k, y + 12.5 * k, x + 10.0 * k, y + 16.5 * k, 2.5 * k, fg);
        c.line(x + 10.0 * k, y + 16.5 * k, x + 18.0 * k, y + 7.5 * k, 2.5 * k, fg);
    }
}

/// Radio button: 2 dp circle, a filled dot when selected.
pub fn radio(c: &mut Canvas, cx: f32, cy: f32, selected: bool) {
    let r = size::CHECKBOX / 2.0;
    c.stroke_circle(cx, cy, r - 1.0, space::BORDER, color::BORDER);
    if selected {
        c.fill_circle(cx, cy, r - 6.0, color::FOREGROUND);
    }
}

/// Horizontal slider across `rect`, `value` 0..1.
pub fn slider(c: &mut Canvas, rect: Rect, value: f32, pressed: bool) {
    let v = value.clamp(0.0, 1.0);
    let th = size::SLIDER_TRACK;
    let ty = rect.y + (rect.h - th) / 2.0;
    let tw = size::SLIDER_THUMB_W;
    let usable = rect.w - tw;
    let thumb_x = rect.x + usable * v;
    c.fill_rect(Rect::new(rect.x, ty, rect.w, th), color::TRACK);
    c.fill_rect(Rect::new(rect.x, ty, thumb_x - rect.x, th), theme::accent());
    let h = size::SLIDER_THUMB_H;
    let thumb = Rect::new(thumb_x, rect.y + (rect.h - h) / 2.0, tw, h);
    c.fill_rect(thumb, if pressed { theme::accent() } else { color::FOREGROUND });
}

/// Slider value for a touch at `x` over a slider drawn in `rect`.
pub fn slider_value(rect: Rect, x: f32) -> f32 {
    let usable = rect.w - size::SLIDER_THUMB_W;
    ((x - rect.x - size::SLIDER_THUMB_W / 2.0) / usable.max(1.0)).clamp(0.0, 1.0)
}

/// Determinate progress bar at the top of `rect`.
pub fn progress(c: &mut Canvas, rect: Rect, value: f32) {
    let h = size::PROGRESS;
    c.fill_rect(Rect::new(rect.x, rect.y, rect.w, h), color::TRACK);
    c.fill_rect(Rect::new(rect.x, rect.y, rect.w * value.clamp(0.0, 1.0), h), theme::accent());
}

/// Indeterminate progress: x offsets of the five dots at `t_ms` (`None` =
/// off screen). Same curve as the shell's.
pub fn progress_dots(width: f32, t_ms: f64) -> [Option<f32>; size::PROGRESS_DOTS] {
    const CYCLE: f64 = 2600.0;
    const STAGGER: f64 = 140.0;
    const RUN: f64 = 1800.0;
    let mut out = [None; size::PROGRESS_DOTS];
    for (i, slot) in out.iter_mut().enumerate() {
        let t = (t_ms - i as f64 * STAGGER).rem_euclid(CYCLE);
        if t >= RUN {
            continue;
        }
        let p = (t / RUN) as f32;
        *slot = Some(-size::PROGRESS_DOT + (width + 2.0 * size::PROGRESS_DOT) * ease_dots(p));
    }
    out
}

fn ease_dots(p: f32) -> f32 {
    if p < 0.3 {
        let k = p / 0.3;
        0.4 * (1.0 - (1.0 - k).powi(2))
    } else if p < 0.7 {
        0.4 + 0.2 * (p - 0.3) / 0.4
    } else {
        let k = (p - 0.7) / 0.3;
        0.6 + 0.4 * k * k
    }
}

/// Paint the five dots along the top of `rect` at `t_ms` (a client repaints
/// per frame while this runs; keep the page otherwise cheap).
pub fn progress_dots_paint(c: &mut Canvas, rect: Rect, t_ms: f64) {
    let d = size::PROGRESS_DOT;
    for x in progress_dots(rect.w, t_ms).into_iter().flatten() {
        let x0 = (rect.x + x).max(rect.x);
        let x1 = (rect.x + x + d).min(rect.right());
        if x1 > x0 {
            c.fill_rect(Rect::new(x0, rect.y, x1 - x0, d), theme::accent());
        }
    }
}

/// App title: UPPERCASE `APP_TITLE`, white; `y` = centre. Returns its width.
pub fn app_title(c: &mut Canvas, x: f32, y: f32, title: &str) -> f32 {
    c.text_styled(&title.to_uppercase(), x, y, typo::APP_TITLE.with(color::FOREGROUND))
}

/// App title, lowercase variant: `MEDIUM_LARGE` size in Light, white (apps
/// whose name is the title, e.g. "pictures"); `y` = centre. Returns its width.
pub fn app_title_light(c: &mut Canvas, x: f32, y: f32, title: &str) -> f32 {
    c.text_styled(&title.to_lowercase(), x, y, typo::MEDIUM_LARGE.with(color::FOREGROUND).weight(crate::FontWeight::Light))
}

/// Page header: lowercase `HEADER` Light; `y` = centre of capitals.
pub fn header(c: &mut Canvas, x: f32, y: f32, text: &str) -> f32 {
    c.text_styled(&text.to_lowercase(), x, y, typo::HEADER.with(color::FOREGROUND))
}

/// Pivot headers in a row from `x` (minus `scroll`): selected white, the
/// rest DISABLED, 22 dp apart. Returns each header's (x, width).
pub fn pivot_headers(c: &mut Canvas, x: f32, y: f32, items: &[&str], selected: usize, scroll: f32) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(items.len());
    let mut cx = x - scroll;
    for (i, item) in items.iter().enumerate() {
        let col = if i == selected { color::FOREGROUND } else { color::DISABLED };
        let w = c.text_styled(&item.to_lowercase(), cx, y, typo::HEADER.with(col));
        out.push((cx, w));
        cx += w + 22.0;
    }
    out
}

/// Two-line list item: title `LARGE` Light white, optional subtitle `NORMAL`
/// SUBTLE (accent when `accent_sub`). Returns the row pitch (min 44 dp).
pub fn list_item(c: &mut Canvas, x: f32, y: f32, w: f32, title: &str, subtitle: Option<&str>, accent_sub: bool) -> f32 {
    let t = typo::LARGE;
    c.text_styled(title, x, y + t.line_height / 2.0, t.with(color::FOREGROUND).max_width(w));
    let mut h = t.line_height;
    if let Some(sub) = subtitle {
        let s = typo::NORMAL;
        let col = if accent_sub { theme::accent() } else { color::SUBTLE };
        c.text_styled(sub, x, y + h + s.line_height / 2.0, s.with(col).max_width(w));
        h += s.line_height;
    }
    (h + 10.0).max(space::TOUCH)
}

/// Height [`list_item`] will return.
pub fn list_item_height(subtitle: bool) -> f32 {
    let h = typo::LARGE.line_height + if subtitle { typo::NORMAL.line_height } else { 0.0 };
    (h + 10.0).max(space::TOUCH)
}

/// Text box. Unfocused: light grey fill; focused: white fill, accent border, caret.
pub fn textbox(c: &mut Canvas, rect: Rect, text: &str, placeholder: &str, focused: bool, password: bool) {
    c.fill_rect(rect, if focused { color::TEXTBOX_FOCUSED } else { color::TEXTBOX });
    if focused {
        outline(c, rect, space::BORDER, theme::accent());
    }
    let shown: String = if password { "•".repeat(text.chars().count()) } else { text.to_owned() };
    let (_, y) = rect.center();
    let x = rect.x + 10.0;
    let max = rect.w - 20.0;
    let w = if shown.is_empty() {
        if !focused {
            c.text_styled(placeholder, x, y, typo::MEDIUM.with(color::DISABLED).max_width(max));
        }
        0.0
    } else {
        // Keep the end (where the caret is) visible.
        let full = c.text_width_styled(&shown, typo::MEDIUM.size, typo::MEDIUM.weight);
        if full > max && focused {
            let mut start = 0;
            for (i, _) in shown.char_indices() {
                if c.text_width_styled(&shown[i..], typo::MEDIUM.size, typo::MEDIUM.weight) <= max {
                    start = i;
                    break;
                }
            }
            c.text_styled(&shown[start..], x, y, typo::MEDIUM.with(color::TEXTBOX_TEXT))
        } else {
            c.text_styled(&shown, x, y, typo::MEDIUM.with(color::TEXTBOX_TEXT).max_width(max))
        }
    };
    if focused {
        let cx = (x + w + 1.0).min(rect.right() - 8.0);
        c.fill_rect(Rect::new(cx, rect.y + 9.0, 1.5, rect.h - 18.0), color::TEXTBOX_TEXT);
    }
}

/// Round app-bar button centred at `(cx, cy)`: 2 dp white circle; pressed =
/// filled white with the glyph black. `glyph` draws a 24 dp icon.
pub fn round_button(c: &mut Canvas, cx: f32, cy: f32, pressed: bool, glyph: impl FnOnce(&mut Canvas, f32, f32, Color)) {
    let r = size::APP_BAR_BUTTON / 2.0;
    if pressed {
        c.fill_circle(cx, cy, r, color::FOREGROUND);
    } else {
        c.stroke_circle(cx, cy, r - 1.0, space::BORDER, color::FOREGROUND);
    }
    glyph(c, cx, cy, if pressed { color::BACKGROUND } else { color::FOREGROUND });
}

/// Message box band: CHROME fill, title (`MEDIUM_LARGE` Medium) and wrapped body.
pub fn message_box(c: &mut Canvas, rect: Rect, title: &str, body: &str) {
    c.fill_rect(rect, color::CHROME);
    let x = rect.x + space::PAGE;
    let w = rect.w - 2.0 * space::PAGE;
    let mut y = rect.y + 30.0;
    c.text_styled(title, x, y, typo::MEDIUM_LARGE.with(color::FOREGROUND).weight(FontWeight::Medium).max_width(w));
    y += 34.0;
    if !body.is_empty() {
        c.text_wrapped(body, x, y, w, 6, typo::MEDIUM.with(color::FOREGROUND));
    }
}

/// Rects of `n` equal side-by-side buttons along the bottom of a message box.
pub fn message_box_buttons(rect: Rect, n: usize) -> Vec<Rect> {
    let gap = 12.0;
    let n = n.max(1);
    let x0 = rect.x + space::PAGE;
    let w = (rect.w - 2.0 * space::PAGE - gap * (n as f32 - 1.0)) / n as f32;
    let y = rect.bottom() - 20.0 - size::BUTTON_HEIGHT;
    (0..n).map(|i| Rect::new(x0 + i as f32 * (w + gap), y, w, size::BUTTON_HEIGHT)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_value_round_trips_ends() {
        let r = Rect::new(10.0, 0.0, 200.0, 40.0);
        assert_eq!(slider_value(r, 0.0), 0.0);
        assert_eq!(slider_value(r, 400.0), 1.0);
        assert!((slider_value(r, 110.0) - 0.5).abs() < 0.01);
    }

    #[test]
    fn dots_cross_the_bar_in_order() {
        let a = progress_dots(300.0, 300.0);
        assert!(a[0].unwrap() > a[1].unwrap_or(f32::NEG_INFINITY));
        assert!(progress_dots(300.0, 2500.0).iter().all(|d| d.is_none()));
    }
}
