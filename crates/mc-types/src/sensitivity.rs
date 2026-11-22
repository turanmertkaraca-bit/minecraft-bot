//! The mouse-sensitivity lattice.
//!
//! This is the most important anticheat detail in the project, and the reason a
//! naive bot is detectable no matter how well its aim is smoothed.
//!
//! How vanilla turns mouse movement into rotation:
//!
//! ```text
//! f    = sensitivity * 0.6 + 0.2        (slider stored as 0..=200, i.e. /100)
//! f    = f^3 * 8.0
//! yaw   += raw_dx * f * 0.15
//! pitch += raw_dy * f * 0.15
//! ```
//!
//! `raw_dx` is an **integer** (OS mouse delta in pixels). Therefore every
//! rotation delta a real player ever produces is an exact integer multiple of
//! `f * 0.15`: real client rotation lives on a regular 1-D lattice.
//!
//! A bot emitting arbitrary floats produces values that never land on it. Worse,
//! a naive smooth-aim bot emits deltas that are *too smooth*: human mouse input
//! has micro-jitter and occasional flicks, while a proportional controller
//! produces a decaying exponential.
//!
//! Every rotation this project emits passes through [`MouseLattice::quantize`],
//! which guarantees lattice membership.

/// A vanilla sensitivity slider value, stored as the integer `0..=200` the
/// options screen actually holds (`mouseSensitivity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseSensitivity(u8);

impl MouseSensitivity {
    /// Vanilla default slider position (50%).
    pub const DEFAULT: MouseSensitivity = MouseSensitivity(100);

    pub fn from_slider(percent: u8) -> Self {
        MouseSensitivity(percent.min(200))
    }

    pub fn slider(&self) -> u8 {
        self.0
    }

    /// The `f` multiplier vanilla derives from the slider.
    pub fn factor(&self) -> f64 {
        let sens = (self.0 as f64) / 100.0;
        let f = sens * 0.6 + 0.2;
        f * f * f * 8.0
    }

    /// Degrees of rotation per raw mouse pixel.
    pub fn degrees_per_pixel(&self) -> f64 {
        self.factor() * 0.15
    }
}

impl Default for MouseSensitivity {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Quantiser between "rotation I want" and "mouse movement a player could have
/// produced". Every emitted rotation must pass through here.
#[derive(Debug, Clone, Copy)]
pub struct MouseLattice {
    sens: MouseSensitivity,
}

impl MouseLattice {
    pub fn new(sens: MouseSensitivity) -> Self {
        MouseLattice { sens }
    }

    pub fn sensitivity(&self) -> MouseSensitivity {
        self.sens
    }

    /// Exact rotation delta (degrees) for a whole number of mouse pixels.
    pub fn delta_for_pixels(&self, pixels: i32) -> f32 {
        (pixels as f64 * self.sens.degrees_per_pixel()) as f32
    }

    /// Nearest reachable rotation delta for a desired delta.
    ///
    /// The result is guaranteed to equal `delta_for_pixels(n)` for some integer
    /// `n`, so it is bit-identical to what a mouse-driven client would send.
    pub fn quantize(&self, desired_degrees: f32) -> f32 {
        let dpp = self.sens.degrees_per_pixel();
        if dpp <= 0.0 {
            return 0.0;
        }
        let pixels = (desired_degrees as f64 / dpp).round() as i32;
        self.delta_for_pixels(pixels)
    }

    /// How many mouse pixels would produce `desired_degrees`, rounded.
    pub fn pixels_for(&self, desired_degrees: f32) -> i32 {
        let dpp = self.sens.degrees_per_pixel();
        if dpp <= 0.0 {
            return 0;
        }
        (desired_degrees as f64 / dpp).round() as i32
    }

    /// Smallest non-zero rotation this sensitivity can express (one pixel). No
    /// aim movement may be finer than this: sub-pixel rotation is physically
    /// impossible for a mouse and is a detectable tell.
    pub fn epsilon_degrees(&self) -> f32 {
        self.delta_for_pixels(1)
    }

    /// Whether a delta is exactly expressible (i.e. on the lattice).
    pub fn is_on_lattice(&self, delta_degrees: f32) -> bool {
        let dpp = self.sens.degrees_per_pixel();
        if dpp <= 0.0 {
            return delta_degrees == 0.0;
        }
        let pixels = (delta_degrees as f64 / dpp).round();
        let reconstructed = (pixels * dpp) as f32;
        (reconstructed - delta_degrees).abs() < 1e-5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_sensitivity_matches_vanilla_math() {
        let s = MouseSensitivity::DEFAULT;
        // sens=1.0 -> f = (0.6+0.2)^3 * 8 = 4.096
        assert!((s.factor() - 4.096).abs() < 1e-9, "{}", s.factor());
        assert!((s.degrees_per_pixel() - 0.6144).abs() < 1e-9);
    }

    #[test]
    fn slider_zero_is_slow_but_nonzero() {
        assert!((MouseSensitivity::from_slider(0).factor() - 0.064).abs() < 1e-9);
    }

    #[test]
    fn quantize_output_is_always_on_lattice() {
        let l = MouseLattice::new(MouseSensitivity::DEFAULT);
        for desired in [0.0f32, 0.1, 0.5, 1.0, 3.7, 44.4, 179.9, -12.34] {
            let q = l.quantize(desired);
            assert!(l.is_on_lattice(q), "quantized {q} from {desired} is off-lattice");
        }
    }

    #[test]
    fn quantize_stays_within_half_a_pixel() {
        let l = MouseLattice::new(MouseSensitivity::DEFAULT);
        let e = l.epsilon_degrees();
        for desired in [1.0f32, 5.0, 20.0, -7.5] {
            let q = l.quantize(desired);
            assert!((q - desired).abs() <= e / 2.0 + 1e-4, "{q} too far from {desired}");
        }
    }

    #[test]
    fn pixel_roundtrip() {
        let l = MouseLattice::new(MouseSensitivity::DEFAULT);
        for n in [-50, -7, -1, 0, 1, 7, 50] {
            assert_eq!(l.pixels_for(l.delta_for_pixels(n)), n);
        }
    }

    #[test]
    fn arbitrary_floats_are_off_lattice() {
        let l = MouseLattice::new(MouseSensitivity::DEFAULT);
        // A "smooth aim" value no mouse could produce.
        assert!(!l.is_on_lattice(0.3));
    }

    #[test]
    fn higher_sensitivity_has_a_coarser_lattice() {
        let low = MouseLattice::new(MouseSensitivity::from_slider(20));
        let high = MouseLattice::new(MouseSensitivity::from_slider(200));
        assert!(high.epsilon_degrees() > low.epsilon_degrees());
    }
}
