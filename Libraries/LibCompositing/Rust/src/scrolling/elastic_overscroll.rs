/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! How far fingers have pulled one scroller past the edges of its scroll range, and how the scroller springs back.
// A stretch has the sign of the scroll offset direction it extends: a negative y is a scroller pulled past its top.
// Deltas, stretches and the scrollport are in the same pixels. Velocities are in those pixels per second.

use super::max;
use super::scroll_fling::ScrollSurface;
use ak::math;
use ak::time::MonotonicTime;
use libgfx_rust::{FloatPoint, FloatSize};

// A pull stretches by the overscroll divided by the stiffness, and a released stretch S0 with velocity V0 is
// (S0 + amplitude * V0 * t) * exp(-t * stiffness / period) after t seconds.
const RUBBER_BAND_STIFFNESS: f64 = 20.0;
const RUBBER_BAND_AMPLITUDE: f64 = 0.31;
const RUBBER_BAND_PERIOD: f64 = 1.6;
const REBOUND_DECAY_PER_SECOND: f64 = RUBBER_BAND_STIFFNESS / RUBBER_BAND_PERIOD;

// A finger on the content itself pulls it further, and less and less of the way the further it goes, up to the length L
// of the scrollport: a pull x stretches by L * (1 - 1 / (x * c / L + 1)). Let go, the content returns like a weight on a
// critically damped spring.
const TOUCH_PULL_COEFFICIENT: f64 = 0.55;
const TOUCH_REBOUND_DECAY_PER_SECOND: f64 = 10.0;

const LARGEST_BOUNCE_AS_SHARE_OF_SCROLLPORT: f64 = 0.2;
// What is left of the step of a fling that reaches the edge is where its bounce starts. A fast one has much left.
const LARGEST_START_OF_BOUNCE_AS_SHARE_OF_SCROLLPORT: f32 = 0.05;
const SCREEN_PIXELS_OF_STRETCH_THAT_COUNT_AS_SPRUNG_BACK: f32 = 1.0;

pub struct ElasticOverscroll {
    surface: ScrollSurface,
    scrollport_size: FloatSize,
    screen_pixels_per_pixel: f32,
    held_stretch: FloatPoint,
    rebound: Option<Rebound>,
}

struct Rebound {
    started_at: MonotonicTime,
    initial_stretch: FloatPoint,
    initial_velocity: FloatPoint,
    current_stretch: FloatPoint,
}

// A scroller released at its edge with speed V peaks at amplitude * V / (decay * e). Wheel events carry no
// timestamps, so the speed measured for events that were handled in a burst can be far above any real one.
fn fastest_release_speed_for(surface: ScrollSurface, scrollport_length: f32) -> f32 {
    let (amplitude, decay) = amplitude_and_decay_of_rebound(surface);
    (LARGEST_BOUNCE_AS_SHARE_OF_SCROLLPORT * scrollport_length as f64 * decay * std::f64::consts::E / amplitude) as f32
}

fn amplitude_and_decay_of_rebound(surface: ScrollSurface) -> (f64, f64) {
    match surface {
        ScrollSurface::Touchpad => (RUBBER_BAND_AMPLITUDE, REBOUND_DECAY_PER_SECOND),
        ScrollSurface::TouchScreen => (1.0, TOUCH_REBOUND_DECAY_PER_SECOND),
    }
}

fn stretch_for_touch_pull(pull: f32, scrollport_length: f32) -> f32 {
    if scrollport_length <= 0.0 {
        return 0.0;
    }
    let length = scrollport_length as f64;
    let stretch = length * (1.0 - 1.0 / (pull.abs() as f64 * TOUCH_PULL_COEFFICIENT / length + 1.0));
    (stretch as f32).copysign(pull)
}

fn touch_pull_for_stretch(stretch: f32, scrollport_length: f32) -> f32 {
    if scrollport_length <= 0.0 {
        return 0.0;
    }
    let length = scrollport_length as f64;
    // No pull reaches the full length.
    let stretched = super::min(stretch.abs() as f64, length * 0.99);
    ((length / TOUCH_PULL_COEFFICIENT * stretched / (length - stretched)) as f32).copysign(stretch)
}

/// How much of the speed of the finger the content moves with while it is stretched this far.
fn share_of_touch_speed_at(stretch: f32, scrollport_length: f32) -> f32 {
    if scrollport_length <= 0.0 {
        return 0.0;
    }
    let left = max(0.0, 1.0 - stretch.abs() as f64 / scrollport_length as f64);
    (TOUCH_PULL_COEFFICIENT * left * left) as f32
}

