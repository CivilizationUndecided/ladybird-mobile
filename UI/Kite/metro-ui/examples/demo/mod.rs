//! A page showing every control and widget (shared by the `gallery`
//! example and the gallery test). Layers: the pivot's title and header
//! strip, one layer per section (the list section is a scroller of
//! slices), five progress dots, the app bar, the message box.

use std::time::Instant;

use metro_ui::{
    controls, glyph,
    theme::{color, layout, size, space, typo},
    AppBar, AppBarHit, Canvas, Cx, LayerId, MessageBox, Page, Phase, Pivot, ProgressDots, Purpose, Rect, Scroller, Switch, TextEvent,
    TextField, Touch,
};

const TOP: f32 = layout::CONTENT_TOP;
const ROWS: usize = 30;
const WIFI: Rect = Rect::new(18.0, 100.0, 324.0, 64.0);
const BT: Rect = Rect::new(18.0, 176.0, 324.0, 64.0);
const B_CONNECT: Rect = Rect::new(18.0, 256.0, 150.0, 44.0);
const B_CANCEL: Rect = Rect::new(186.0, 256.0, 150.0, 44.0);
const CHECK: Rect = Rect::new(0.0, 306.0, 170.0, 48.0);
const RADIO: Rect = Rect::new(170.0, 306.0, 190.0, 48.0);
const SLIDER: Rect = Rect::new(18.0, 384.0, 324.0, 40.0);
const PROGRESS: Rect = Rect::new(18.0, 440.0, 324.0, 10.0);
const FIELD: Rect = Rect::new(18.0, 130.0, 324.0, 40.0);
const B_MSG: Rect = Rect::new(18.0, 246.0, 200.0, 44.0);

pub struct Gallery {
    pivot: Pivot,
    bar: AppBar,
    controls_layer: Option<LayerId>,
    text_layer: Option<LayerId>,
    wifi: Switch,
    bt: Switch,
    check: bool,
    radio: usize,
    slider: f32,
    sliding: bool,
    pressed_button: Option<usize>,
    list: Scroller,
    pressed_row: Option<usize>,
    field: TextField,
    msg: Option<MessageBox>,
    dots: ProgressDots,
    pub show_dots: bool,
}

impl Gallery {
    pub fn new() -> Self {
        Gallery {
            pivot: Pivot::new("metro gallery", &["controls", "list", "text"]),
            bar: AppBar::new(&[(glyph::add, "add"), (glyph::refresh, "refresh"), (glyph::check, "done")], &["about", "settings"]),
            controls_layer: None,
            text_layer: None,
            wifi: Switch::new(true),
            bt: Switch::new(false),
            check: true,
            radio: 0,
            slider: 0.6,
            sliding: false,
            pressed_button: None,
            list: Scroller::new(),
            pressed_row: None,
            field: TextField::new("search", Purpose::Normal),
            msg: None,
            dots: ProgressDots::new(),
            show_dots: true,
        }
    }

    fn section_rect(cx: &Cx) -> Rect {
        Rect::new(0.0, TOP, cx.width, cx.height - TOP - size::APP_BAR)
    }

    /// Page rect -> controls/text layer coordinates.
    fn local(r: Rect) -> Rect {
        r.offset(0.0, -TOP)
    }

    fn pitch() -> f32 {
        controls::list_item_height(true)
    }

    fn paint_controls(&self, c: &mut Canvas, cx: &Cx) {
        let x = space::PAGE;
        let w = cx.width - 2.0 * space::PAGE;
        controls::toggle_row(c, WIFI, "Wi-Fi networking", self.wifi.on, self.wifi.t(cx.now), true);
        controls::toggle_row(c, BT, "Bluetooth", self.bt.on, self.bt.t(cx.now), true);
        controls::button(c, B_CONNECT, "connect", self.pressed_button == Some(0), true);
        controls::button(c, B_CANCEL, "cancel", self.pressed_button == Some(1), true);
        controls::checkbox(c, x, 318.0, self.check, false);
        c.text_styled("remember", x + 36.0, 330.0, typo::MEDIUM.with(color::FOREGROUND));
        for i in 0..2 {
            controls::radio(c, x + 180.0 + i as f32 * 72.0, 330.0, self.radio == i);
            c.text_styled(["a", "b"][i], x + 200.0 + i as f32 * 72.0, 330.0, typo::MEDIUM.with(color::FOREGROUND));
        }
        c.text_styled("Brightness", x, 372.0, typo::NORMAL.with(color::SUBTLE));
        controls::slider(c, SLIDER, self.slider, self.sliding);
        controls::progress(c, PROGRESS, self.slider);
        let mut y = 480.0;
        y += controls::list_item(c, x, y, w, "home-network", Some("connected"), true);
        controls::list_item(c, x, y, w, "cafe", Some("secured"), false);
    }

