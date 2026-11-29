//! kite-browser: a Metro web browser for the kite phone shell, on the Ladybird engine.
//!
//!   kite-browser [url]
//!
//! The UI is a metro-ui page; Ladybird (the Hub, WebContent and the other helper processes) runs behind
//! libladybird-bridge. Lives in Ladybird's prefix: /opt/ladybird/bin/kite-browser.

mod browser;
mod ffi;
mod instance;
mod library;
mod store;
mod scroll;
mod settings;

fn main() {
    browser::note_process_start();
    let args: Vec<String> = std::env::args().collect();
    let url = args.iter().skip(1).find(|a| !a.starts_with('-')).cloned();
    let program = args.first().cloned().unwrap_or_else(|| "kite-browser".to_owned());
    // A browser is running already: it gets the URL, and this launch ends before showing a window.
    let listener = match instance::claim(url.as_deref()) {
        instance::Instance::First(listener) => listener,
        instance::Instance::Handed => return,
    };
    // The Hub gets the URL too: when a browser is already running, it hands the URL to that one and this launch ends.
    let mut hub_args = vec![program];
    // A phone: sites send their mobile pages to a mobile user agent (Wikipedia, for one, only then).
    hub_args.extend(["--user-agent-preset".to_owned(), "Chrome Android Mobile".to_owned()]);
    // Pages are painted on the GPU in a layout kite can import, and shown as they are. KITE_BROWSER_SHM=1 copies frames
    // into shared memory instead (slower; for comparison).
    if std::env::var_os("KITE_BROWSER_SHM").is_none() {
        let modifiers = metro_ui::dmabuf::dmabuf_modifiers(metro_ui::dmabuf::DRM_FORMAT_ARGB8888);
        eprintln!("kite-browser: dma-buf modifiers from the compositor: {modifiers:x?}");
        ffi::set_presentation_modifiers(&modifiers);
    }
    hub_args.extend(url.clone());
    // The engine's processes (started below, from this thread) inherit this: the scheduler puts their busy threads
    // (page JavaScript, layout, the Compositor) on the phone's fast cores instead of leaving them on the slow ones.
    if let Err(err) = metro_ui::set_uclamp_min(512) {
        eprintln!("kite-browser: no CPU boost for the engine: {err}");
    }
    metro_ui::run("kite-browser", "Browser", move |waker| {
        let wake_requests = waker.clone();
        instance::serve(listener, move || wake_requests.wake());
        // The window shows at once; the engine starts meanwhile, and the page asks for its view once it is up.
        std::thread::spawn(move || {
            let wake = waker.clone();
            match ffi::start(&hub_args, Box::new(move || wake.wake())) {
                ffi::Started::Running => {
                    ffi::set_engine_up();
                    waker.wake();
                }
                ffi::Started::HandedOff => std::process::exit(0),
                ffi::Started::Failed => {
                    eprintln!("kite-browser: could not start Ladybird");
                    std::process::exit(1);
                }
            }
        });
        Box::new(browser::Browser::new(url))
    });
    ffi::quit();
}
