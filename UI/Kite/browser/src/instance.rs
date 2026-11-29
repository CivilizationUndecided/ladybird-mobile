//! One browser at a time. The first launch listens on an abstract socket
//! (it goes away with the process, so it is never stale); a later launch
//! hands it its URL and ends before showing anything. kite brings the
//! running browser to the front.

use std::{
    io::{BufRead, BufReader, Write},
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixListener, UnixStream},
    },
    sync::Mutex,
};

/// URLs handed over by later launches, for whichever page is on top to open.
static REQUESTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn name() -> String {
    // One per user session.
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| std::env::var("USER").unwrap_or_default());
    format!("kite-browser:{runtime}")
}

pub enum Instance {
    /// We are the browser: requests arrive on this.
    First(UnixListener),
    /// Another browser took the URL.
    Handed,
}

pub fn claim(url: Option<&str>) -> Instance {
    let Ok(addr) = SocketAddr::from_abstract_name(name().as_bytes()) else {
        return Instance::Handed;
    };
    if let Ok(listener) = UnixListener::bind_addr(&addr) {
        return Instance::First(listener);
    }
    if let Ok(mut stream) = UnixStream::connect_addr(&addr) {
        let _ = writeln!(stream, "{}", url.unwrap_or(""));
        return Instance::Handed;
    }
    // Bound by someone but not answering: run anyway (the Hub hands over URLs as well).
    match UnixListener::bind_addr(&addr) {
        Ok(listener) => Instance::First(listener),
        Err(_) => Instance::Handed,
    }
}

/// Take requests from later launches on a thread of their own; `wake` runs after each.
pub fn serve(listener: UnixListener, wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(stream).read_line(&mut line).is_ok() {
                let url = line.trim().to_owned();
                if !url.is_empty() {
                    if let Ok(mut r) = REQUESTS.lock() {
                        r.push(url);
                    }
                }
                wake();
            }
        }
    });
}

/// URLs to open (handed over since the last call).
pub fn take_requests() -> Vec<String> {
    REQUESTS.lock().map(|mut r| std::mem::take(&mut *r)).unwrap_or_default()
}
