//! Spring motion for the notch: critically damped springs stepped by real frame time, so
//! animations stay smooth at any refresh rate and can change target mid-way.

use serde::{Deserialize, Serialize};

/// How lively the notch moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Feel {
    Snappy,
    #[default]
    Smooth,
    Calm,
}

impl Feel {
    pub const ALL: [Feel; 3] = [Feel::Snappy, Feel::Smooth, Feel::Calm];

    /// Spring stiffness `k`.
    pub fn stiffness(self) -> f32 {
        match self {
            Feel::Snappy => 560.0,
            Feel::Smooth => 300.0,
            Feel::Calm => 170.0,
        }
    }

    /// Damping ratio while the notch opens or grows: below 1, so it overshoots a few pixels
    /// and settles back, the way a phone's island does. Closing always uses
    /// [`CRITICAL`], so the notch never bounces back out of the bezel.
    pub fn bounce(self) -> f32 {
        match self {
            Feel::Snappy => 0.74,
            Feel::Smooth => 0.72,
            Feel::Calm => 0.8,
        }
    }
}

impl std::fmt::Display for Feel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Feel::Snappy => "Snappy",
            Feel::Smooth => "Smooth",
            Feel::Calm => "Calm",
        })
    }
}

/// Damping ratio with no overshoot.
pub const CRITICAL: f32 = 1.0;

/// Longest frame a step accounts for: after a stall the motion resumes, it doesn't jump.
const MAX_DT: f32 = 1.0 / 30.0;
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl Spring {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
        }
    }

    /// Advances by `dt` seconds (clamped) with stiffness `k` and damping ratio `zeta`
    /// (1 is critical; below 1 overshoots and rings down).
    pub fn step(&mut self, k: f32, zeta: f32, dt: f32) {
        let dt = dt.clamp(0.0, MAX_DT);
        // Closed-form solutions keep the trajectory independent of frame spacing.
        let omega = k.sqrt();
        let offset = self.value - self.target;
        if zeta < 0.999 {
            let damped = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * dt).exp();
            let (sin, cos) = (damped * dt).sin_cos();
            let v0 = self.velocity;
            let b = (v0 + zeta * omega * offset) / damped;
            self.value = self.target + decay * (offset * cos + b * sin);
            self.velocity =
                decay * (v0 * cos - (zeta * omega * v0 + omega * omega * offset) / damped * sin);
        } else {
            let slope = self.velocity + omega * offset;
            let decay = (-omega * dt).exp();
            self.value = self.target + (offset + slope * dt) * decay;
            self.velocity = (self.velocity - omega * slope * dt) * decay;
        }
        if self.settled() {
            self.snap();
        }
    }

    pub fn settled(&self) -> bool {
        (self.target - self.value).abs() < 0.5 && self.velocity.abs() < 5.0
    }

    pub fn snap(&mut self) {
        self.value = self.target;
        self.velocity = 0.0;
    }
}

/// The notch's drawn width and height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SizeSpring {
    pub w: Spring,
    pub h: Spring,
}

