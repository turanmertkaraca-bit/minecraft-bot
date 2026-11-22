//! Angles that match vanilla exactly.
//!
//! Two details matter for anticheat safety:
//!
//! 1. Vanilla stores yaw/pitch as `f32`. Every value we send is rounded to `f32`
//!    precision; sending `f64`-derived values that cannot be represented in
//!    `f32` is a subtle statistical tell.
//! 2. Vanilla wraps yaw into `[-180, 180)` and clamps pitch to `[-90, 90]`.

use crate::vec::Vec3;

/// Normalise a yaw into `[-180, 180)` exactly as the vanilla client does.
pub fn wrap_degrees(v: f32) -> f32 {
    let mut v = v % 360.0;
    if v >= 180.0 {
        v -= 360.0;
    }
    if v < -180.0 {
        v += 360.0;
    }
    v
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Angle {
    yaw: f32,
    pitch: f32,
}

impl Angle {
    pub const MIN_PITCH: f32 = -90.0;
    pub const MAX_PITCH: f32 = 90.0;

    pub fn new(yaw: f32, pitch: f32) -> Self {
        Angle {
            yaw: wrap_degrees(yaw),
            pitch: pitch.clamp(Self::MIN_PITCH, Self::MAX_PITCH),
        }
    }

    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    /// Unit look vector from yaw/pitch, matching vanilla `Vec3.fromRotation`.
    pub fn direction(&self) -> Vec3 {
        let yaw = (self.yaw as f64).to_radians();
        let pitch = (self.pitch as f64).to_radians();
        Vec3::new(
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        )
    }

    /// The angle that looks from `from` at `to`.
    pub fn looking_at(from: Vec3, to: Vec3) -> Self {
        let d = to - from;
        let horizontal = d.horizontal_length();
        let yaw = (d.z.atan2(d.x).to_degrees() - 90.0) as f32;
        let pitch = (-(d.y.atan2(horizontal)).to_degrees()) as f32;
        Angle::new(yaw, pitch)
    }

    /// Signed shortest angular delta on yaw, in degrees.
    pub fn yaw_delta_to(&self, target: &Angle) -> f32 {
        wrap_degrees(target.yaw - self.yaw)
    }

    pub fn pitch_delta_to(&self, target: &Angle) -> f32 {
        target.pitch - self.pitch
    }

    pub fn angular_distance_to(&self, target: &Angle) -> f32 {
        let dy = self.yaw_delta_to(target);
        let dp = self.pitch_delta_to(target);
        (dy * dy + dp * dp).sqrt()
    }

    pub fn is_within(&self, target: &Angle, tol_deg: f32) -> bool {
        self.angular_distance_to(target) <= tol_deg
    }
}

/// Yaw pointing from `from` to `to`, ignoring pitch.
pub fn yaw_to(from: Vec3, to: Vec3) -> f32 {
    Angle::looking_at(from, to).yaw()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_matches_vanilla_semantics() {
        assert_eq!(wrap_degrees(0.0), 0.0);
        assert_eq!(wrap_degrees(180.0), -180.0);
        assert_eq!(wrap_degrees(-180.0), -180.0);
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(360.0), 0.0);
        assert_eq!(wrap_degrees(540.0), -180.0);
        assert_eq!(wrap_degrees(-190.0), 170.0);
    }

    #[test]
    fn pitch_is_clamped() {
        assert_eq!(Angle::new(0.0, 100.0).pitch(), 90.0);
        assert_eq!(Angle::new(0.0, -100.0).pitch(), -90.0);
    }

    #[test]
    fn direction_axis_alignments() {
        // yaw 0 looks toward +Z in vanilla
        let d = Angle::new(0.0, 0.0).direction();
        assert!((d.z - 1.0).abs() < 1e-6, "{d:?}");
        assert!(d.x.abs() < 1e-6, "{d:?}");
        // pitch -90 looks straight up
        assert!((Angle::new(0.0, -90.0).direction().y - 1.0).abs() < 1e-6);
        // pitch +90 looks straight down
        assert!((Angle::new(0.0, 90.0).direction().y + 1.0).abs() < 1e-6);
    }

    #[test]
    fn looking_at_roundtrips() {
        let from = Vec3::new(0.5, 64.0, 0.5);
        for (x, y, z) in [(10.0, 64.0, 0.5), (-10.0, 70.0, 3.0), (0.5, 60.0, -8.0), (3.0, 64.0, 3.0)] {
            let to = Vec3::new(x, y, z);
            let a = Angle::looking_at(from, to);
            let d = a.direction();
            let expect = (to - from).normalized();
            assert!((d - expect).length() < 2e-3, "{d:?} vs {expect:?}");
        }
    }

    #[test]
    fn yaw_delta_is_shortest_path() {
        let a = Angle::new(170.0, 0.0);
        let b = Angle::new(-170.0, 0.0);
        assert!((a.yaw_delta_to(&b) - 20.0).abs() < 1e-4);
    }
}
