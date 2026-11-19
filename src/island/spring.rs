//! Damped springs for the island's motion, stepped at a fixed 120 Hz and interpolated for
//! drawing, so the motion is the same on 60, 120 and 144 Hz displays.
//!
//! Each step uses the closed-form solution of the damped oscillator (unit mass), so a step is
//! exact for any step length and can't blow up or produce NaN. A new target keeps the current
//! position and velocity (`Spring::retarget`): motion bends toward it, never restarts.

/// Stiffness and damping (unit mass).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringConfig {
    pub stiffness: f64,
    pub damping: f64,
}

impl SpringConfig {
    /// Damping ratio: 1 is critically damped, below 1 overshoots.
    #[cfg(test)]
    pub fn zeta(&self) -> f64 {
        self.damping / (2.0 * self.stiffness.max(1e-9).sqrt())
    }
}

/// Every motion constant of the island, in one place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionConfig {
    /// Shape, position, content and shadow. 380 / 28: about 0.35 s to settle, about 4 %
    /// overshoot.
    pub spring: SpringConfig,
    /// Position while dragging: a light lag behind the pointer.
    pub drag: SpringConfig,
    /// Physics step (s).
    pub step: f64,
    /// Longest frame gap simulated at once (a stalled frame doesn't fast-forward far).
    pub max_frame: f64,
    /// Reduce motion: the cross-fade between states (s).
    pub fade: f64,
    /// Strongest squash and stretch (fraction of one axis), and the size velocity (px/s)
    /// that reaches it.
    pub squash_max: f64,
    pub squash_velocity: f64,
    /// Content fades in once the width is this close to its target (smaller / larger).
    pub reveal_at: f64,
    /// Below this content opacity, the next content swaps in.
    pub swap_below: f64,
}

pub const MOTION: MotionConfig = MotionConfig {
    spring: SpringConfig { stiffness: 380.0, damping: 28.0 },
    drag: SpringConfig { stiffness: 1400.0, damping: 75.0 },
    step: 1.0 / 120.0,
    max_frame: 0.1,
    fade: 0.120,
    squash_max: 0.04,
    squash_velocity: 6000.0,
    reveal_at: 0.6,
    swap_below: 0.03,
};

/// One animated value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub pos: f64,
    pub vel: f64,
    pub target: f64,
}

impl Spring {
    pub fn at(v: f64) -> Self {
        Self { pos: v, vel: 0.0, target: v }
    }

    /// Moves toward `target` from where it is, keeping its velocity.
    pub fn retarget(&mut self, target: f64) {
        if target.is_finite() {
            self.target = target;
        }
    }

    /// Jumps to `v` and stops there.
    pub fn snap(&mut self, v: f64) {
        *self = Self::at(v);
    }

    /// Advances `dt` seconds (exact solution of x'' = -k (x - target) - c x').
    pub fn step(&mut self, cfg: SpringConfig, dt: f64) {
        let (k, c) = (cfg.stiffness.max(1e-6), cfg.damping.max(0.0));
        let x0 = self.pos - self.target;
        let v0 = self.vel;
        let w0 = k.sqrt();
        let zeta = c / (2.0 * w0);
        let (x, v) = if (zeta - 1.0).abs() < 1e-6 {
            // Critically damped.
            let e = (-w0 * dt).exp();
            let b = v0 + w0 * x0;
            ((x0 + b * dt) * e, (b - w0 * (x0 + b * dt)) * e)
        } else if zeta < 1.0 {
            let wd = w0 * (1.0 - zeta * zeta).sqrt();
            let e = (-zeta * w0 * dt).exp();
            let (s, co) = (wd * dt).sin_cos();
            let a = x0;
            let b = (v0 + zeta * w0 * x0) / wd;
            let x = e * (a * co + b * s);
            let v = e * ((b * wd - zeta * w0 * a) * co - (a * wd + zeta * w0 * b) * s);
            (x, v)
        } else {
            let r = w0 * (zeta * zeta - 1.0).sqrt();
            let (r1, r2) = (-zeta * w0 + r, -zeta * w0 - r);
            let c1 = (v0 - r2 * x0) / (r1 - r2);
            let c2 = x0 - c1;
            let (e1, e2) = ((r1 * dt).exp(), (r2 * dt).exp());
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        };
        if x.is_finite() && v.is_finite() {
            self.pos = self.target + x;
            self.vel = v;
        } else {
            self.snap(self.target);
        }
    }

    /// Moves toward the target at a constant `rate` (units per second), no overshoot.
    pub fn step_linear(&mut self, rate: f64, dt: f64) {
        let d = self.target - self.pos;
        let m = rate * dt;
        self.pos = if d.abs() <= m { self.target } else { self.pos + m * d.signum() };
        self.vel = 0.0;
    }

    pub fn settled(&self, eps: f64) -> bool {
        (self.pos - self.target).abs() < eps && self.vel.abs() < eps * 10.0
    }

