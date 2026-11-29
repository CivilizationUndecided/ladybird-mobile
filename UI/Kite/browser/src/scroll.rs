//! Touch scrolling that feels like a phone's: the finger is resampled at each
//! display frame (so every frame moves the page by a steady amount, however
//! the touch reports fall between frames), and a flick coasts on a smooth
//! exponential curve with iOS's deceleration.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Frames show where the finger was this long ago: just enough to always
/// fall between two touch reports (~7 ms apart), never past the last one.
pub const RESAMPLE_DELAY: Duration = Duration::from_millis(8);
/// The flick's speed comes from the touch reports of this last stretch.
const VELOCITY_WINDOW: Duration = Duration::from_millis(80);
/// Time constant of the fling's deceleration: iOS's normal rate (0.998 per
/// millisecond) is 0.5 s.
pub const FLING_TAU: f32 = 0.5;
/// A fling ends once it is this slow (dp/s), or after FLING_MAX.
const FLING_END_SPEED: f32 = 8.0;
const FLING_MAX: Duration = Duration::from_millis(3500);

/// The finger's recent positions.
#[derive(Debug, Default)]
pub struct Tracker {
    samples: VecDeque<(Instant, f32, f32)>,
}

impl Tracker {
    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn push(&mut self, t: Instant, x: f32, y: f32) {
        if self.samples.back().is_some_and(|s| t < s.0) {
            return;
        }
        self.samples.push_back((t, x, y));
        while self.samples.len() > 2 && self.samples.front().is_some_and(|s| t.duration_since(s.0) > Duration::from_millis(250)) {
            self.samples.pop_front();
        }
    }

    pub fn latest(&self) -> Option<(f32, f32)> {
        self.samples.back().map(|s| (s.1, s.2))
    }

    /// Where the finger was at `t`: between the reports around it, or the
    /// nearest report outside them (no guessing ahead).
    pub fn position_at(&self, t: Instant) -> Option<(f32, f32)> {
        let first = self.samples.front()?;
        if t <= first.0 {
            return Some((first.1, first.2));
        }
        for w in self.samples.iter().zip(self.samples.iter().skip(1)) {
            let (a, b) = w;
            if t <= b.0 {
                let span = b.0.duration_since(a.0).as_secs_f32();
                let k = if span > 0.0 { t.duration_since(a.0).as_secs_f32() / span } else { 1.0 };
                return Some((a.1 + (b.1 - a.1) * k, a.2 + (b.2 - a.2) * k));
            }
        }
        self.latest()
    }

    /// The finger's velocity at `now` (units/s): a least-squares line through
    /// the reports of the last 80 ms, which a single jittery report cannot
    /// throw off. Zero when it rested before lifting.
    pub fn velocity(&self, now: Instant) -> (f32, f32) {
        let recent: Vec<&(Instant, f32, f32)> = self.samples.iter().filter(|s| now.saturating_duration_since(s.0) <= VELOCITY_WINDOW).collect();
        if recent.len() < 2 {
            return (0.0, 0.0);
        }
        let t0 = recent[0].0;
        let ts: Vec<f32> = recent.iter().map(|s| s.0.duration_since(t0).as_secs_f32()).collect();
        let n = ts.len() as f32;
        let mean_t = ts.iter().sum::<f32>() / n;
        let var: f32 = ts.iter().map(|t| (t - mean_t).powi(2)).sum();
        if var <= 1e-9 {
            return (0.0, 0.0);
        }
        let slope = |vals: Vec<f32>| {
            let mean_v = vals.iter().sum::<f32>() / n;
            ts.iter().zip(&vals).map(|(t, v)| (t - mean_t) * (v - mean_v)).sum::<f32>() / var
        };
        (slope(recent.iter().map(|s| s.1).collect()), slope(recent.iter().map(|s| s.2).collect()))
    }
}

/// A flick coasting to a stop: offset(t) = v0 · τ · (1 − e^(−t/τ)).
#[derive(Debug, Clone, Copy)]
pub struct Fling {
    pub vx: f32,
    pub vy: f32,
    pub start: Instant,
    /// The offset already scrolled.
    pub sent: (f32, f32),
}

impl Fling {
    pub fn new(vx: f32, vy: f32, start: Instant) -> Self {
        Fling { vx, vy, start, sent: (0.0, 0.0) }
    }

    pub fn offset_at(&self, t: Instant) -> (f32, f32) {
        let s = t.saturating_duration_since(self.start).as_secs_f32();
        let k = FLING_TAU * (1.0 - (-s / FLING_TAU).exp());
        (self.vx * k, self.vy * k)
    }

    pub fn speed_at(&self, t: Instant) -> f32 {
        let s = t.saturating_duration_since(self.start).as_secs_f32();
        self.vx.hypot(self.vy) * (-s / FLING_TAU).exp()
    }

    /// The scroll for the frame at `t` (and whether the fling is over).
    pub fn step(&mut self, t: Instant) -> ((f32, f32), bool) {
        let o = self.offset_at(t);
        let d = (o.0 - self.sent.0, o.1 - self.sent.1);
        self.sent = o;
        let over = self.speed_at(t) < FLING_END_SPEED || t.saturating_duration_since(self.start) > FLING_MAX;
        (d, over)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(base: Instant, m: u64) -> Instant {
        base + Duration::from_millis(m)
    }

    #[test]
    fn resampling_is_even_whatever_the_reports() {
        // Reports every 7 ms of a finger moving 1 unit/ms; frames every 16.67 ms.
        let base = Instant::now();
        let mut tr = Tracker::default();
        for i in 0..40 {
            tr.push(ms(base, i * 7), 0.0, i as f32 * 7.0);
        }
        let frame = |k: u32| base + Duration::from_micros(30_000 + k as u64 * 16_667);
        let steps: Vec<f32> = (0..10).map(|k| tr.position_at(frame(k + 1)).unwrap().1 - tr.position_at(frame(k)).unwrap().1).collect();
        for s in steps {
            assert!((s - 16.667).abs() < 0.01, "{s}");
        }
    }

    #[test]
    fn velocity_from_recent_reports() {
        let base = Instant::now();
        let mut tr = Tracker::default();
        // Slow at first, then 2 units/ms (2000/s) for the last 100 ms.
        for i in 0..20 {
            tr.push(ms(base, i * 7), 0.0, i as f32);
        }
        for i in 0..15 {
            tr.push(ms(base, 140 + i * 7), 0.0, 20.0 + i as f32 * 14.0);
        }
        let (_, vy) = tr.velocity(ms(base, 140 + 14 * 7));
        assert!((vy - 2000.0).abs() < 20.0, "{vy}");
        // A finger that rests before lifting has no velocity.
        assert_eq!(tr.velocity(ms(base, 600)), (0.0, 0.0));
    }

    #[test]
    fn fling_coasts_smoothly_to_v_tau() {
        let base = Instant::now();
        let mut f = Fling::new(0.0, 3000.0, base);
        let mut total = 0.0;
        let mut last = f32::MAX;
        let mut k = 1;
        loop {
            let ((_, dy), over) = f.step(base + Duration::from_micros(k * 16_667));
            assert!(dy <= last + 1e-3, "each frame moves less than the one before");
            last = dy;
            total += dy;
            k += 1;
            if over {
                break;
            }
        }
        // It travels about v0 * tau, and stops after a few seconds at most.
        assert!((total - 3000.0 * FLING_TAU).abs() < 20.0, "{total}");
        assert!(k < 220);
    }
}
