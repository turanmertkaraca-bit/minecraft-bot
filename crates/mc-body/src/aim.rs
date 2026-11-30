//! Aiming, with the three properties that matter:
//!
//! 1. **Every emitted delta is on the mouse lattice.** There is no code path that
//!    returns an unquantised rotation.
//! 2. **Tremor is scaled by error.** This is FINDINGS #6, and it cost a whole
//!    debugging session: unscaled tremor is an accidental integrator. Near the
//!    target the proportional term shrinks to zero but the tremor does not, so the
//!    angle performs a random walk — and any tiny bias in that walk (the original
//!    had one in pitch) pushes the aim steadily off target. The symptom was an
//!    agent staring at its own feet with pitch pinned at ~74°.
//! 3. **Pauses happen.** A hand that moves perfectly every tick is a servo.
//!
//! The controller is deliberately *not* a spline and *not* a snap: it closes a
//! fraction of the error per tick, with rate limiting, sub-movements and the
//! occasional overshoot.

use mc_types::{Angle, MouseLattice, Vec3};

use crate::profile::AimProfile;
use crate::rng::Rng;

/// The state of one aim movement.
#[derive(Debug, Clone)]
pub struct AimController {
    current: Angle,
    profile: AimProfile,
    lattice: MouseLattice,
    /// Ticks remaining in a mid-movement pause.
    pause_remaining: u32,
    /// Tremor phase, advanced each tick so the noise is smooth-ish rather than
    /// white (a hand shakes continuously, it does not resample from noise).
    tremor_phase: f64,
    /// Whether the current movement has already overshot.
    overshot: bool,
}

/// What the aim did this tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AimStep {
    /// The new absolute angle. Its delta from the previous one is on-lattice.
    pub new_angle: Angle,
    /// Yaw change, exactly as sent.
    pub yaw_delta: f32,
    /// Pitch change, exactly as sent.
    pub pitch_delta: f32,
    /// True if the hand paused this tick (no movement).
    pub paused: bool,
    /// Remaining angular error, in degrees.
    pub error_deg: f32,
    /// Within tolerance of the target.
    pub converged: bool,
}

impl AimController {
    pub fn new(start: Angle, lattice: MouseLattice, profile: AimProfile) -> Self {
        AimController {
            current: start,
            profile,
            lattice,
            pause_remaining: 0,
            tremor_phase: 0.0,
            overshot: false,
        }
    }

    pub fn current(&self) -> Angle {
        self.current
    }

    pub fn lattice(&self) -> &MouseLattice {
        &self.lattice
    }

    pub fn profile(&self) -> &AimProfile {
        &self.profile
    }

    /// How close counts as aimed. 1.2° is inside a block face at typical reach.
    pub fn tolerance_deg(&self) -> f32 {
        1.2
    }