impl SizeSpring {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            w: Spring::new(width),
            h: Spring::new(height),
        }
    }

    pub fn set_target(&mut self, width: f32, height: f32) {
        self.w.target = width;
        self.h.target = height;
    }

    pub fn step(&mut self, k: f32, zeta: f32, dt: f32) {
        self.w.step(k, zeta, dt);
        self.h.step(k, zeta, dt);
    }

    pub fn settled(&self) -> bool {
        self.w.settled() && self.h.settled()
    }

    pub fn snap(&mut self) {
        self.w.snap();
        self.h.snap();
    }

    pub fn size(&self) -> (f32, f32) {
        (self.w.value, self.h.value)
    }

    /// How far the height has travelled from `from` to `to`, 0 to 1.
    pub fn progress_h(&self, from: f32, to: f32) -> f32 {
        if (to - from).abs() < f32::EPSILON {
            return 1.0;
        }
        ((self.h.value - from) / (to - from)).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle_time(feel: Feel, zeta: f32, hz: f32) -> (f32, f32) {
        let mut spring = Spring::new(5.0);
        spring.target = 580.0;
        let dt = 1.0 / hz;
        let (mut t, mut peak) = (0.0, 0.0_f32);
        while !spring.settled() {
            spring.step(feel.stiffness(), zeta, dt);
            peak = peak.max(spring.value);
            t += dt;
            assert!(t < 5.0, "{feel:?} never settled");
        }
        (t, peak)
    }

    #[test]
    fn closing_converges_without_overshoot() {
        for (feel, budget) in [(Feel::Snappy, 0.7), (Feel::Smooth, 0.9), (Feel::Calm, 1.2)] {
            for hz in [60.0, 144.0] {
                let (t, peak) = settle_time(feel, CRITICAL, hz);
                assert!(t <= budget, "{feel:?} at {hz} Hz took {t:.2}s");
                assert!(peak <= 580.5, "{feel:?} overshot to {peak}");
            }
        }
    }

    #[test]
    fn opening_bounces_a_little_and_settles() {
        for (feel, budget) in [(Feel::Snappy, 0.8), (Feel::Smooth, 1.0), (Feel::Calm, 1.3)] {
            for hz in [60.0, 144.0] {
                let (t, peak) = settle_time(feel, feel.bounce(), hz);
                assert!(t <= budget, "{feel:?} at {hz} Hz took {t:.2}s");
                let overshoot = (peak - 580.0) / 575.0;
                // Visible, but restrained: 1-5 % of the travel.
                assert!((0.01..0.05).contains(&overshoot), "{feel:?}: {overshoot}");
            }
        }
    }

    #[test]
    fn reversal_keeps_velocity() {
        let k = Feel::Smooth.stiffness();
        let mut spring = Spring::new(5.0);
        spring.target = 580.0;
        let mut previous = spring.value;
        while spring.value < 290.0 {
            previous = spring.value;
            spring.step(k, CRITICAL, 1.0 / 60.0);
        }
        let last_step = spring.value - previous;
        let before = spring.value;
        spring.target = 5.0;
        spring.step(k, CRITICAL, 1.0 / 60.0);
        let next_step = spring.value - before;
        // Momentum carries it on briefly instead of snapping back.
        assert!(next_step > 0.0, "jumped backwards: {next_step}");
        assert!(next_step < last_step * 1.5);
    }

    #[test]
    fn frame_spacing_does_not_change_the_trajectory() {
        let mut fixed = Spring::new(40.0);
        fixed.target = 252.0;
        let uneven = fixed;
        let k = Feel::Smooth.stiffness();
        for zeta in [CRITICAL, Feel::Smooth.bounce()] {
            let (mut a, mut b) = (fixed, uneven);
            for _ in 0..9 {
                a.step(k, zeta, 1.0 / 60.0);
            }
            for dt in [0.03, 0.01, 0.025, 0.015, 0.02, 0.02, 0.03] {
                b.step(k, zeta, dt);
            }
            assert!((a.value - b.value).abs() < 0.01, "{zeta}");
            assert!((a.velocity - b.velocity).abs() < 0.05, "{zeta}");
        }
    }

    #[test]
    fn huge_dt_is_clamped() {
        let mut spring = Spring::new(5.0);
        spring.target = 580.0;
        spring.step(Feel::Snappy.stiffness(), Feel::Snappy.bounce(), 0.5);
        assert!(spring.value < 580.0 * 1.1, "{}", spring.value);
        assert!(spring.value > 5.0);
    }

    #[test]
    fn snap_jumps() {
        let mut spring = Spring::new(5.0);
        spring.target = 300.0;
        spring.velocity = 50.0;
        spring.snap();
        assert_eq!(spring.value, 300.0);
        assert_eq!(spring.velocity, 0.0);
        assert!(spring.settled());
    }

    #[test]
    fn size_spring_progress() {
        let mut size = SizeSpring::new(120.0, 5.0);
        size.set_target(540.0, 580.0);
        assert_eq!(size.progress_h(5.0, 580.0), 0.0);
        while !size.settled() {
            size.step(Feel::Smooth.stiffness(), Feel::Smooth.bounce(), 1.0 / 60.0);
        }
        assert_eq!(size.size(), (540.0, 580.0));
        assert_eq!(size.progress_h(5.0, 580.0), 1.0);
    }
}
