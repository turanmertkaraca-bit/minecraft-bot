//! Human parameters, all in **milliseconds**.
//!
//! # Why milliseconds and not ticks
//!
//! The soak harness runs at 4x or 8x to save wall-clock time. If a "250 ms
//! reaction" were stored as 5 ticks, then at 80 TPS it would become 62 ms —
//! instantaneously superhuman, and every human property would silently break
//! exactly when the tests get long enough to matter (FINDINGS #2).
//!
//! So every constant here is wall-clock, and conversion happens at the current
//! tick rate through `mc_types::ms_to_ticks`.

use crate::rng::Rng;

/// Simple visual reaction time, modelled as log-normal.
///
/// Human simple visual reaction times are right-skewed with a long right tail: the
/// median is ~215–250 ms, but 400 ms+ happens. A Gaussian would be symmetric and
/// produce implausibly fast values, so this is log-normal — `median * exp(sigma*z)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReactionModel {
    pub median_ms: f64,
    pub sigma: f64,
    pub min_ms: f64,
}

impl Default for ReactionModel {
    fn default() -> Self {
        ReactionModel {
            median_ms: 250.0,
            sigma: 0.28,
            min_ms: 120.0,
        }
    }
}

impl ReactionModel {
    /// Sample a reaction time. Always at least `min_ms`.
    ///
    /// 120 ms is a hard floor on purpose: no human responds to a visual stimulus
    /// faster than ~100 ms, and a bot that reacts in one tick is caught by any
    /// reaction-time check (tellcheck B8).
    pub fn sample_ms(&self, rng: &mut Rng) -> f64 {
        let z = rng.next_normal();
        (self.median_ms * (self.sigma * z).exp()).max(self.min_ms)
    }

    /// Threat reactions are faster: adrenaline. ~0.72x the median.
    pub fn sample_alert_ms(&self, rng: &mut Rng) -> f64 {
        (self.sample_ms(rng) * 0.72).max(self.min_ms)
    }

    /// Reaction as a whole number of ticks, never fewer than one.
    pub fn tick_delay(&self, rng: &mut Rng, tick_rate: u32) -> u32 {
        let ticks = mc_types::ms_to_ticks(self.sample_ms(rng), tick_rate.max(1));
        (ticks.ceil() as u32).max(1)
    }
}

/// How the agent moves its aim.
///
/// A proportional controller plus deliberate imperfection. The constants are
/// chosen so the result is neither a snap (which looks robotic) nor a spline
/// (which looks robotic in a different way).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AimProfile {
    /// Fraction of the remaining error to close per tick.
    pub gain: f64,
    /// How far past the target an overshoot goes, as a fraction of the step.
    pub overshoot_fraction: f64,
    /// How often an overshoot happens.
    pub overshoot_chance: f64,
    /// Hand tremor, in degrees, **at full error**. Scaled down as the aim settles.
    pub tremor_deg: f64,
    /// How often the hand pauses mid-movement.
    pub pause_chance: f64,
    /// How long such a pause lasts, in milliseconds.
    pub pause_ms: (f64, f64),
}

impl Default for AimProfile {
    fn default() -> Self {
        AimProfile {
            gain: 0.35,
            overshoot_fraction: 0.14,
            overshoot_chance: 0.25,
            tremor_deg: 0.12,
            pause_chance: 0.18,
            pause_ms: (40.0, 130.0),
        }
    }
}

/// Timing of clicks, GUI interactions and idling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputProfile {
    /// Gap between successive clicks, in ms.
    pub click_interval_ms: (f64, f64),
    /// Chance of a misclick per action.
    pub mistake_chance: f64,
    /// Time to read a GUI before acting, in ms.
    pub gui_read_ms: (f64, f64),
    /// Chance per second of going idle.
    pub idle_chance_per_sec: f64,
    /// How long such an idle lasts, in ms.
    pub idle_ms: (f64, f64),
}