    /// Aim at an absolute angle. This is the primitive; `step_at` is the ergonomic
    /// form used by the executor.
    pub fn step(
        &mut self,
        target: Angle,
        max_turn_deg: f32,
        tick_rate: u32,
        rng: &mut Rng,
    ) -> AimStep {
        let err = self.current.angular_distance_to(&target);
        if err <= self.tolerance_deg() {
            // Settled. Emit no rotation at all: a converged aim must be *still*,
            // not jittering around the target.
            self.overshot = false;
            self.pause_remaining = 0;
            return AimStep {
                new_angle: self.current,
                yaw_delta: 0.0,
                pitch_delta: 0.0,
                paused: false,
                error_deg: err,
                converged: true,
            };
        }

        // Mid-movement pause: do nothing this tick.
        if self.pause_remaining > 0 {
            self.pause_remaining -= 1;
            return AimStep {
                new_angle: self.current,
                yaw_delta: 0.0,
                pitch_delta: 0.0,
                paused: true,
                error_deg: err,
                converged: false,
            };
        }

        // FIXME-free note: this is where a naive implementation adds tremor to the
        // *desired* angle every tick. We scale it by error instead.
        let scale = ((err as f64) / 8.0).min(1.0);

        // Desired movement vector in angle space.
        let mut dyaw = self.current.yaw_delta_to(&target) as f64;
        let mut dpitch = self.current.pitch_delta_to(&target) as f64;

        // Proportional step.
        dyaw *= self.profile.gain;
        dpitch *= self.profile.gain;

        // Overshoot: push a little past on purpose, once per movement.
        if !self.overshot && err > 8.0 && rng.chance(self.profile.overshoot_chance) {
            dyaw *= 1.0 + self.profile.overshoot_fraction;
            dpitch *= 1.0 + self.profile.overshoot_fraction;
            self.overshot = true;
        }

        // Error-scaled tremor. Smooth, because a hand does not resample noise.
        self.tremor_phase += 0.7;
        let wob = self.profile.tremor_deg * scale;
        let tremor_yaw = wob * self.tremor_phase.sin();
        let tremor_pitch = wob * (self.tremor_phase * 1.31).cos();
        dyaw += tremor_yaw;
        dpitch += tremor_pitch;

        // Random sub-movement pause.
        if rng.chance(self.profile.pause_chance * scale) {
            let ms = rng.range_f64(self.profile.pause_ms.0, self.profile.pause_ms.1);
            self.pause_remaining =
                (mc_types::ms_to_ticks(ms, tick_rate.max(1)).round() as u32).max(1);
        }

        // Rate limit BEFORE quantising: reproject the vector if it is too long.
        let (dyaw, dpitch) = limit_turn(dyaw, dpitch, max_turn_deg as f64);

        // Quantise each axis onto the mouse lattice. This is the only place a
        // rotation value is produced, so off-lattice output is impossible.
        let qyaw = self.lattice.quantize(dyaw as f32);
        let qpitch = self.lattice.quantize(dpitch as f32);

        let new = Angle::new(self.current.yaw() + qyaw, self.current.pitch() + qpitch);
        let yaw_delta = mc_types::wrap_degrees(new.yaw() - self.current.yaw());
        let pitch_delta = new.pitch() - self.current.pitch();
        self.current = new;

        let error_deg = self.current.angular_distance_to(&target);
        AimStep {
            new_angle: new,
            yaw_delta,
            pitch_delta,
            paused: false,
            error_deg,
            converged: error_deg <= self.tolerance_deg(),
        }
    }

    /// Aim at a world point from `eye`. The workhorse for digging and placing.
    pub fn step_at(
        &mut self,
        eye: Vec3,
        target: Vec3,
        max_turn_deg: f32,
        tick_rate: u32,
        rng: &mut Rng,
    ) -> AimStep {
        self.step(Angle::looking_at(eye, target), max_turn_deg, tick_rate, rng)
    }

    /// Aim jumps straight to a target, used when teleporting in tests.
    pub fn snap_to(&mut self, angle: Angle) {
        self.current = angle;
    }
}