    /// Energy above the rest state (unit mass): kinetic + spring potential.
    #[cfg(test)]
    pub fn energy(&self, cfg: SpringConfig) -> f64 {
        let x = self.pos - self.target;
        0.5 * self.vel * self.vel + 0.5 * cfg.stiffness * x * x
    }
}

/// How a channel moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drive {
    Spring(SpringConfig),
    /// Constant rate (units per second), for reduce motion's fades.
    Linear(f64),
    /// Jumps straight to its target (reduce motion's geometry).
    Snap,
}

/// `N` springs stepped together at a fixed rate, with the previous step kept so drawing can
/// interpolate between the last two steps.
#[derive(Clone, Debug)]
pub struct Springs<const N: usize> {
    pub s: [Spring; N],
    prev: [f64; N],
    pub drive: [Drive; N],
    /// Time not yet simulated (less than one step).
    acc: f64,
    step: f64,
    max_frame: f64,
}

impl<const N: usize> Springs<N> {
    pub fn new(start: [f64; N], drive: Drive, cfg: &MotionConfig) -> Self {
        Self { s: start.map(Spring::at), prev: start, drive: [drive; N], acc: 0.0, step: cfg.step, max_frame: cfg.max_frame }
    }

    /// Simulates `frame_dt` seconds of wall time in fixed steps.
    pub fn advance(&mut self, frame_dt: f64) {
        self.acc += frame_dt.clamp(0.0, self.max_frame);
        while self.acc >= self.step - 1e-9 {
            self.acc -= self.step;
            for i in 0..N {
                self.prev[i] = self.s[i].pos;
                match self.drive[i] {
                    Drive::Spring(cfg) => self.s[i].step(cfg, self.step),
                    Drive::Linear(rate) => self.s[i].step_linear(rate, self.step),
                    Drive::Snap => self.s[i].snap(self.s[i].target),
                }
            }
        }
        self.acc = self.acc.max(0.0);
    }

    /// The value to draw: between the last two steps.
    pub fn value(&self, i: usize) -> f64 {
        let a = (self.acc / self.step).clamp(0.0, 1.0);
        self.prev[i] + (self.s[i].pos - self.prev[i]) * a
    }

    pub fn set_target(&mut self, i: usize, t: f64) {
        if matches!(self.drive[i], Drive::Snap) {
            self.s[i].snap(t);
            self.prev[i] = t;
        } else {
            self.s[i].retarget(t);
        }
    }

    /// Jumps a channel to `v` (no motion).
    pub fn jump(&mut self, i: usize, v: f64) {
        self.s[i].snap(v);
        self.prev[i] = v;
    }

    pub fn settled(&self, eps: f64) -> bool {
        self.s.iter().zip(self.prev).all(|(s, p)| s.settled(eps) && (p - s.pos).abs() < eps)
    }
}

