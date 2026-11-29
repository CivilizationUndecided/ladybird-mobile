//! The Metro look (same values as kite's `ui::theme`, from `metro-tokens`),
//! plus the user's accent colour.
//!
//! ## Accent
//! [`accent()`] is the user's accent (`accent = <name|#rrggbb>` in
//! `~/.config/kite/settings.conf`). [`poll()`] re-reads the file when its
//! modification time changed (one `stat`); the window calls it whenever it
//! gets keyboard focus or is about to paint, and repaints when
//! [`generation()`] moves.

use std::{
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
    time::SystemTime,
};

pub use metro_tokens as tokens;

use crate::{text::FontWeight, Color, TextStyle};

const fn c(rgb: u32) -> Color {
    Color::hex(rgb)
}

// ---------------------------------------------------------------------------
// Accent

static ACCENT: AtomicU32 = AtomicU32::new(metro_tokens::DEFAULT_ACCENT.rgb);
static GENERATION: AtomicU32 = AtomicU32::new(0);
/// Modification time of settings.conf when last read (`None` = never read).
static SEEN: Mutex<Option<Option<SystemTime>>> = Mutex::new(None);

/// The user's accent colour.
pub fn accent() -> Color {
    c(ACCENT.load(Ordering::Relaxed))
}

/// `0xRRGGBB` of the accent.
pub fn accent_rgb() -> u32 {
    ACCENT.load(Ordering::Relaxed)
}

/// Text/glyph colour on top of the accent.
pub fn on_accent() -> Color {
    c(metro_tokens::on_color(ACCENT.load(Ordering::Relaxed)))
}

/// Increases whenever [`accent()`] changes.
pub fn generation() -> u32 {
    GENERATION.load(Ordering::Relaxed)
}

/// Set the accent (`0xRRGGBB`). Returns `true` if it changed.
pub fn set_accent(rgb: u32) -> bool {
    if ACCENT.swap(rgb, Ordering::Relaxed) != rgb {
        GENERATION.fetch_add(1, Ordering::Relaxed);
        return true;
    }
    false
}

/// Re-read the accent if settings.conf changed since the last call (a
/// `stat`, and a read only on change). Returns `true` if the accent changed.
pub fn poll() -> bool {
    let Some(path) = metro_tokens::settings::path() else { return false };
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if *seen == Some(mtime) {
            return false;
        }
        *seen = Some(mtime);
    }
    let rgb = std::fs::read_to_string(&path)
        .map(|t| metro_tokens::settings::accent_from(&t))
        .unwrap_or(metro_tokens::DEFAULT_ACCENT.rgb);
    set_accent(rgb)
}

// ---------------------------------------------------------------------------
// Tokens as drawing types

/// Colours. "On X" is the colour for text/icons drawn on X.
pub mod color {
    use super::{c, Color};
    use metro_tokens::color as t;

    pub const BACKGROUND: Color = c(t::BACKGROUND);
    pub const FOREGROUND: Color = c(t::FOREGROUND);
    pub const SUBTLE: Color = c(t::SUBTLE);
    pub const DISABLED: Color = c(t::DISABLED);
    pub const CHROME: Color = c(t::CHROME);
    pub const CHROME_HIGH: Color = c(t::CHROME_HIGH);
    pub const TRACK: Color = c(t::TRACK);
    pub const BORDER: Color = c(t::BORDER);
    pub const TEXTBOX: Color = c(t::TEXTBOX);
    pub const TEXTBOX_TEXT: Color = c(t::TEXTBOX_TEXT);
    pub const TEXTBOX_FOCUSED: Color = c(t::TEXTBOX_FOCUSED);
    pub const ERROR: Color = c(t::ERROR);
    /// Dim layer behind message boxes.
    pub const SCRIM: Color = Color::rgba(0, 0, 0, t::SCRIM_ALPHA);
    /// Pressed state of list rows / flat items: a faint white wash.
    pub const STATE_PRESSED: Color = Color::rgba(255, 255, 255, 0x26);
}