    fn paint_list(&self, c: &mut Canvas, area: Rect, cx: &Cx) {
        let pitch = Self::pitch();
        let first = (area.y / pitch).floor().max(0.0) as usize;
        let last = ((area.bottom() / pitch).ceil() as usize).min(ROWS);
        for i in first..last {
            let y = i as f32 * pitch;
            if self.pressed_row == Some(i) {
                c.fill_rect(Rect::new(0.0, y, cx.width, pitch), color::STATE_PRESSED);
            }
            controls::list_item(c, space::PAGE, y + 4.0, cx.width - 36.0, &format!("item {}", i + 1), Some("a subtitle in subtle grey"), i == 0);
        }
    }

    fn paint_text(&self, c: &mut Canvas) {
        c.text_styled("Search", space::PAGE, 116.0, typo::NORMAL.with(color::SUBTLE));
        self.field.paint(c, FIELD);
        controls::textbox(c, Rect::new(18.0, 186.0, 324.0, 40.0), "", "unfocused", false, false);
        controls::button(c, B_MSG, "message box", self.pressed_button == Some(2), true);
    }

    fn repaint(&self, cx: &mut Cx, layer: Option<LayerId>, page_rect: Rect) {
        if let Some(l) = layer {
            cx.invalidate(l, Some(Self::local(page_rect)));
        }
    }

    fn set_pressed_button(&mut self, p: Option<usize>, cx: &mut Cx) {
        if p == self.pressed_button {
            return;
        }
        for b in [self.pressed_button, p].into_iter().flatten() {
            match b {
                0 => self.repaint(cx, self.controls_layer, B_CONNECT),
                1 => self.repaint(cx, self.controls_layer, B_CANCEL),
                _ => self.repaint(cx, self.text_layer, B_MSG),
            }
        }
        self.pressed_button = p;
    }

    fn set_pressed_row(&mut self, p: Option<usize>, cx: &mut Cx) {
        if p == self.pressed_row {
            return;
        }
        let pitch = Self::pitch();
        for r in [self.pressed_row, p].into_iter().flatten() {
            self.list.invalidate(cx, Rect::new(0.0, r as f32 * pitch, cx.width, pitch));
        }
        self.pressed_row = p;
    }

    fn touch_section(&mut self, t: &Touch, cx: &mut Cx) {
        let layer = self.controls_layer;
        match self.pivot.selected() {
            0 => {
                if t.phase == Phase::Down && SLIDER.contains(t.x, t.y) {
                    self.sliding = true;
                }
                if self.sliding {
                    self.slider = controls::slider_value(SLIDER, t.x);
                    if matches!(t.phase, Phase::Up | Phase::Cancel) {
                        self.sliding = false;
                    }
                    self.repaint(cx, layer, SLIDER);
                    self.repaint(cx, layer, PROGRESS);
                    return;
                }
                let pressed = if t.is_press() { [B_CONNECT, B_CANCEL].iter().position(|b| b.contains(t.x, t.y)) } else { None };
                self.set_pressed_button(pressed, cx);
                if !t.is_tap() {
                    return;
                }
                let Some(l) = layer else { return };
                if WIFI.outset(4.0).contains(t.x, t.y) {
                    self.wifi.flip(cx, l, Self::local(WIFI));
                } else if BT.outset(4.0).contains(t.x, t.y) {
                    self.bt.flip(cx, l, Self::local(BT));
                } else if CHECK.contains(t.x, t.y) {
                    self.check = !self.check;
                    self.repaint(cx, layer, CHECK);
                } else if RADIO.contains(t.x, t.y) {
                    self.radio = if t.x < 252.0 { 0 } else { 1 };
                    self.repaint(cx, layer, RADIO);
                }
            }
            1 => {
                if self.list.touch(t, cx) {
                    self.set_pressed_row(None, cx);
                    return;
                }
                let row = (self.list.content_y(t.y, cx.now) / Self::pitch()).floor();
                let hit = (t.y >= TOP && row >= 0.0 && (row as usize) < ROWS).then_some(row as usize);
                self.set_pressed_row(if t.is_press() { hit } else { None }, cx);
                if let (true, Some(r)) = (t.is_tap(), hit) {
                    cx.push(Box::new(Detail(format!("item {}", r + 1))));
                }
            }
            _ => {
                let pressed = (t.is_press() && B_MSG.contains(t.x, t.y)).then_some(2);
                self.set_pressed_button(pressed, cx);
                if !t.is_tap() {
                    return;
                }
                if FIELD.contains(t.x, t.y) {
                    self.field.focus(FIELD, cx);
                } else {
                    self.field.blur(cx);
                    if B_MSG.contains(t.x, t.y) {
                        let mut m = MessageBox::new("Connect to home-network", "Type the password for this network.", &["done", "cancel"])
                            .with_field(TextField::new("password", Purpose::Password));
                        m.attach(cx);
                        self.msg = Some(m);
                    }
                }
                self.repaint(cx, self.text_layer, FIELD);
            }
        }
    }

