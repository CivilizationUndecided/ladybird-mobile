//! Bookmarks, history and downloads: one Metro pivot, each section a list.
//! A tap opens a page (or acts on a download); a hold offers to remove it.

use std::time::{Duration, Instant};

use metro_ui::{
    theme::{color, layout, space, typo},
    Canvas, Cx, LayerId, MessageBox, Page, Phase, Pivot, Rect, Scroller, Touch,
};

use crate::{
    ffi::{self, DownloadAction, DownloadStatus},
    settings::{apply_library_event, SharedRef},
    store,
};

pub const SECTIONS: [&str; 3] = ["bookmarks", "history", "downloads"];
pub const BOOKMARKS: usize = 0;
pub const HISTORY: usize = 1;
pub const DOWNLOADS: usize = 2;

const TOP: f32 = layout::CONTENT_TOP;
const ROW_H: f32 = 64.0;
const HEADER_H: f32 = 52.0;
const HOLD: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
enum Row {
    Header(String),
    /// `index` into the section's entries (history: into `History::entries`; downloads: the download id).
    Item { index: usize, id: u64, title: String, sub: String },
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Header(_) => HEADER_H,
            Row::Item { .. } => ROW_H,
        }
    }
}

/// What a message box is about.
#[derive(Debug, Clone, Copy)]
enum Ask {
    RemoveBookmark(usize),
    RemoveVisit(usize),
    Download(u64),
}

pub struct Library {
    shared: SharedRef,
    pivot: Pivot,
    lists: Vec<Scroller>,
    rows: Vec<Vec<Row>>,
    pressed: Option<(usize, usize)>,
    down_at: Option<Instant>,
    msg: Option<(MessageBox, Ask, Vec<&'static str>)>,
}

fn size_label(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{bytes} B")
    }
}

fn download_line(d: &ffi::Download) -> String {
    let progress = match d.total {
        Some(t) if t > 0 => format!("{} of {}", size_label(d.done), size_label(t)),
        _ => size_label(d.done),
    };
    match d.status {
        DownloadStatus::InProgress => match d.total {
            Some(t) if t > 0 => format!("downloading · {}% · {progress}", d.done * 100 / t),
            _ => format!("downloading · {progress}"),
        },
        DownloadStatus::Paused => format!("paused · {progress}"),
        DownloadStatus::Completed => format!("done · {}", size_label(d.total.unwrap_or(d.done))),
        DownloadStatus::Canceled => "canceled".into(),
        DownloadStatus::Failed if !d.error.is_empty() => format!("failed: {}", d.error),
        DownloadStatus::Failed => "failed".into(),
    }
}

fn is_image(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".webp", ".gif"].iter().any(|e| p.ends_with(e))
}

impl Library {
    pub fn new(shared: SharedRef, section: usize) -> Self {
        let mut l = Library {
            shared,
            pivot: Pivot::new("browser", &SECTIONS).with_selected(section.min(SECTIONS.len() - 1)),
            lists: SECTIONS.iter().map(|_| Scroller::new()).collect(),
            rows: vec![Vec::new(); SECTIONS.len()],
            pressed: None,
            down_at: None,
            msg: None,
        };
        l.build_rows();
        l
    }

