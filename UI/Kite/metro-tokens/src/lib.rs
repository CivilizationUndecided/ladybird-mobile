//! The kite Metro look as plain numbers: colours, the accent palette, type
//! ramp, spacing, the start-screen tile grid and motion. No dependencies, so
//! the shell (tiny-skia `Color` wrapper in `kite::ui::theme`), the Rust apps
//! and the camera can all share one source of truth.
//!
//! Principles (see METRO.md in the kite repo for the full spec):
//! typography first, flat colour, square corners, no shadows or gradients,
//! content edge-to-edge, motion that is fast and directional.
//!
//! All lengths are logical pixels (dp, 360 x 800 design), durations in ms,
//! colours `0xRRGGBB` unless the name says otherwise.

/// `0xRRGGBB`.
pub type Rgb = u32;

/// Split `0xRRGGBB` into bytes.
pub const fn rgb(c: Rgb) -> (u8, u8, u8) {
    ((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Dark theme colours (the only theme for now).
pub mod color {
    use super::Rgb;

    /// Page background: pure black (OLED-friendly, the Metro dark theme).
    pub const BACKGROUND: Rgb = 0x000000;
    /// Primary text and glyphs.
    pub const FOREGROUND: Rgb = 0xffffff;
    /// Secondary text: subtitles, captions, inactive pivot headers' neighbours.
    pub const SUBTLE: Rgb = 0x999999;
    /// Disabled text and inactive pivot headers.
    pub const DISABLED: Rgb = 0x666666;
    /// Chrome: app bar, message boxes, action-centre background, nav bar.
    pub const CHROME: Rgb = 0x1f1f1f;
    /// Raised chrome: keyboard keys, PIN pad keys, off quick-action tiles.
    pub const CHROME_HIGH: Rgb = 0x2b2b2b;
    /// Tracks of sliders and progress bars, unfilled.
    pub const TRACK: Rgb = 0x333333;
    /// Borders of buttons, toggles, checkboxes (2 dp).
    pub const BORDER: Rgb = 0xffffff;
    /// Text box, unfocused: fill and text.
    pub const TEXTBOX: Rgb = 0xbfbfbf;
    pub const TEXTBOX_TEXT: Rgb = 0x000000;
    /// Text box, focused: white fill, accent 2 dp border, black text.
    pub const TEXTBOX_FOCUSED: Rgb = 0xffffff;
    /// Destructive / error.
    pub const ERROR: Rgb = 0xe51400;
    /// Dim layer behind message boxes: black at this alpha (0-255).
    pub const SCRIM_ALPHA: u8 = 0x99;
}

/// An accent colour the user can pick (Settings > start + theme).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accent {
    /// Settings value and display name (lowercase, as Metro labels are).
    pub name: &'static str,
    pub rgb: Rgb,
}

const fn a(name: &'static str, rgb: Rgb) -> Accent {
    Accent { name, rgb }
}

/// The palette, in the order a picker shows it (5 per row).
pub const ACCENTS: [Accent; 20] = [
    a("lime", 0xa4c400),
    a("green", 0x60a917),
    a("emerald", 0x008a00),
    a("teal", 0x00aba9),
    a("cyan", 0x1ba1e2),
    a("cobalt", 0x0050ef),
    a("indigo", 0x6a00ff),
    a("violet", 0xaa00ff),
    a("pink", 0xf472d0),
    a("magenta", 0xd80073),
    a("crimson", 0xa20025),
    a("red", 0xe51400),
    a("orange", 0xfa6800),
    a("amber", 0xf0a30a),
    a("yellow", 0xe3c800),
    a("brown", 0x825a2c),
    a("olive", 0x6d8764),
    a("steel", 0x647687),
    a("mauve", 0x76608a),
    a("taupe", 0x87794e),
];

/// Accent used when the setting is missing or unknown.
pub const DEFAULT_ACCENT: Accent = ACCENTS[5]; // cobalt

/// Look up an accent by name, or parse `#rrggbb` / `rrggbb`.
pub fn accent_by_name(value: &str) -> Option<Rgb> {
    let v = value.trim();
    if let Some(acc) = ACCENTS.iter().find(|acc| acc.name.eq_ignore_ascii_case(v)) {
        return Some(acc.rgb);
    }
    let hex = v.strip_prefix('#').unwrap_or(v);
    (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
}

/// Text colour that reads on top of `bg` (Metro puts white on every accent;
/// this only flips to black for very light custom colours).
pub fn on_color(bg: Rgb) -> Rgb {
    let (r, g, b) = rgb(bg);
    let luma = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
    if luma > 200.0 {
        0x000000
    } else {
        0xffffff
    }
}

/// Font weight of a type-ramp step. Light is the signature Metro weight for
/// anything large.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Light,
    Regular,
    Medium,
    Bold,
}

/// One step of the type ramp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Type {
    pub size: f32,
    pub weight: Weight,
    /// Baseline-to-baseline for wrapped text.
    pub line_height: f32,
}

const fn t(size: f32, weight: Weight, line_height: f32) -> Type {
    Type { size, weight, line_height }
}

/// The type ramp. Headers are lowercase, the app title is UPPERCASE.
pub mod typo {
    use super::{t, Type, Weight::*};

    /// Lock-screen clock.
    pub const CLOCK: Type = t(80.0, Light, 88.0);
    /// Panorama / hub title that runs off the right edge.
    pub const PANORAMA: Type = t(64.0, Light, 72.0);
    /// Pivot item header and page title ("wi-fi", "settings"). Lowercase.
    pub const HEADER: Type = t(38.0, Light, 46.0);
    /// Large numbers, sub-page headers.
    pub const EXTRA_LARGE: Type = t(30.0, Light, 36.0);
    /// List item titles in big lists (settings categories, app list).
    pub const LARGE: Type = t(22.0, Light, 28.0);
    /// List item titles, message box titles.
    pub const MEDIUM_LARGE: Type = t(19.0, Regular, 24.0);
    /// Body text where emphasis is needed.
    pub const MEDIUM: Type = t(16.0, Regular, 21.0);
    /// Default body text, subtitles (SUBTLE colour).
    pub const NORMAL: Type = t(14.0, Regular, 19.0);
    /// Captions, tile labels, status bar.
    pub const SMALL: Type = t(12.0, Regular, 16.0);
    /// App title above a pivot: UPPERCASE, a little tracking.
    pub const APP_TITLE: Type = t(13.0, Medium, 16.0);
    /// Group-header letter in the app list (lowercase, inside an accent square).
    pub const JUMP_LETTER: Type = t(26.0, Light, 30.0);
    /// Tile label at the bottom-left of medium and wide tiles.
    pub const TILE_LABEL: Type = t(11.0, Regular, 14.0);
}

/// Spacing.
pub mod space {
    /// Left/right margin of every page's content.
    pub const PAGE: f32 = 18.0;
    /// Gap between stacked list items / controls.
    pub const ITEM: f32 = 14.0;
    /// Gap between sections.
    pub const SECTION: f32 = 28.0;
    /// Minimum touch target.
    pub const TOUCH: f32 = 44.0;
    /// Border width of buttons, toggles, checkboxes, focused text boxes.
    pub const BORDER: f32 = 2.0;
}

/// Standard control sizes.
pub mod size {
    pub const BUTTON_HEIGHT: f32 = 44.0;
    pub const TEXTBOX_HEIGHT: f32 = 40.0;
    /// Toggle switch track.
    pub const TOGGLE_W: f32 = 52.0;
    pub const TOGGLE_H: f32 = 22.0;
    /// Toggle switch thumb: a solid bar.
    pub const TOGGLE_THUMB_W: f32 = 12.0;
    pub const CHECKBOX: f32 = 24.0;
    /// Slider: track thickness and the bar-shaped thumb.
    pub const SLIDER_TRACK: f32 = 8.0;
    pub const SLIDER_THUMB_W: f32 = 10.0;
    pub const SLIDER_THUMB_H: f32 = 26.0;
    /// Determinate progress bar thickness.
    pub const PROGRESS: f32 = 4.0;
    /// Indeterminate progress: dot side, number of dots.
    pub const PROGRESS_DOT: f32 = 4.0;
    pub const PROGRESS_DOTS: usize = 5;
    /// App bar: height and its round icon buttons (2 dp circle outline).
    pub const APP_BAR: f32 = 56.0;
    pub const APP_BAR_BUTTON: f32 = 40.0;
    /// Bottom navigation bar (back / start / search).
    pub const NAV_BAR: f32 = 44.0;
    /// Status bar (system tray). Tall enough to hold the punch-hole camera
    /// (the Nord N10's reaches 33 dp down) with a little room below it.
    pub const STATUS_BAR: f32 = 36.0;
    /// Monoline glyph stroke at 24 dp icon size.
    pub const GLYPH_STROKE: f32 = 1.75;
}

/// Start-screen tile grid: 4 small columns; medium = 2x2 small, wide = 4x2.
pub mod tile {
    /// Left/right margin of the tile grid.
    pub const MARGIN: f32 = 12.0;
    /// Gap between tiles.
    pub const GAP: f32 = 8.0;
    /// Small-tile columns across the screen.
    pub const COLUMNS: usize = 4;

    /// Side of a small tile for a screen `width` dp wide.
    pub fn small(width: f32) -> f32 {
        (width - 2.0 * MARGIN - GAP * (COLUMNS as f32 - 1.0)) / COLUMNS as f32
    }
    /// Side of a medium tile (two small tiles and the gap).
    pub fn medium(width: f32) -> f32 {
        2.0 * small(width) + GAP
    }
    /// Width of a wide tile (height is `medium`).
    pub fn wide(width: f32) -> f32 {
        width - 2.0 * MARGIN
    }
    /// Pressed tiles shrink to this (the "tilt" feedback).
    pub const PRESSED_SCALE: f32 = 0.95;
}

/// Motion. Metro moves fast with a sharp exponential ease-out; things enter
/// from the right/bottom and leave to the left/top; page changes "turnstile"
/// (approximated by squashing horizontally about the left edge + fading).
pub mod motion {
    /// Metro ease-out, `cubic-bezier(0.1, 0.9, 0.2, 1.0)`.
    pub const EASE_OUT: (f32, f32, f32, f32) = (0.1, 0.9, 0.2, 1.0);
    /// Leaving elements, `cubic-bezier(0.7, 0.0, 1.0, 0.5)`.
    pub const EASE_IN: (f32, f32, f32, f32) = (0.7, 0.0, 1.0, 0.5);
    /// Press feedback down/up.
    pub const PRESS: u32 = 80;
    /// Small control changes (toggle thumb, pivot header slide).
    pub const FAST: u32 = 160;
    /// Page in (turnstile / slide-up).
    pub const PAGE_IN: u32 = 280;
    /// Page out.
    pub const PAGE_OUT: u32 = 160;
    /// Delay between successive tiles/items in a staggered (feathered) entrance.
    pub const STAGGER: u32 = 18;
    /// Entering content slides in by this much (dp) while fading in.
    pub const SLIDE: f32 = 40.0;
    /// Live tile flip / content slide.
    pub const LIVE_TILE: u32 = 600;
}

/// User settings that affect the look, from `~/.config/kite/settings.conf`
/// (`key = value` lines, shared with kite's own settings).
pub mod settings {
    use std::path::PathBuf;

    /// Key holding the accent (palette name or `#rrggbb`).
    pub const ACCENT_KEY: &str = "accent";

    pub fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("kite/settings.conf"))
    }

    /// The accent named in a settings file's text, or the default.
    pub fn accent_from(text: &str) -> super::Rgb {
        text.lines()
            .filter_map(|l| l.split_once('='))
            .filter(|(k, _)| k.trim() == ACCENT_KEY)
            .filter_map(|(_, v)| super::accent_by_name(v))
            .last()
            .unwrap_or(super::DEFAULT_ACCENT.rgb)
    }

    /// The user's accent (reads the file; cache it, re-check on mtime change).
    pub fn accent() -> super::Rgb {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| accent_from(&t))
            .unwrap_or(super::DEFAULT_ACCENT.rgb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fill_the_width() {
        let w = 360.0;
        assert_eq!(tile::small(w), 78.0);
        assert_eq!(tile::medium(w), 164.0);
        assert_eq!(tile::wide(w), 336.0);
        assert_eq!(tile::MARGIN * 2.0 + tile::medium(w) * 2.0 + tile::GAP, w);
    }

    #[test]
    fn accents_parse() {
        assert_eq!(accent_by_name("Cobalt"), Some(0x0050ef));
        assert_eq!(accent_by_name("#112233"), Some(0x112233));
        assert_eq!(accent_by_name("nope"), None);
        assert_eq!(settings::accent_from("x = 1\naccent = red\n"), 0xe51400);
        assert_eq!(settings::accent_from(""), DEFAULT_ACCENT.rgb);
        assert_eq!(on_color(0x0050ef), 0xffffff);
        assert_eq!(on_color(0xf8f8f8), 0x000000);
    }
}
