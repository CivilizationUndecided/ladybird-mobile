//! metro-ui: the client toolkit of kite's Rust apps, in the Metro design
//! language (see METRO.md in the kite repo). It mirrors kite's
//! `ui/metro.rs` + `ui/theme.rs` on top of `metro-tokens`, so apps look
//! exactly like the shell.
//!
//! * [`run`] opens the window (xdg toplevel, shm double buffering, touch,
//!   Escape = back, text-input-v3, fractional scale) and drives a [`Stack`]
//!   of [`Page`]s. Paints only when something changed; CPU drawing.
//! * [`Canvas`] draws in dp; [`controls`] are the Metro controls (toggle,
//!   button, checkbox, radio, slider, progress, headers, list item, textbox,
//!   round button, message box); [`glyph`] has our monoline icons.
//! * [`widgets`]: [`Pivot`], [`Scroller`] (fling), [`AppBar`],
//!   [`MessageBox`], [`TextField`], [`Switch`].
//! * [`Image`] + [`Canvas::image`]: decoded pictures (photos, thumbnails);
//!   [`Scene::set_scale`] zooms a layer without repainting it.
//! * Two-finger [`Pinch`] gestures ([`Page::pinch`]) and one-shot timers
//!   ([`Cx::wake_after`]).
//! * [`theme`]: tokens as drawing types, and the user's accent from
//!   `~/.config/kite/settings.conf` with live reload.
//! * [`Harness`] runs pages off-screen for tests and saves PNGs.

pub mod anim;
pub mod canvas;
pub mod controls;
pub mod dmabuf;
mod geom;
pub mod glyph;
pub mod harness;
pub mod scene;
pub mod stack;
pub mod text;
pub mod textfield;
pub mod theme;
pub mod widgets;
mod window;
mod wl_layers;

pub use canvas::{Canvas, Image, TextAlign, TextStyle};
pub use geom::{Color, Rect};
pub use harness::Harness;
pub use stack::{keys, Axis, Backend, Cursor, Cx, Key, Mods, Page, Phase, Pinch, PointerEvent, Purpose, Stack, TextEvent, TextState, Touch, Waker};
pub use text::FontWeight;
pub use scene::{DmaBufPlane, ExternalFrame, ExternalImage, Fill, GroupId, LayerId, Scene, Xform};
pub use textfield::EditAction;
pub use widgets::{page_header, AppBar, AppBarHit, MessageBox, Pivot, ProgressDots, Scroller, Switch, TextField};
pub use window::{run, set_uclamp_min};
/// tiny-skia, for paths and transforms in custom drawing.
pub use tiny_skia;