    fn build_rows(&mut self) {
        let shared = self.shared.borrow();
        self.rows[BOOKMARKS] = shared
            .bookmarks
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| Row::Item { index: i, id: 0, title: e.label().to_owned(), sub: store::host(&e.url).to_owned() })
            .collect();
        let now = store::now();
        let mut history = Vec::new();
        let mut last_day = String::new();
        for (i, e) in shared.history.entries.iter().enumerate().rev() {
            let day = store::day_label(e.time, now);
            if day != last_day {
                history.push(Row::Header(day.clone()));
                last_day = day;
            }
            history.push(Row::Item { index: i, id: 0, title: e.label().to_owned(), sub: store::host(&e.url).to_owned() });
        }
        self.rows[HISTORY] = history;
        self.rows[DOWNLOADS] = shared
            .downloads
            .values()
            .rev()
            .map(|d| {
                let name = d.destination.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(&d.url).to_owned();
                Row::Item { index: 0, id: d.id, title: name, sub: download_line(d) }
            })
            .collect();
    }

    fn content_height(&self, section: usize) -> f32 {
        self.rows[section].iter().map(Row::height).sum::<f32>() + 24.0
    }

    /// Rebuild the lists and repaint them (the data changed).
    fn refresh(&mut self, cx: &mut Cx) {
        self.build_rows();
        for (i, l) in self.lists.iter_mut().enumerate() {
            let h = self.rows[i].iter().map(Row::height).sum::<f32>() + 24.0;
            l.set_content_height(h);
            l.invalidate_all(cx);
        }
    }

    fn row_at(&self, section: usize, content_y: f32) -> Option<(usize, Row)> {
        let mut y = 0.0;
        for (i, r) in self.rows[section].iter().enumerate() {
            if content_y >= y && content_y < y + r.height() {
                return Some((i, r.clone()));
            }
            y += r.height();
        }
        None
    }

    fn row_y(&self, section: usize, index: usize) -> f32 {
        self.rows[section].iter().take(index).map(Row::height).sum()
    }

    fn open(&mut self, url: String, cx: &mut Cx) {
        self.shared.borrow_mut().open_url = Some(url);
        cx.pop();
    }

    fn ask(&mut self, ask: Ask, title: &str, body: &str, buttons: Vec<&'static str>, cx: &mut Cx) {
        let mut m = MessageBox::new(title, body, &buttons);
        m.attach(cx);
        self.msg = Some((m, ask, buttons));
    }

    fn tap(&mut self, section: usize, row: Row, cx: &mut Cx) {
        let Row::Item { index, id, .. } = row else { return };
        match section {
            BOOKMARKS => {
                let url = self.shared.borrow().bookmarks.entries.get(index).map(|e| e.url.clone());
                if let Some(url) = url {
                    self.open(url, cx);
                }
            }
            HISTORY => {
                let url = self.shared.borrow().history.entries.get(index).map(|e| e.url.clone());
                if let Some(url) = url {
                    self.open(url, cx);
                }
            }
            _ => {
                let Some(d) = self.shared.borrow().downloads.get(&id).cloned() else { return };
                let name = d.destination.rsplit('/').next().unwrap_or("").to_owned();
                let (body, buttons): (String, Vec<&'static str>) = match d.status {
                    DownloadStatus::InProgress => (download_line(&d), vec!["pause", "cancel", "close"]),
                    DownloadStatus::Paused => (download_line(&d), vec!["resume", "cancel", "close"]),
                    DownloadStatus::Completed if is_image(&d.destination) => (format!("Saved in {}", d.destination), vec!["open in pictures", "close"]),
                    DownloadStatus::Completed => (format!("Saved in {}", d.destination), vec!["close"]),
                    _ => (download_line(&d), vec!["clear finished", "close"]),
                };
                self.ask(Ask::Download(id), &name, &body, buttons, cx);
            }
        }
    }

    fn hold(&mut self, section: usize, row: Row, cx: &mut Cx) {
        let Row::Item { index, title, .. } = row else { return };
        match section {
            BOOKMARKS => self.ask(Ask::RemoveBookmark(index), "remove bookmark", &title, vec!["remove", "cancel"], cx),
            HISTORY => self.ask(Ask::RemoveVisit(index), "remove from history", &title, vec!["remove", "cancel"], cx),
            _ => self.tap(section, Row::Item { index, id: 0, title, sub: String::new() }, cx),
        }
    }

    fn answer(&mut self, ask: Ask, button: &str, cx: &mut Cx) {
        match (ask, button) {
            (Ask::RemoveBookmark(i), "remove") => self.shared.borrow_mut().bookmarks.remove(i),
            (Ask::RemoveVisit(i), "remove") => self.shared.borrow_mut().history.remove(i),
            (Ask::Download(id), "pause") => ffi::download(id, DownloadAction::Pause),
            (Ask::Download(id), "resume") => ffi::download(id, DownloadAction::Resume),
            (Ask::Download(id), "cancel") => ffi::download(id, DownloadAction::Cancel),
            (Ask::Download(_), "clear finished") => ffi::prune_downloads(),
            (Ask::Download(id), "open in pictures") => {
                if let Some(path) = self.shared.borrow().downloads.get(&id).map(|d| d.destination.clone()) {
                    let _ = std::process::Command::new("kite-pictures").arg(path).spawn();
                }
            }
            _ => {}
        }
        self.refresh(cx);
    }

    fn paint_list(&self, section: usize, c: &mut Canvas, from: f32, to: f32, width: f32) {
        let rows = &self.rows[section];
        if rows.is_empty() {
            let text = match section {
                BOOKMARKS => "No bookmarks yet. Add the page you're on from the … menu.",
                HISTORY => "No history yet.",
                _ => "No downloads.",
            };
            c.text_wrapped(text, space::PAGE, 24.0, width - 2.0 * space::PAGE, 3, typo::MEDIUM.with(color::SUBTLE));
            return;
        }
        let mut y = 0.0;
        for (i, r) in rows.iter().enumerate() {
            let h = r.height();
            if y + h >= from && y <= to {
                match r {
                    Row::Header(text) => {
                        c.text_styled(text, space::PAGE, y + HEADER_H / 2.0 + 6.0, typo::LARGE.with(color::FOREGROUND));
                    }
                    Row::Item { title, sub, .. } => {
                        if self.pressed == Some((section, i)) {
                            c.fill_rect(Rect::new(0.0, y, width, h), color::STATE_PRESSED);
                        }
                        let w = width - 2.0 * space::PAGE;
                        c.text_styled(title, space::PAGE, y + 22.0, typo::MEDIUM_LARGE.with(color::FOREGROUND).max_width(w));
                        c.text_styled(sub, space::PAGE, y + 46.0, typo::NORMAL.with(color::SUBTLE).max_width(w));
                    }
                }
            }
            y += h;
        }
    }

    fn set_pressed(&mut self, pressed: Option<(usize, usize)>, cx: &mut Cx) {
        if pressed == self.pressed {
            return;
        }
        let w = cx.width;
        for (sec, i) in [self.pressed, pressed].into_iter().flatten() {
            let y = self.row_y(sec, i);
            self.lists[sec].invalidate(cx, Rect::new(0.0, y, w, ROW_H));
        }
        self.pressed = pressed;
    }
}