impl Default for InputProfile {
    fn default() -> Self {
        InputProfile {
            click_interval_ms: (90.0, 220.0),
            mistake_chance: 0.02,
            gui_read_ms: (180.0, 520.0),
            idle_chance_per_sec: 0.06,
            idle_ms: (600.0, 2600.0),
        }
    }
}

/// How the agent handles timing-sensitive actions that a bot typically gets wrong.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimingProfile {
    /// Extra delay after the cooldown before the next swing, as a fraction. A player
    /// does not click on the exact cooldown tick; they are a few ms late, every time
    /// and by a varying amount.
    pub attack_late_ms: (f64, f64),
    /// Time to switch to a hotbar slot and be ready to use it, in ms.
    pub hotbar_switch_ms: (f64, f64),
    /// Chance of a "double tap" — two quick clicks in a row, which players do and
    /// bots that click on cooldown never do.
    pub double_tap_chance: f64,
    /// Extra pause before eating, in ms. People do not eat instantly.
    pub eat_start_ms: (f64, f64),
}

impl Default for TimingProfile {
    fn default() -> Self {
        TimingProfile {
            attack_late_ms: (10.0, 90.0),
            hotbar_switch_ms: (120.0, 320.0),
            double_tap_chance: 0.08,
            eat_start_ms: (150.0, 450.0),
        }
    }
}

/// How the agent walks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkProfile {
    /// How close to a waypoint counts as "arrived" horizontally, in blocks.
    /// > 0 means corners get cut, like a person's.
    pub waypoint_slack: f64,
    /// Lateral wobble amplitude, in blocks.
    pub wobble: f64,
    /// Chance per waypoint of stopping to look around.
    pub look_around_chance: f64,
    /// Chance of a jump while walking.
    pub jump_chance: f64,
    /// Chance of sprinting on a given stretch.
    pub sprint_chance: f64,
}

impl Default for WalkProfile {
    fn default() -> Self {
        WalkProfile {
            waypoint_slack: 0.35,
            wobble: 0.11,
            look_around_chance: 0.10,
            jump_chance: 0.04,
            sprint_chance: 0.35,
        }
    }
}

/// A complete human profile.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HumanProfile {
    pub reaction: ReactionModel,
    pub aim: AimProfile,
    pub input: InputProfile,
    pub walk: WalkProfile,
    pub timing: TimingProfile,
}

