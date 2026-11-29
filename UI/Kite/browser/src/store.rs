//! What the browser keeps of its own: history and bookmarks, as small JSON
//! files in ~/.local/share/kite-browser/. (The engine keeps cookies, caches
//! and settings.)

use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};

/// History keeps this many visits (the oldest go first).
const HISTORY_MAX: usize = 3000;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub url: String,
    pub title: String,
    /// Seconds since the epoch.
    pub time: i64,
}

impl Entry {
    /// The title, or the address when there is none.
    pub fn label(&self) -> &str {
        if self.title.trim().is_empty() {
            &self.url
        } else {
            &self.title
        }
    }

    fn to_json(&self) -> Value {
        json!({ "url": self.url, "title": self.title, "time": self.time })
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Entry {
            url: v.get("url")?.as_str()?.to_owned(),
            title: v.get("title").and_then(Value::as_str).unwrap_or("").to_owned(),
            time: v.get("time").and_then(Value::as_i64).unwrap_or(0),
        })
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    base.join("kite-browser")
}

fn load(name: &str) -> Vec<Entry> {
    let Ok(text) = fs::read_to_string(dir().join(name)) else { return Vec::new() };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&text) else { return Vec::new() };
    items.iter().filter_map(Entry::from_json).collect()
}

fn save(name: &str, entries: &[Entry]) {
    let dir = dir();
    let _ = fs::create_dir_all(&dir);
    let text = Value::Array(entries.iter().map(Entry::to_json).collect()).to_string();
    let tmp = dir.join(format!("{name}.tmp"));
    if fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(&tmp, dir.join(name));
    }
}

/// Pages visited, newest last.
#[derive(Debug, Default)]
pub struct History {
    pub entries: Vec<Entry>,
    /// Not saved (tests).
    pub in_memory: bool,
}

impl History {
    pub fn load() -> Self {
        History { entries: load("history.json"), in_memory: false }
    }

    fn save(&self) {
        if !self.in_memory {
            save("history.json", &self.entries);
        }
    }

    /// A visit. Internal pages are not history; reloading the newest page is not a new visit.
    pub fn visit(&mut self, url: &str, title: &str, time: i64) {
        if url.starts_with("about:") || url.starts_with("data:") || url.is_empty() {
            return;
        }
        if let Some(last) = self.entries.last_mut() {
            if last.url == url {
                last.time = time;
                if !title.is_empty() {
                    last.title = title.to_owned();
                }
                self.save();
                return;
            }
        }
        self.entries.push(Entry { url: url.to_owned(), title: title.to_owned(), time });
        if self.entries.len() > HISTORY_MAX {
            let extra = self.entries.len() - HISTORY_MAX;
            self.entries.drain(..extra);
        }
        self.save();
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(e) = self.entries.iter_mut().rev().find(|e| e.url == url) {
            if e.title != title {
                e.title = title.to_owned();
                self.save();
            }
        }
    }

    /// Remove the visit at `index` (into `entries`).
    pub fn remove(&mut self, index: usize) {
        if index < self.entries.len() {
            self.entries.remove(index);
            self.save();
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.save();
    }
}

/// Saved pages, newest first.
#[derive(Debug, Default)]
pub struct Bookmarks {
    pub entries: Vec<Entry>,
    pub in_memory: bool,
}

impl Bookmarks {
    pub fn load() -> Self {
        Bookmarks { entries: load("bookmarks.json"), in_memory: false }
    }

    fn save(&self) {
        if !self.in_memory {
            save("bookmarks.json", &self.entries);
        }
    }

    pub fn contains(&self, url: &str) -> bool {
        self.entries.iter().any(|e| e.url == url)
    }

    /// Bookmark `url`, or remove its bookmark. Returns whether it is bookmarked now.
    pub fn toggle(&mut self, url: &str, title: &str) -> bool {
        if let Some(i) = self.entries.iter().position(|e| e.url == url) {
            self.entries.remove(i);
            self.save();
            return false;
        }
        self.entries.insert(0, Entry { url: url.to_owned(), title: title.to_owned(), time: now() });
        self.save();
        true
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.entries.len() {
            self.entries.remove(index);
            self.save();
        }
    }
}

/// "today", "yesterday", "monday", or "november 24" for older days, as history's group headers.
pub fn day_label(time: i64, now: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let (Some(t), Some(n)) = (Local.timestamp_opt(time, 0).single(), Local.timestamp_opt(now, 0).single()) else {
        return String::new();
    };
    let days = n.date_naive().signed_duration_since(t.date_naive()).num_days();
    match days {
        0 => "today".into(),
        1 => "yesterday".into(),
        2..=6 => t.format("%A").to_string().to_lowercase(),
        _ if t.year() == n.year() => t.format("%B %-d").to_string().to_lowercase(),
        _ => t.format("%B %-d, %Y").to_string().to_lowercase(),
    }
}

/// The host of a URL, without "www.", for a row's second line.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_visits() {
        let mut h = History { in_memory: true, ..Default::default() };
        h.visit("https://a.org/", "", 10);
        h.visit("https://a.org/", "A", 20);
        h.visit("about:blank", "", 30);
        h.visit("https://b.org/x", "B", 40);
        assert_eq!(h.entries.len(), 2);
        assert_eq!(h.entries[0], Entry { url: "https://a.org/".into(), title: "A".into(), time: 20 });
        h.set_title("https://b.org/x", "Bee");
        assert_eq!(h.entries[1].label(), "Bee");
        h.remove(0);
        assert_eq!(h.entries.len(), 1);
    }

    #[test]
    fn bookmarks_toggle() {
        let mut b = Bookmarks { in_memory: true, ..Default::default() };
        assert!(b.toggle("https://a.org/", "A"));
        assert!(b.toggle("https://b.org/", "B"));
        assert_eq!(b.entries[0].url, "https://b.org/");
        assert!(!b.toggle("https://a.org/", "A"));
        assert!(!b.contains("https://a.org/"));
    }

    #[test]
    fn labels() {
        assert_eq!(host("https://www.example.com/a?b"), "example.com");
        let now = 1_764_000_000;
        assert_eq!(day_label(now - 60, now), "today");
        assert_eq!(day_label(now - 86_400, now), "yesterday");
        assert!(!day_label(now - 40 * 86_400, now).is_empty());
    }
}