impl Page for Library {
    fn init(&mut self, cx: &mut Cx) {
        self.pivot.attach(cx);
        let view = Rect::new(0.0, TOP, cx.width, cx.height - TOP);
        for i in 0..SECTIONS.len() {
            let h = self.content_height(i);
            let group = self.pivot.section(i);
            self.lists[i].attach(cx, group, view, 0);
            self.lists[i].set_content_height(h);
        }
        if let Some((m, _, _)) = self.msg.as_mut() {
            m.attach(cx);
        }
    }

    fn paint(&mut self, layer: LayerId, c: &mut Canvas, area: Rect, cx: &mut Cx) {
        if self.pivot.paint(layer, c) {
            return;
        }
        if let Some((m, _, _)) = &self.msg {
            if m.paint(layer, c, cx.width) {
                return;
            }
        }
        for i in 0..SECTIONS.len() {
            if let Some(y0) = self.lists[i].slice_origin(layer) {
                let w = cx.width;
                c.translated(0.0, -y0, |c| self.paint_list(i, c, y0 + area.y, y0 + area.bottom(), w));
                return;
            }
        }
    }

    fn frame(&mut self, cx: &mut Cx) {
        self.pivot.frame(cx);
        for l in &mut self.lists {
            l.frame(cx);
        }
        if let Some((m, _, _)) = self.msg.as_mut() {
            m.frame(cx);
        }
    }

    fn animating(&self, now: Instant) -> bool {
        self.pivot.animating(now) || self.lists.iter().any(|l| l.animating(now)) || self.msg.as_ref().is_some_and(|(m, _, _)| m.animating(now))
    }