/// Scale a 2-D turn vector down to `max` degrees of total rotation.
fn limit_turn(dyaw: f64, dpitch: f64, max: f64) -> (f64, f64) {
    let len = (dyaw * dyaw + dpitch * dpitch).sqrt();
    if len <= max || len < 1e-12 {
        return (dyaw, dpitch);
    }
    let k = max / len;
    (dyaw * k, dpitch * k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_types::MouseSensitivity;

    fn lattice() -> MouseLattice {
        MouseLattice::new(MouseSensitivity::DEFAULT)
    }

    fn controller(start: Angle) -> AimController {
        AimController::new(start, lattice(), AimProfile::default())
    }

    #[test]
    fn reaches_a_target_in_more_than_three_ticks() {
        let mut c = controller(Angle::new(0.0, 0.0));
        let target = Angle::new(40.0, 20.0);
        let mut rng = Rng::from_seed(1);
        let mut ticks = 0;
        let mut converged = false;
        for _ in 0..200 {
            ticks += 1;
            let s = c.step(target, 110.0, 20, &mut rng);
            if s.converged {
                converged = true;
                break;
            }
        }
        assert!(converged, "never converged");
        assert!(
            ticks > 3,
            "converged in {ticks} ticks — that is a snap, not a hand"
        );
    }

    #[test]
    fn every_emitted_delta_is_on_the_lattice() {
        let l = lattice();
        let mut c = controller(Angle::new(-100.0, 10.0));
        let mut rng = Rng::from_seed(2);
        let mut prev = c.current();
        for i in 0..2000 {
            // Wander the target around so the aim never settles for long.
            let target = Angle::new(
                (i as f32 * 7.0).sin() * 150.0,
                (i as f32 * 3.0).cos() * 80.0,
            );
            let s = c.step(target, 110.0, 20, &mut rng);
            let d_yaw = mc_types::wrap_degrees(s.new_angle.yaw() - prev.yaw());
            let d_pitch = s.new_angle.pitch() - prev.pitch();
            assert!(
                crate_is_on_lattice(&l, d_yaw, prev.yaw(), s.new_angle.yaw()),
                "yaw delta {d_yaw} off-lattice at tick {i}"
            );
            assert!(
                crate_is_on_lattice(&l, d_pitch, prev.pitch(), s.new_angle.pitch()),
                "pitch delta {d_pitch} off-lattice at tick {i}"
            );
            prev = s.new_angle;
        }
    }

    /// Local copy of the magnitude-aware lattice test, so this crate's test does
    /// not depend on `mc-conformance` (only the lib does).
    fn crate_is_on_lattice(l: &MouseLattice, delta: f32, from: f32, to: f32) -> bool {
        // A clamped pitch is excused exactly as in `mc-conformance`.
        if (to - mc_types::Angle::MAX_PITCH).abs() <= 1e-6 && delta > 0.0 {
            return true;
        }
        if (to - mc_types::Angle::MIN_PITCH).abs() <= 1e-6 && delta < 0.0 {
            return true;
        }
        let dpp = l.sensitivity().degrees_per_pixel();
        let px = (delta as f64 / dpp).round();
        let tol = 4.0 * f32::EPSILON as f64 * ((from as f64).abs() + (to as f64).abs()).max(1.0);
        (px * dpp - delta as f64).abs() <= tol
    }

    #[test]
    fn never_exceeds_the_turn_cap() {
        let mut c = controller(Angle::new(-179.0, -89.0));
        let mut rng = Rng::from_seed(3);
        for i in 0..1000 {
            let target = Angle::new((i as f32).cos() * 179.0, (i as f32).sin() * 89.0);
            let s = c.step(target, 110.0, 20, &mut rng);
            let turn = (s.yaw_delta * s.yaw_delta + s.pitch_delta * s.pitch_delta).sqrt();
            assert!(turn <= 110.0 + 0.7, "turn {turn} exceeded cap at {i}");
            assert!(!s.yaw_delta.is_nan() && !s.pitch_delta.is_nan());
        }
    }

    #[test]
    fn step_sizes_vary() {
        // CoV > 0.05: a proportional controller alone would produce a smooth
        // exponential decay, which is itself a tell. Tremor and pauses add variance.
        let mut c = controller(Angle::new(0.0, 0.0));
        let target = Angle::new(60.0, 30.0);
        let mut rng = Rng::from_seed(4);
        let mut sizes = Vec::new();
        for _ in 0..60 {
            let s = c.step(target, 110.0, 20, &mut rng);
            let size = (s.yaw_delta * s.yaw_delta + s.pitch_delta * s.pitch_delta).sqrt() as f64;
            if size > 0.0 {
                sizes.push(size);
            }
            if s.converged {
                break;
            }
        }
        assert!(sizes.len() > 3, "too few movements: {}", sizes.len());
        let mean = sizes.iter().sum::<f64>() / sizes.len() as f64;
        let var = sizes.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / sizes.len() as f64;
        let cov = var.sqrt() / mean;
        assert!(cov > 0.05, "CoV {cov} too low — that is a servo");
    }

    #[test]
    fn tremor_does_not_drift_the_aim_away() {
        // FINDINGS #6. With unscaled tremor, holding a target makes the aim walk
        // away. Here, sitting on target for 500 ticks must stay put.
        let mut c = controller(Angle::new(15.0, 5.0));
        let target = Angle::new(15.0, 5.0);
        let mut rng = Rng::from_seed(5);
        for _ in 0..500 {
            let s = c.step(target, 110.0, 20, &mut rng);
            assert!(s.error_deg <= 1.2 + 1e-4, "drifted to {} deg", s.error_deg);
        }
    }

    #[test]
    fn tremor_is_scaled_by_error() {
        // Far away: real tremor. On target: silence.
        let mut far = controller(Angle::new(0.0, 0.0));
        let mut rng = Rng::from_seed(6);
        let mut saw_movement = false;
        for _ in 0..5 {
            if far
                .step(Angle::new(90.0, 0.0), 110.0, 20, &mut rng)
                .yaw_delta
                != 0.0
            {
                saw_movement = true;
            }
        }
        assert!(saw_movement);

        let mut on = controller(Angle::new(0.0, 0.0));
        for _ in 0..100 {
            let s = on.step(Angle::new(0.0, 0.0), 110.0, 20, &mut rng);
            assert_eq!(s.yaw_delta, 0.0);
            assert_eq!(s.pitch_delta, 0.0);
            assert!(s.converged);
        }
    }

    #[test]
    fn sometimes_pauses_mid_movement() {
        let mut c = controller(Angle::new(0.0, 0.0));
        let target = Angle::new(120.0, 40.0);
        let mut rng = Rng::from_seed(7);
        let mut pauses = 0;
        for _ in 0..400 {
            if c.step(target, 110.0, 20, &mut rng).paused {
                pauses += 1;
            }
        }
        assert!(pauses > 0, "a hand that never pauses is a servo");
    }

    #[test]
    fn same_seed_same_trace() {
        let run = |seed| {
            let mut c = controller(Angle::new(0.0, 0.0));
            let mut rng = Rng::from_seed(seed);
            let mut out = Vec::new();
            for _ in 0..50 {
                let s = c.step(Angle::new(70.0, -30.0), 110.0, 20, &mut rng);
                out.push((s.new_angle.yaw().to_bits(), s.new_angle.pitch().to_bits()));
            }
            out
        };
        assert_eq!(run(11), run(11));
        assert_ne!(run(11), run(12));
    }

    #[test]
    fn different_seeds_produce_different_good_aim() {
        // Both must converge; they differ in path, not in quality.
        for seed in 0..20 {
            let mut c = controller(Angle::new(0.0, 0.0));
            let target = Angle::new(30.0, 10.0);
            let mut rng = Rng::from_seed(seed);
            let mut converged = false;
            for _ in 0..100 {
                if c.step(target, 110.0, 20, &mut rng).converged {
                    converged = true;
                    break;
                }
            }
            assert!(converged, "seed {seed} failed to converge");
        }
    }

    #[test]
    fn aiming_at_a_world_point_uses_the_eye_height() {
        let mut c = controller(Angle::new(0.0, 0.0));
        let eye = Vec3::new(0.5, 65.62, 0.5);
        let block_centre = Vec3::new(3.5, 64.5, 0.5);
        let mut rng = Rng::from_seed(8);
        for _ in 0..100 {
            if c.step_at(eye, block_centre, 110.0, 20, &mut rng).converged {
                break;
            }
        }
        let expect = Angle::looking_at(eye, block_centre);
        assert!(c.current().is_within(&expect, 1.5), "aim {:?}", c.current());
        // It must be looking slightly *down* at a block below eye level.
        assert!(c.current().pitch() > 0.0);
    }

    #[test]
    fn converged_aim_is_still() {
        let mut c = controller(Angle::new(20.0, 5.0));
        let target = Angle::new(20.0, 5.0);
        let mut rng = Rng::from_seed(9);
        let a = c.step(target, 110.0, 20, &mut rng);
        let b = c.step(target, 110.0, 20, &mut rng);
        assert_eq!(a.new_angle, b.new_angle);
        assert_eq!(b.yaw_delta, 0.0);
    }

    #[test]
    fn limit_turn_reprojects_long_vectors() {
        let (y, p) = limit_turn(300.0, 400.0, 110.0);
        assert!(((y * y + p * p).sqrt() - 110.0).abs() < 1e-9);
        let (y2, p2) = limit_turn(3.0, 4.0, 110.0);
        assert_eq!((y2, p2), (3.0, 4.0), "short vectors are untouched");
    }
}