impl HumanProfile {
    /// A cautious player: slower to react, steadier but more hesitant, walks
    /// carefully. Used for the night / underground phases.
    pub fn cautious() -> Self {
        let d = HumanProfile::default();
        HumanProfile {
            reaction: ReactionModel {
                median_ms: 320.0,
                sigma: 0.34,
                min_ms: 140.0,
            },
            aim: AimProfile {
                gain: 0.28,
                tremor_deg: 0.09,
                pause_chance: 0.26,
                ..d.aim
            },
            input: InputProfile {
                gui_read_ms: (280.0, 700.0),
                idle_chance_per_sec: 0.10,
                ..d.input
            },
            timing: TimingProfile {
                attack_late_ms: (25.0, 140.0),
                ..d.timing
            },
            walk: WalkProfile {
                sprint_chance: 0.10,
                look_around_chance: 0.18,
                ..d.walk
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaction_defaults_match_the_spec() {
        let r = ReactionModel::default();
        assert_eq!(r.median_ms, 250.0);
        assert_eq!(r.sigma, 0.28);
        assert_eq!(r.min_ms, 120.0);
    }

    #[test]
    fn reaction_times_are_right_skewed() {
        // The test that matters: mean > median, and CoV > 0.2. A Gaussian model
        // fails the first.
        let r = ReactionModel::default();
        let mut rng = Rng::from_seed(1);
        let n = 20_000;
        let samples: Vec<f64> = (0..n).map(|_| r.sample_ms(&mut rng)).collect();
        let mean = samples.iter().sum::<f64>() / n as f64;
        let mut sorted = samples.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let median = sorted[n / 2];
        let var = samples.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n as f64;
        let cov = var.sqrt() / mean;
        assert!(mean > median, "mean {mean} must exceed median {median}");
        assert!(cov > 0.2, "CoV {cov} too low to be human");
        // And nothing below the floor.
        assert!(samples.iter().all(|s| *s >= 120.0));
        // Median should land near 250.
        assert!((median - 250.0).abs() < 30.0, "median {median}");
    }

    #[test]
    fn reaction_never_goes_below_the_floor() {
        let r = ReactionModel {
            median_ms: 100.0,
            sigma: 1.0,
            min_ms: 120.0,
        };
        let mut rng = Rng::from_seed(2);
        for _ in 0..10_000 {
            assert!(r.sample_ms(&mut rng) >= 120.0);
        }
    }

    #[test]
    fn alert_reactions_are_faster() {
        let r = ReactionModel::default();
        let mut a = Rng::from_seed(7);
        let mut b = Rng::from_seed(7);
        let n = 5000;
        let normal: f64 = (0..n).map(|_| r.sample_ms(&mut a)).sum::<f64>() / n as f64;
        let alert: f64 = (0..n).map(|_| r.sample_alert_ms(&mut b)).sum::<f64>() / n as f64;
        assert!(alert < normal * 0.8, "alert {alert} vs normal {normal}");
        assert!(alert >= 120.0);
    }

    #[test]
    fn tick_delay_is_never_zero() {
        let r = ReactionModel {
            median_ms: 1.0,
            sigma: 0.1,
            min_ms: 1.0,
        };
        let mut rng = Rng::from_seed(3);
        for _ in 0..1000 {
            assert!(r.tick_delay(&mut rng, 20) >= 1);
        }
    }

    #[test]
    fn tick_delay_scales_with_tick_rate_and_preserves_ms() {
        let r = ReactionModel::default();
        let mut rng = Rng::from_seed(5);
        let at20 = r.tick_delay(&mut rng, 20) as f64 * 50.0;
        let mut rng = Rng::from_seed(5);
        let at80 = r.tick_delay(&mut rng, 80) as f64 * 12.5;
        // Quantisation aside, the wall-clock delay is the same.
        assert!((at20 - at80).abs() < 100.0, "{at20} vs {at80}");
    }

    #[test]
    fn aim_profile_defaults_are_restrained() {
        let a = AimProfile::default();
        assert!(a.gain > 0.0 && a.gain < 1.0, "gain must converge, not snap");
        assert!(a.tremor_deg > 0.0 && a.tremor_deg < 1.0);
        assert!(a.overshoot_chance > 0.0 && a.overshoot_chance < 1.0);
        assert!(a.pause_ms.0 < a.pause_ms.1);
    }

    #[test]
    fn cautious_is_slower_and_more_variable() {
        let d = HumanProfile::default();
        let c = HumanProfile::cautious();
        assert!(c.reaction.median_ms > d.reaction.median_ms);
        assert!(c.reaction.sigma > d.reaction.sigma);
        assert!(c.walk.sprint_chance < d.walk.sprint_chance);
        assert!(c.input.idle_chance_per_sec > d.input.idle_chance_per_sec);
    }

    #[test]
    fn timing_profile_is_humanly_sloppy() {
        let t = TimingProfile::default();
        // Never on the exact cooldown tick, always a little late, varying amount.
        assert!(t.attack_late_ms.0 > 0.0 && t.attack_late_ms.1 > t.attack_late_ms.0);
        assert!(
            t.hotbar_switch_ms.0 > 50.0,
            "switching weapons takes a moment"
        );
        assert!(t.double_tap_chance > 0.0 && t.double_tap_chance < 0.5);
        assert!(t.eat_start_ms.0 > 0.0);
    }

    #[test]
    fn cautious_reactions_extend_to_attack_timing() {
        let d = HumanProfile::default();
        let c = HumanProfile::cautious();
        assert!(c.timing.attack_late_ms.1 > d.timing.attack_late_ms.1);
    }

    #[test]
    fn walk_profile_cuts_corners() {
        assert!(WalkProfile::default().waypoint_slack > 0.0);
    }
}