    fn close_msg(&mut self, cx: &mut Cx) {
        if let Some(mut m) = self.msg.take() {
            m.close(cx);
        }
    }
}

impl Default for Gallery {
    fn default() -> Self {
        Self::new()
    }
}

impl Page for Gallery {
    fn init(&mut self, cx: &mut Cx) {
        self.pivot.attach(cx);
        let r = Self::section_rect(cx);
        let g0 = self.pivot.section(0);
        self.controls_layer = Some(cx.layer_in(g0, "controls", r, 0, metro_ui::Fill::Painted(Some(color::BACKGROUND))));
        if self.show_dots {
            self.dots.attach(cx, g0, Rect::new(18.0, 462.0, cx.width - 36.0, 4.0), 5);
        }
        self.list.attach(cx, self.pivot.section(1), r, 0);
        self.list.set_content_height(ROWS as f32 * Self::pitch() + 8.0);
        self.text_layer = Some(cx.layer_in(self.pivot.section(2), "text", r, 0, metro_ui::Fill::Painted(Some(color::BACKGROUND))));
        self.bar.attach(cx);
    }

    fn paint(&mut self, layer: LayerId, c: &mut Canvas, area: Rect, cx: &mut Cx) {
        if self.pivot.paint(layer, c) || self.bar.paint(layer, c, cx.width) {
            return;
        }
        if let Some(m) = &self.msg {
            if m.paint(layer, c, cx.width) {
                return;
            }
        }
        if Some(layer) == self.controls_layer {
            c.translated(0.0, -TOP, |c| self.paint_controls(c, cx));
        } else if Some(layer) == self.text_layer {
            c.translated(0.0, -TOP, |c| self.paint_text(c));
        } else if let Some(y0) = self.list.slice_origin(layer) {
            c.translated(0.0, -y0, |c| self.paint_list(c, area.offset(0.0, y0), cx));
        }
    }

    fn frame(&mut self, cx: &mut Cx) {
        self.pivot.frame(cx);
        self.list.frame(cx);
        self.bar.frame(cx);
        if self.pivot.selected() == 0 || self.pivot.animating(cx.now) {
            self.dots.frame(cx);
        }
        if let Some(l) = self.controls_layer {
            self.wifi.frame(cx, l, Self::local(WIFI));
            self.bt.frame(cx, l, Self::local(BT));
        }
        if let Some(m) = self.msg.as_mut() {
            m.frame(cx);
        }
    }

    fn touch(&mut self, t: &Touch, cx: &mut Cx) {
        if let Some(m) = self.msg.as_mut() {
            if m.touch(t, cx).is_some() {
                self.close_msg(cx);
            }
            return;
        }
        match self.bar.touch(t, cx) {
            Some(Some(AppBarHit::Button(0))) => cx.push(Box::new(Detail("new item".into()))),
            Some(_) => {}
            None => {
                if !self.sliding && self.pivot.touch(t, cx) {
                    self.set_pressed_button(None, cx);
                    self.set_pressed_row(None, cx);
                    return;
                }
                self.touch_section(t, cx);
            }
        }
    }

    fn text(&mut self, e: TextEvent, cx: &mut Cx) {
        if let Some(m) = self.msg.as_mut() {
            if m.text(&e, cx) == Some(true) {
                self.close_msg(cx);
            }
            return;
        }
        if let Some(enter) = self.field.apply(&e, FIELD, cx) {
            if enter {
                self.field.blur(cx);
            }
            self.repaint(cx, self.text_layer, FIELD);
        }
    }

    fn back(&mut self, cx: &mut Cx) -> bool {
        if self.msg.is_some() {
            self.close_msg(cx);
            return true;
        }
        if self.bar.expanded() {
            self.bar.set_expanded(false, cx);
            return true;
        }
        false
    }

    fn animating(&self, now: Instant) -> bool {
        self.pivot.animating(now)
            || self.bar.animating(now)
            || self.list.animating(now)
            || self.wifi.animating(now)
            || self.bt.animating(now)
            || self.msg.as_ref().is_some_and(|m| m.animating(now))
            || (self.dots.running() && self.pivot.selected() == 0)
    }
}

/// A sub-page (to show the page transitions): one full-window layer.
pub struct Detail(pub String);

impl Page for Detail {
    fn paint(&mut self, _layer: LayerId, c: &mut Canvas, _area: Rect, cx: &mut Cx) {
        metro_ui::page_header(c, "metro gallery", &self.0);
        c.text_wrapped(
            "A sub-page. Back (Escape from the nav bar) returns with the reverse transition.",
            space::PAGE,
            TOP + 10.0,
            cx.width - 36.0,
            4,
            typo::MEDIUM.with(color::SUBTLE),
        );
    }
}
