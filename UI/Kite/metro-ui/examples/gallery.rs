//! `cargo run --example gallery`: every Metro control in a window.
//! `METRO_STATS=1` logs what each frame paints.
mod demo;

fn main() {
    metro_ui::run("metro-gallery", "Metro gallery", |_| Box::new(demo::Gallery::new()));
}