impl ElasticOverscroll {
    /// A scroller that is shown magnified takes up `screen_pixels_per_pixel` pixels of the screen with each of its own.
    pub fn new(surface: ScrollSurface, scrollport_size: FloatSize, screen_pixels_per_pixel: f32) -> Self {
        Self {
            surface,
            scrollport_size,
            screen_pixels_per_pixel,
            held_stretch: FloatPoint::default(),
            rebound: None,
        }
    }

    /// Whole pixels of the screen, like the scroll offsets the stretch is presented with.
    pub fn stretch(&self) -> FloatPoint {
        let unrounded_stretch = self
            .rebound
            .as_ref()
            .map_or(self.held_stretch, |rebound| rebound.current_stretch);
        FloatPoint {
            x: (unrounded_stretch.x * self.screen_pixels_per_pixel).trunc() / self.screen_pixels_per_pixel,
            y: (unrounded_stretch.y * self.screen_pixels_per_pixel).trunc() / self.screen_pixels_per_pixel,
        }
    }
}

fn relax_axis_by(stretch: &mut f32, delta: f32) -> f32 {
    let delta_points_back_to_scroll_range = (*stretch > 0.0 && delta < 0.0) || (*stretch < 0.0 && delta > 0.0);
    if !delta_points_back_to_scroll_range {
        return delta;
    }
    if delta.abs() <= stretch.abs() {
        *stretch += delta;
        return 0.0;
    }
    let delta_left_to_scroll_with = delta + *stretch;
    *stretch = 0.0;
    delta_left_to_scroll_with
}

impl ElasticOverscroll {
    /// The fingers moved by `delta`. The part of it that points back to the scroll range relaxes the stretch, and the
    /// rest is returned to scroll with. The fingers take a rebound over from where it has got to.
    pub fn relax_by(&mut self, delta: FloatPoint) -> FloatPoint {
        if let Some(rebound) = self.rebound.take() {
            self.held_stretch = rebound.current_stretch;
        }
        if self.surface == ScrollSurface::TouchScreen {
            // The finger stays on what it holds: the way back is the way the pull came.
            let mut pull = self.touch_pull();
            let delta_left_to_scroll_with = FloatPoint {
                x: relax_axis_by(&mut pull.x, delta.x),
                y: relax_axis_by(&mut pull.y, delta.y),
            };
            self.hold_touch_pull(pull);
            return delta_left_to_scroll_with;
        }
        FloatPoint {
            x: relax_axis_by(&mut self.held_stretch.x, delta.x),
            y: relax_axis_by(&mut self.held_stretch.y, delta.y),
        }
    }

    fn touch_pull(&self) -> FloatPoint {
        FloatPoint {
            x: touch_pull_for_stretch(self.held_stretch.x, self.scrollport_size.width),
            y: touch_pull_for_stretch(self.held_stretch.y, self.scrollport_size.height),
        }
    }

    fn hold_touch_pull(&mut self, pull: FloatPoint) {
        self.held_stretch = FloatPoint {
            x: stretch_for_touch_pull(pull.x, self.scrollport_size.width),
            y: stretch_for_touch_pull(pull.y, self.scrollport_size.height),
        };
    }

    /// The fingers moved by `overscroll_delta` further past an edge the scroller is already at.
    pub fn pull_by(&mut self, overscroll_delta: FloatPoint) {
        assert!(self.rebound.is_none());
        if self.surface == ScrollSurface::TouchScreen {
            let pull = self.touch_pull();
            self.hold_touch_pull(pull + overscroll_delta);
            return;
        }
        let stretch_delta = overscroll_delta.scaled((1.0 / RUBBER_BAND_STIFFNESS) as f32);
        self.held_stretch = FloatPoint {
            x: (self.held_stretch.x + stretch_delta.x).clamp(-self.scrollport_size.width, self.scrollport_size.width),
            y: (self.held_stretch.y + stretch_delta.y).clamp(-self.scrollport_size.height, self.scrollport_size.height),
        };
    }