/// Spacing.
pub mod space {
    pub use metro_tokens::space::{BORDER, ITEM, PAGE, SECTION, TOUCH};
}

/// Standard sizes (controls, bars).
pub mod size {
    pub use metro_tokens::size::*;
    /// Glyph box of app-bar and inline icons.
    pub const ICON: f32 = 24.0;
}

/// A step of the type ramp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypeStyle {
    pub size: f32,
    pub weight: FontWeight,
    /// Baseline-to-baseline distance for multi-line text.
    pub line_height: f32,
}

impl TypeStyle {
    /// A [`TextStyle`] for `Canvas::text_styled` in this type style.
    pub const fn with(self, color: Color) -> TextStyle {
        TextStyle::new(self.size, color).weight(self.weight)
    }
}

const fn from_tokens(t: metro_tokens::Type) -> TypeStyle {
    TypeStyle {
        size: t.size,
        weight: match t.weight {
            metro_tokens::Weight::Light => FontWeight::Light,
            metro_tokens::Weight::Regular => FontWeight::Regular,
            metro_tokens::Weight::Medium => FontWeight::Medium,
            metro_tokens::Weight::Bold => FontWeight::Bold,
        },
        line_height: t.line_height,
    }
}

/// Type ramp. Headers lowercase, app titles UPPERCASE.
pub mod typo {
    use super::{from_tokens as f, TypeStyle};
    use metro_tokens::typo as t;

    pub const CLOCK: TypeStyle = f(t::CLOCK);
    pub const PANORAMA: TypeStyle = f(t::PANORAMA);
    pub const HEADER: TypeStyle = f(t::HEADER);
    pub const EXTRA_LARGE: TypeStyle = f(t::EXTRA_LARGE);
    pub const LARGE: TypeStyle = f(t::LARGE);
    pub const MEDIUM_LARGE: TypeStyle = f(t::MEDIUM_LARGE);
    pub const MEDIUM: TypeStyle = f(t::MEDIUM);
    pub const NORMAL: TypeStyle = f(t::NORMAL);
    pub const SMALL: TypeStyle = f(t::SMALL);
    pub const APP_TITLE: TypeStyle = f(t::APP_TITLE);
    pub const JUMP_LETTER: TypeStyle = f(t::JUMP_LETTER);
    pub const TILE_LABEL: TypeStyle = f(t::TILE_LABEL);
}

/// Motion: durations (ms) and the Metro curves.
pub mod motion {
    use crate::anim::Easing;
    use metro_tokens::motion as t;

    pub use t::{FAST, LIVE_TILE, PAGE_IN, PAGE_OUT, PRESS, SLIDE, STAGGER};

    /// Metro ease-out: fast start, long soft landing. Anything entering or moving.
    pub const EASE_OUT: Easing = Easing::CubicBezier(t::EASE_OUT.0, t::EASE_OUT.1, t::EASE_OUT.2, t::EASE_OUT.3);
    /// Things leaving the screen.
    pub const EASE_IN: Easing = Easing::CubicBezier(t::EASE_IN.0, t::EASE_IN.1, t::EASE_IN.2, t::EASE_IN.3);
}

/// Page layout (window coordinates: the window sits between kite's status
/// bar and nav bar, see METRO.md "Page anatomy").
pub mod layout {
    /// Centre of the APP TITLE line.
    pub const APP_TITLE_Y: f32 = 22.0;
    /// Centre of the capitals of the page header / pivot headers.
    pub const HEADER_Y: f32 = 62.0;
    /// Where page content starts below a header.
    pub const CONTENT_TOP: f32 = 100.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_generation_bumps_on_change_only() {
        let g = generation();
        set_accent(0x123456);
        let g1 = generation();
        assert!(g1 > g);
        assert!(!set_accent(0x123456));
        assert_eq!(generation(), g1);
        assert_eq!(accent(), Color::hex(0x123456));
        set_accent(metro_tokens::DEFAULT_ACCENT.rgb);
    }
}