    fn touch(&mut self, t: &Touch, cx: &mut Cx) {
        if let Some((m, _, _)) = self.msg.as_mut() {
            if let Some(button) = m.touch(t, cx) {
                if let Some((mut m, ask, buttons)) = self.msg.take() {
                    m.close(cx);
                    if let Some(label) = buttons.get(button) {
                        self.answer(ask, label, cx);
                    }
                }
            }
            return;
        }
        let sel = self.pivot.selected();
        if self.pivot.touch(t, cx) || self.lists[sel].touch(t, cx) {
            self.set_pressed(None, cx);
            self.down_at = None;
            return;
        }
        if t.start_y < TOP {
            return;
        }
        let y = self.lists[sel].content_y(t.y, cx.now);
        let hit = self.row_at(sel, y).filter(|(_, r)| matches!(r, Row::Item { .. }));
        match t.phase {
            Phase::Down => {
                self.down_at = Some(t.time);
                self.set_pressed(hit.as_ref().map(|(i, _)| (sel, *i)), cx);
            }
            Phase::Up => {
                self.set_pressed(None, cx);
                let held = self.down_at.take().is_some_and(|d| t.time.duration_since(d) >= HOLD);
                if let (true, Some((_, row))) = (t.is_tap(), hit) {
                    if held {
                        self.hold(sel, row, cx);
                    } else {
                        self.tap(sel, row, cx);
                    }
                }
            }
            Phase::Cancel => {
                self.set_pressed(None, cx);
                self.down_at = None;
            }
            Phase::Move => {}
        }
    }

    fn back(&mut self, cx: &mut Cx) -> bool {
        if let Some((mut m, _, _)) = self.msg.take() {
            m.close(cx);
            return true;
        }
        false
    }

    /// Bridge events while the library is on top: history and downloads update it, the rest wait for the browser.
    fn wake(&mut self, cx: &mut Cx) {
        // A link from elsewhere (search, another app): back to the page, which opens it.
        if let Some(url) = crate::instance::take_requests().pop() {
            self.shared.borrow_mut().open_url = Some(url);
            cx.pop();
        }
        let mut changed = false;
        while let Some(event) = ffi::next_event() {
            match apply_library_event(&self.shared, event) {
                None => changed = true,
                Some(other) => self.shared.borrow_mut().pending.push_back(other),
            }
        }
        if changed {
            self.refresh(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_lines() {
        let d = ffi::Download {
            id: 1,
            status: DownloadStatus::InProgress,
            done: 1_500_000,
            total: Some(3_000_000),
            url: "https://x/y.zip".into(),
            destination: "/home/a/Downloads/y.zip".into(),
            error: String::new(),
        };
        assert_eq!(download_line(&d), "downloading · 50% · 1.5 MB of 3.0 MB");
        assert_eq!(download_line(&ffi::Download { status: DownloadStatus::Completed, ..d.clone() }), "done · 3.0 MB");
        assert!(is_image("/a/b.JPG"));
    }

    /// Each section rendered (`BROWSER_SNAPSHOT_DIR` saves them).
    #[test]
    fn snapshots() {
        let shared = SharedRef::default();
        {
            let mut s = shared.borrow_mut();
            s.history.in_memory = true;
            s.bookmarks.in_memory = true;
            let now = store::now();
            s.history.visit("https://en.wikipedia.org/wiki/Coccinellidae", "Coccinellidae - Wikipedia", now - 90_000);
            s.history.visit("https://news.ycombinator.com/", "Hacker News", now - 3_600);
            s.history.visit("https://www.bbc.com/news", "Home - BBC News", now - 60);
            s.bookmarks.toggle("https://duckduckgo.com/", "DuckDuckGo");
            s.bookmarks.toggle("https://en.wikipedia.org/wiki/Main_Page", "Wikipedia, the free encyclopedia");
            s.downloads.insert(
                7,
                ffi::Download {
                    id: 7,
                    status: DownloadStatus::InProgress,
                    done: 4_200_000,
                    total: Some(9_800_000),
                    url: "https://example.com/manual.pdf".into(),
                    destination: "/home/alarm/Downloads/manual.pdf".into(),
                    error: String::new(),
                },
            );
        }
        let dir = std::env::var("BROWSER_SNAPSHOT_DIR").ok();
        for (i, name) in SECTIONS.iter().enumerate() {
            let mut h = metro_ui::Harness::new(Box::new(Library::new(shared.clone(), i)));
            h.frame();
            if let Some(d) = &dir {
                h.save(&format!("{d}/library-{name}.png"));
            }
        }
    }
}
