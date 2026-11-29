//! Easing curves and time-based tweens. Time always comes from the caller
//! (`Cx::now`), so tests can step it.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Easing {
    Linear,
    /// CSS `cubic-bezier(x1, y1, x2, y2)`.
    CubicBezier(f32, f32, f32, f32),
}

impl Easing {
    /// Eased progress for linear progress `t` in 0..=1.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Linear => t,
            Easing::CubicBezier(x1, y1, x2, y2) => {
                if t <= 0.0 || t >= 1.0 {
                    return t;
                }
                let bez = |a: f32, b: f32, s: f32| {
                    let u = 1.0 - s;
                    3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
                };
                // Solve x(s) = t by bisection (monotonic in s for valid curves).
                let (mut lo, mut hi) = (0.0f32, 1.0f32);
                let mut s = t;
                for _ in 0..24 {
                    s = (lo + hi) / 2.0;
                    if bez(x1, x2, s) < t {
                        lo = s;
                    } else {
                        hi = s;
                    }
                }
                bez(y1, y2, s)
            }
        }
    }
}

/// A value moving from `from` to `to` over `duration`.
#[derive(Debug, Clone, Copy)]
pub struct Tween {
    pub from: f32,
    pub to: f32,
    pub start: Instant,
    pub duration: Duration,
    pub easing: Easing,
}

impl Tween {
    pub fn new(from: f32, to: f32, start: Instant, ms: u32, easing: Easing) -> Self {
        Self { from, to, start, duration: Duration::from_millis(ms as u64), easing }
    }

    /// Linear progress 0..=1 at `now`.
    pub fn progress(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return 1.0;
        }
        (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0)
    }

    pub fn value(&self, now: Instant) -> f32 {
        self.from + (self.to - self.from) * self.easing.apply(self.progress(now))
    }

    pub fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
    }
}

/// An `Option<Tween>` resting at a value: animate to new targets from wherever it is.
#[derive(Debug, Clone, Copy)]
pub struct Animated {
    rest: f32,
    tween: Option<Tween>,
}

impl Animated {
    pub const fn new(value: f32) -> Self {
        Self { rest: value, tween: None }
    }

    pub fn value(&self, now: Instant) -> f32 {
        self.tween.map_or(self.rest, |t| t.value(now))
    }

    /// The final value.
    pub fn target(&self) -> f32 {
        self.rest
    }

    pub fn set(&mut self, value: f32) {
        self.rest = value;
        self.tween = None;
    }

    pub fn animate_to(&mut self, value: f32, now: Instant, ms: u32, easing: Easing) {
        let from = self.value(now);
        self.rest = value;
        self.tween = Some(Tween::new(from, value, now, ms, easing));
    }

    /// Still moving at `now` (and drops the finished tween).
    pub fn animating(&self, now: Instant) -> bool {
        self.tween.is_some_and(|t| !t.done(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_is_fast_then_slow() {
        let e = crate::theme::motion::EASE_OUT;
        assert!(e.apply(0.2) > 0.6);
        assert_eq!(e.apply(0.0), 0.0);
        assert_eq!(e.apply(1.0), 1.0);
        let mut prev = 0.0;
        for i in 1..=20 {
            let v = e.apply(i as f32 / 20.0);
            assert!(v >= prev);
            prev = v;
        }
    }

    #[test]
    fn tween_ends_at_target() {
        let t0 = Instant::now();
        let mut a = Animated::new(0.0);
        a.animate_to(10.0, t0, 100, Easing::Linear);
        assert!((a.value(t0 + Duration::from_millis(50)) - 5.0).abs() < 0.01);
        assert_eq!(a.value(t0 + Duration::from_millis(200)), 10.0);
        assert!(!a.animating(t0 + Duration::from_millis(200)));
    }
}