    /// The fingers lifted, at `velocity`.
    pub fn release_by_fingers(&mut self, velocity: FloatPoint, now: MonotonicTime) {
        let velocity = match self.surface {
            ScrollSurface::Touchpad => velocity,
            ScrollSurface::TouchScreen => FloatPoint {
                x: velocity.x * share_of_touch_speed_at(self.held_stretch.x, self.scrollport_size.width),
                y: velocity.y * share_of_touch_speed_at(self.held_stretch.y, self.scrollport_size.height),
            },
        };
        self.release(velocity, now);
    }

    /// A fling carried the scroller into its edge, where it still had `velocity`.
    pub fn bounce(&mut self, velocity: FloatPoint, now: MonotonicTime) {
        let largest_start = |scrollport_length: f32| LARGEST_START_OF_BOUNCE_AS_SHARE_OF_SCROLLPORT * scrollport_length;
        let (x, y) = (
            largest_start(self.scrollport_size.width),
            largest_start(self.scrollport_size.height),
        );
        self.held_stretch = FloatPoint {
            x: self.held_stretch.x.clamp(-x, x),
            y: self.held_stretch.y.clamp(-y, y),
        };
        self.release(velocity, now);
    }

    /// The content was let go of at `velocity`, or momentum carried the scroller into its edge with it.
    pub fn release(&mut self, velocity: FloatPoint, now: MonotonicTime) {
        if self.rebound.is_some() {
            return;
        }
        let initial_stretch = self.held_stretch;
        self.held_stretch = FloatPoint::default();

        // Only an axis that is stretched is at its edge. The other one must not bounce off an edge it is not at.
        let surface = self.surface;
        let release_velocity_for_axis = |stretch: f32, velocity: f32, scrollport_length: f32| -> f32 {
            if stretch == 0.0 {
                return 0.0;
            }
            let fastest_release_speed = fastest_release_speed_for(surface, scrollport_length);
            velocity.clamp(-fastest_release_speed, fastest_release_speed)
        };
        self.rebound = Some(Rebound {
            started_at: now,
            initial_stretch,
            initial_velocity: FloatPoint {
                x: release_velocity_for_axis(initial_stretch.x, velocity.x, self.scrollport_size.width),
                y: release_velocity_for_axis(initial_stretch.y, velocity.y, self.scrollport_size.height),
            },
            current_stretch: initial_stretch,
        });
    }
}

struct ReboundAxisSample {
    stretch: f32,
    has_sprung_back: bool,
}

impl Default for ReboundAxisSample {
    fn default() -> Self {
        Self {
            stretch: 0.0,
            has_sprung_back: true,
        }
    }
}

fn sample_rebound_axis(
    surface: ScrollSurface,
    initial_stretch: f32,
    initial_velocity: f32,
    scrollport_length: f32,
    stretch_that_counts_as_sprung_back: f32,
    elapsed_seconds: f64,
) -> ReboundAxisSample {
    if initial_stretch == 0.0 {
        return ReboundAxisSample::default();
    }
    let (amplitude, decay) = amplitude_and_decay_of_rebound(surface);
    let growth_per_second = amplitude * initial_velocity as f64
        + match surface {
            ScrollSurface::Touchpad => 0.0,
            // Without this, a stretch let go of at rest would start to move back at once rather than gather speed.
            ScrollSurface::TouchScreen => decay * initial_stretch as f64,
        };
    let stretch_before_decay = initial_stretch as f64 + growth_per_second * elapsed_seconds;
    // A release velocity that points back to the scroll range must not carry the content past the edge it left.
    let crossed_the_edge = (stretch_before_decay > 0.0) != (initial_stretch > 0.0);
    if crossed_the_edge {
        return ReboundAxisSample::default();
    }
    let mut stretch = (stretch_before_decay * math::exp(-elapsed_seconds * decay)) as f32;
    stretch = stretch.clamp(-scrollport_length, scrollport_length);

    // A bounce starts with almost no stretch, so a small stretch only means the rebound is over once it shrinks.
    let stretch_growth_before_decay = growth_per_second - decay * stretch_before_decay;
    let is_still_stretching = stretch_before_decay * stretch_growth_before_decay > 0.0;
    ReboundAxisSample {
        stretch,
        has_sprung_back: !is_still_stretching && stretch.abs() < stretch_that_counts_as_sprung_back,
    }
}