/// Squash and stretch from the size velocity: the scale of the other axis, at most
/// `squash_max` away from 1. Growing wide flattens slightly; shrinking narrows the other way.
pub fn squash(width_velocity: f64, cfg: &MotionConfig) -> f64 {
    let s = (width_velocity / cfg.squash_velocity).clamp(-1.0, 1.0) * cfg.squash_max;
    if s.is_finite() { 1.0 - s } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: SpringConfig = MOTION.spring;

    fn run(s: &mut Spring, secs: f64) {
        let n = (secs / MOTION.step).round() as usize;
        for _ in 0..n {
            s.step(K, MOTION.step);
        }
    }

    #[test]
    fn converges_to_target() {
        let mut s = Spring::at(0.0);
        s.retarget(100.0);
        run(&mut s, 1.0);
        assert!((s.pos - 100.0).abs() < 0.01, "{s:?}");
        assert!(s.vel.abs() < 0.1, "{s:?}");
    }

    #[test]
    fn default_overshoot_and_settle_match_spec() {
        // About 4 % overshoot, settled (within 2 %) in about 0.35 s.
        let mut s = Spring::at(0.0);
        s.retarget(100.0);
        let (mut peak, mut settle) = (0.0f64, 0.0);
        let mut t = 0.0;
        while t < 2.0 {
            s.step(K, MOTION.step);
            t += MOTION.step;
            peak = peak.max(s.pos);
            if (s.pos - 100.0).abs() > 2.0 {
                settle = t;
            }
        }
        let overshoot = peak - 100.0;
        assert!((3.0..=5.0).contains(&overshoot), "overshoot {overshoot}%");
        assert!((0.25..=0.45).contains(&settle), "settles in {settle}s");
        assert!(K.zeta() < 1.0 && K.zeta() > 0.6, "zeta {}", K.zeta());
    }

    #[test]
    fn never_nan_even_with_wild_input() {
        for cfg in [K, SpringConfig { stiffness: 0.0, damping: 0.0 }, SpringConfig { stiffness: 1e9, damping: 1e6 }, SpringConfig { stiffness: 100.0, damping: 20.0 }] {
            let mut s = Spring { pos: 1e6, vel: -1e7, target: -5.0 };
            for dt in [0.0, 1e-9, MOTION.step, 0.5, 10.0] {
                s.step(cfg, dt);
                assert!(s.pos.is_finite() && s.vel.is_finite(), "{cfg:?} dt {dt}: {s:?}");
            }
        }
        let mut s = Spring::at(1.0);
        s.retarget(f64::NAN);
        assert_eq!(s.target, 1.0, "a NaN target is ignored");
    }

    #[test]
    fn energy_decays() {
        let mut s = Spring { pos: 0.0, vel: 500.0, target: 80.0 };
        let mut last = s.energy(K);
        for _ in 0..240 {
            s.step(K, MOTION.step);
            let e = s.energy(K);
            assert!(e <= last + 1e-9, "energy rose {last} -> {e}");
            last = e;
        }
        assert!(last < 1e-3);
    }

    #[test]
    fn retarget_keeps_position_and_velocity() {
        let mut s = Spring::at(0.0);
        s.retarget(100.0);
        run(&mut s, 0.1);
        let (pos, vel) = (s.pos, s.vel);
        assert!(vel > 100.0, "moving fast mid-flight: {vel}");
        s.retarget(-50.0);
        assert_eq!((s.pos, s.vel), (pos, vel), "retarget must not snap or restart");
        // One step later it is still moving the old way (momentum), then turns around.
        s.step(K, MOTION.step);
        assert!(s.pos > pos);
        run(&mut s, 1.5);
        assert!((s.pos + 50.0).abs() < 0.01);
    }

    #[test]
    fn exact_step_independent_of_step_length() {
        let mut a = Spring { pos: 3.0, vel: 40.0, target: 90.0 };
        let mut b = a;
        a.step(K, 0.2);
        for _ in 0..24 {
            b.step(K, 0.2 / 24.0);
        }
        assert!((a.pos - b.pos).abs() < 1e-9 && (a.vel - b.vel).abs() < 1e-7);
    }

    /// Drives a set of springs with frames at `hz`, retargeting at the same moments, and
    /// returns the drawn values sampled at the given times.
    fn simulate(hz: f64, samples: &[f64]) -> Vec<f64> {
        let mut set = Springs::<2>::new([0.0, 36.0], Drive::Spring(K), &MOTION);
        set.set_target(0, 560.0);
        set.set_target(1, 190.0);
        let dt = 1.0 / hz;
        let mut t = 0.0;
        let mut out = Vec::new();
        let mut retargeted = false;
        for &want in samples {
            while t + dt <= want + 1e-9 {
                set.advance(dt);
                t += dt;
                if !retargeted && t >= 0.25 - 1e-9 {
                    // Interrupted mid-flight.
                    set.set_target(0, 148.0);
                    set.set_target(1, 36.0);
                    retargeted = true;
                }
            }
            out.push(set.value(0));
        }
        out
    }

    #[test]
    fn same_motion_at_60_120_144_hz() {
        let samples = [0.5, 1.0, 2.0];
        let a = simulate(60.0, &samples);
        let b = simulate(120.0, &samples);
        let c = simulate(144.0, &samples);
        for i in 0..samples.len() {
            assert!((a[i] - b[i]).abs() < 0.5 && (b[i] - c[i]).abs() < 0.5, "t={} 60:{} 120:{} 144:{}", samples[i], a[i], b[i], c[i]);
        }
        // Same end state.
        assert!((a[2] - 148.0).abs() < 0.05 && (c[2] - 148.0).abs() < 0.05);
    }

    #[test]
    fn interpolation_is_between_steps() {
        let mut set = Springs::<1>::new([0.0], Drive::Spring(K), &MOTION);
        set.set_target(0, 100.0);
        set.advance(MOTION.step * 3.5);
        let v = set.value(0);
        let (lo, hi) = (set.prev[0].min(set.s[0].pos), set.prev[0].max(set.s[0].pos));
        assert!(v >= lo && v <= hi && v > 0.0);
    }

    #[test]
    fn linear_and_snap_drives_never_overshoot() {
        let mut set = Springs::<2>::new([0.0, 0.0], Drive::Snap, &MOTION);
        set.drive[1] = Drive::Linear(1.0 / MOTION.fade);
        set.set_target(0, 300.0);
        assert_eq!(set.value(0), 300.0, "snap jumps at once");
        set.set_target(1, 1.0);
        let mut peak = 0.0f64;
        for _ in 0..30 {
            set.advance(1.0 / 144.0);
            peak = peak.max(set.value(1));
        }
        assert!(peak <= 1.0 + 1e-9);
        assert!((set.value(1) - 1.0).abs() < 1e-9, "a fade finishes in {}s", MOTION.fade);
    }

    #[test]
    fn squash_is_bounded() {
        assert_eq!(squash(0.0, &MOTION), 1.0);
        assert!((squash(1e9, &MOTION) - 0.96).abs() < 1e-9);
        assert!((squash(-1e9, &MOTION) - 1.04).abs() < 1e-9);
        assert_eq!(squash(f64::NAN, &MOTION), 1.0);
    }
}