impl ElasticOverscroll {
    /// Returns false once the scroller has sprung back.
    pub fn advance_rebound_to(&mut self, frame_time: MonotonicTime) -> bool {
        let Some(rebound) = self.rebound.as_mut() else {
            return false;
        };

        // The time of a display tick can be earlier than the event that released the stretch.
        let elapsed_seconds = max(0.0, (frame_time - rebound.started_at).to_seconds_f64());
        let stretch_that_counts_as_sprung_back =
            SCREEN_PIXELS_OF_STRETCH_THAT_COUNT_AS_SPRUNG_BACK / self.screen_pixels_per_pixel;
        let horizontal = sample_rebound_axis(
            self.surface,
            rebound.initial_stretch.x,
            rebound.initial_velocity.x,
            self.scrollport_size.width,
            stretch_that_counts_as_sprung_back,
            elapsed_seconds,
        );
        let vertical = sample_rebound_axis(
            self.surface,
            rebound.initial_stretch.y,
            rebound.initial_velocity.y,
            self.scrollport_size.height,
            stretch_that_counts_as_sprung_back,
            elapsed_seconds,
        );
        if horizontal.has_sprung_back && vertical.has_sprung_back {
            self.rebound = None;
            return false;
        }
        rebound.current_stretch = FloatPoint {
            x: if horizontal.has_sprung_back {
                0.0
            } else {
                horizontal.stretch
            },
            y: if vertical.has_sprung_back {
                0.0
            } else {
                vertical.stretch
            },
        };
        true
    }

    pub fn is_at_rest(&self) -> bool {
        self.rebound.is_none() && self.held_stretch.is_zero()
    }
    pub fn is_rebounding(&self) -> bool {
        self.rebound.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ak::time::Duration;

    fn overscroll() -> ElasticOverscroll {
        let size = FloatSize {
            width: 1080.0,
            height: 2000.0,
        };
        ElasticOverscroll::new(ScrollSurface::TouchScreen, size, 1.0)
    }

    fn down(y: f32) -> FloatPoint {
        FloatPoint { x: 0.0, y }
    }

    fn peak_and_duration(overscroll: &mut ElasticOverscroll, start: MonotonicTime) -> (f32, i64) {
        let (mut peak, mut milliseconds) = (0.0f32, 0);
        while overscroll.advance_rebound_to(start + Duration::from_milliseconds(milliseconds)) {
            peak = peak.max(overscroll.stretch().y.abs());
            milliseconds += 8;
            assert!(milliseconds < 3000, "the content comes to rest");
        }
        (peak, milliseconds)
    }

    #[test]
    fn a_finger_pulls_ever_less_and_gets_all_of_it_back() {
        let mut overscroll = overscroll();
        overscroll.pull_by(down(-200.0));
        let first = overscroll.stretch().y;
        assert!((-110.0..-90.0).contains(&first), "{first}");
        overscroll.pull_by(down(-200.0));
        let second = overscroll.stretch().y - first;
        assert!(second < 0.0 && second > first, "{second}");
        // The finger goes back the way it came, and 30 further: the content is at its edge again and scrolls by 30.
        let left = overscroll.relax_by(down(430.0));
        assert!((left.y - 30.0).abs() < 0.5, "{left:?}");
        assert!(overscroll.is_at_rest());
    }

    #[test]
    fn a_pull_never_passes_the_scrollport() {
        let mut overscroll = overscroll();
        for _ in 0..100 {
            overscroll.pull_by(down(5000.0));
        }
        assert!(overscroll.stretch().y < 2000.0);
    }

    #[test]
    fn content_let_go_of_at_rest_springs_back_without_going_further() {
        let mut overscroll = overscroll();
        overscroll.pull_by(down(-400.0));
        let held = overscroll.stretch().y.abs();
        let start = MonotonicTime::now();
        overscroll.release_by_fingers(FloatPoint::default(), start);
        let (peak, milliseconds) = peak_and_duration(&mut overscroll, start);
        assert!(peak <= held);
        assert!((500..1000).contains(&milliseconds), "{milliseconds}");
    }

    #[test]
    fn a_fling_into_the_edge_bounces_by_at_most_a_fifth_of_the_scrollport() {
        for (speed, expected) in [(-3000.0, 110.0), (-60000.0, 400.0)] {
            let mut overscroll = overscroll();
            overscroll.pull_by(down(-1.0));
            let start = MonotonicTime::now();
            overscroll.release(down(speed), start);
            let (peak, _) = peak_and_duration(&mut overscroll, start);
            assert!((peak - expected).abs() < 6.0, "{speed}: {peak}");
        }
    }
}
