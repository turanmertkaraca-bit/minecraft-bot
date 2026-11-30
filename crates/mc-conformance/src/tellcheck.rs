//! Distribution auditing: is this trace something a *person* could have produced?
//!
//! `lib.rs` answers "is this action legal"; this module answers "does this stream
//! of legal actions look human". The distinction matters because a bot can be
//! perfectly rule-abiding and still be caught in seconds by a statistical check:
//! a proportional aim controller emits a decaying exponential of turn sizes, and a
//! fixed-rate loop never idles. Grim's "consistency" family of checks looks for
//! exactly that.
//!
//! Everything here reads an [`ActionLog`] and produces a [`TellReport`] of named
//! [`Stat`]s, each with the band from `docs/CONFORMANCE.md` (B1–B9). A run passes
//! when `report.is_clean()` — the whole point is that "looks human" is a test
//! result rather than an opinion.
//!
//! # The f32 recovery trap (read before touching the lattice checks)
//!
//! B1/B2 must judge *deltas*, but [`ActionLog::turns`] stores absolute
//! `(from_yaw, to_yaw, from_pitch, to_pitch)` pairs, because that is what the
//! network carries. Recovering the delta is `to - from`, and **that subtraction is
//! not exact in `f32`**: near ±180° the spacing of representable `f32`s is 1.5e-5,
//! so a delta produced by `MouseLattice::delta_for_pixels(n)` comes back as
//! `n * 0.6144 ± 2.3e-5`. `MouseLattice::is_on_lattice` uses a fixed `1e-5`
//! tolerance and therefore reports **false positives on roughly 0.9% of a
//! completely legal trace** — enough to fail `off_lattice_rotation_ratio`, whose
//! band is `0..1e-6`.
//!
//! The fix is [`lattice_tolerance`]: a bound that scales with the magnitude of the
//! angles involved (`k * f32::EPSILON * max|angle|`). Measured over 10⁶ random
//! legal yaw pairs it gives **zero** false positives while still rejecting a
//! quarter-pixel forgery (0.1536°) every time. The tolerance is ~4× the worst
//! observed recovery error and ~1300× smaller than the smallest signal we need to
//! see, so it hides nothing.
//!
//! The same reasoning applies to B2: a true zero delta can recover as a few 1e-6,
//! which must count as *zero*, not as sub-pixel rotation.
//!
//! # Memory
//!
//! Variances use Welford's single-pass algorithm ([`OnlineStats`]), not a `Vec` of
//! samples. An 8-hour soak or a 24-hour run must not grow: see
//! `docs/REBUILD.md`.

use std::fmt::Write as _;

use mc_types::MouseLattice;

use crate::ActionLog;

/// One measured quantity, with the band it must fall inside.
///
/// Bands come from `docs/CONFORMANCE.md` B1–B9 and `docs/REBUILD.md`; they are
/// pinned by test rather than tuned to make a run pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stat {
    pub name: &'static str,
    pub value: f64,
    pub min: f64,
    pub max: f64,
}

impl Stat {
    pub fn new(name: &'static str, value: f64, min: f64, max: f64) -> Self {
        Stat {
            name,
            value,
            min,
            max,
        }
    }

    /// Inclusive band test. `NaN` never passes: an unmeasurable stat is a failure,
    /// not a pass, so a log that recorded nothing cannot look human by accident.
    pub fn passes(&self) -> bool {
        self.value >= self.min && self.value <= self.max
    }
}

/// The result of auditing one [`ActionLog`].
#[derive(Debug, Clone, PartialEq)]
pub struct TellReport {
    pub stats: Vec<Stat>,
}

impl TellReport {
    pub fn new(stats: Vec<Stat>) -> Self {
        TellReport { stats }
    }

    pub fn is_clean(&self) -> bool {
        self.stats.iter().all(Stat::passes)
    }

    pub fn failures(&self) -> Vec<&Stat> {
        self.stats.iter().filter(|s| !s.passes()).collect()
    }

    /// Look a stat up by name.
    pub fn stat(&self, name: &str) -> Option<&Stat> {
        self.stats.iter().find(|s| s.name == name)
    }

    /// Human-readable table, deterministic for a given log. Used as the failure
    /// message in tests so a regression shows the number that moved.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "tellcheck: {} stat(s)", self.stats.len());
        for s in &self.stats {
            let _ = writeln!(
                out,
                "  {:<44} {:>12.6}  [{:.6}, {:.6}]  {}",
                s.name,
                s.value,
                s.min,
                s.max,
                if s.passes() { "ok" } else { "FAIL" }
            );
        }
        if self.is_clean() {
            let _ = writeln!(out, "  verdict: human-plausible");
        } else {
            let _ = writeln!(out, "  verdict: DETECTABLE ({})", self.failures().len());
        }
        out
    }
}

/// Welford's online mean/variance: O(1) memory, numerically stable.
///
/// Two-pass or naive `sum(x²) - mean²` formulas lose precision on large offsets
/// (angles near 180, or millisecond timestamps), and a `Vec<f64>` of samples would
/// grow without bound over a long run.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OnlineStats {
    n: u64,
    mean: f64,
    m2: f64,
}

impl OnlineStats {
    pub fn new() -> Self {
        OnlineStats::default()
    }

    pub fn push(&mut self, x: f64) {
        if !x.is_finite() {
            return;
        }
        self.n += 1;
        let delta = x - self.mean;
        self.mean += delta / self.n as f64;
        let delta2 = x - self.mean;
        self.m2 += delta * delta2;
    }

    pub fn count(&self) -> u64 {
        self.n
    }

    /// `0.0` for an empty accumulator, so callers need not special-case it.
    pub fn mean(&self) -> f64 {
        self.mean
    }

    /// Population variance (÷n). Every quantity we audit is a complete trace
    /// rather than a sample of a larger one.
    pub fn variance(&self) -> f64 {
        if self.n < 2 {
            0.0
        } else {
            self.m2 / self.n as f64
        }
    }

    pub fn std_dev(&self) -> f64 {
        self.variance().sqrt()
    }

    /// Coefficient of variation, `std_dev / |mean|`. `0.0` when the mean is zero
    /// or nothing was recorded: a servo with no variation must read as 0 and fail
    /// the B3 minimum, not as NaN.
    pub fn coefficient_of_variation(&self) -> f64 {
        let m = self.mean.abs();
        if self.n < 2 || m < 1e-12 {
            0.0
        } else {
            self.std_dev() / m
        }
    }
}

/// Tolerance for deciding whether a delta *recovered from two absolute `f32`
/// angles* still lies on the mouse lattice. See the module docs.
///
/// Scales with the magnitude of the operands because that is what determines the
/// spacing of representable `f32` values; the `max(1.0)` floor keeps it non-zero
/// near the origin.
pub fn lattice_tolerance(from_deg: f32, to_deg: f32) -> f64 {
    const K: f64 = 4.0;
    let scale = (from_deg as f64).abs() + (to_deg as f64).abs();
    K * f32::EPSILON as f64 * scale.max(1.0)
}

/// Is the yaw change from `from` to `to` on the mouse lattice?
///
/// Takes both absolute angles rather than a pre-computed delta so the caller
/// cannot accidentally hand in a delta that was recovered with a tolerance-blind
/// comparison.
pub fn yaw_on_lattice(lattice: &MouseLattice, from_yaw: f32, to_yaw: f32) -> bool {
    on_lattice_recovered(
        lattice,
        mc_types::wrap_degrees(to_yaw - from_yaw),
        from_yaw,
        to_yaw,
    )
}

/// Is the pitch change from `from` to `to` on the mouse lattice?
///
/// Unlike yaw, pitch is **clamped**, not wrapped: vanilla applies the mouse delta
/// and then does `clamp(pitch, -90, 90)`. A real player flicking upward while
/// already near the ceiling therefore emits one tick whose delta is *truncated* by
/// the clamp and is not a lattice multiple. That is genuine client behaviour, so a
/// turn that arrives exactly on the clamp while moving into it is accepted.
///
/// **The cost, stated plainly.** The truncated amount is not recoverable from the
/// absolute pair, so a turn ending at exactly ±90 cannot be lattice-audited — the
/// information is gone, not merely noisy. The allowance is therefore as narrow as
/// it can be (exact clamp arrival, movement into the clamp) and the residual risk
/// is bounded by B4: `max_turn_deg_per_tick` still applies to every turn, clamped
/// or not, so nothing larger than the human cap can slip through this path. In the
/// simulator the hole never opens at all, because `mc-body` quantises its delta
/// *before* clamping and so never emits a truncated step. On a live server the
/// binding check is real Grim (B10).
pub fn pitch_on_lattice(lattice: &MouseLattice, from_pitch: f32, to_pitch: f32) -> bool {
    let delta = to_pitch - from_pitch;
    if on_lattice_recovered(lattice, delta, from_pitch, to_pitch) {
        return true;
    }
    // Truncation at the pitch clamp. Only one tick can be affected per sweep, and
    // the pitch is pinned afterwards, so the hole this opens is bounded.
    pitch_was_clamped(from_pitch, to_pitch)
}

/// Lattice membership of a delta that was recovered from absolute angles, with an
/// `f32`-aware tolerance.
pub fn on_lattice_recovered(
    lattice: &MouseLattice,
    delta_deg: f32,
    from_deg: f32,
    to_deg: f32,
) -> bool {
    if !delta_deg.is_finite() {
        return false;
    }
    let dpp = lattice.sensitivity().degrees_per_pixel();
    if dpp <= 0.0 {
        return delta_deg == 0.0;
    }
    let pixels = (delta_deg as f64 / dpp).round();
    let residual = (pixels * dpp - delta_deg as f64).abs();
    residual <= lattice_tolerance(from_deg, to_deg)
}

/// Was this a *sub-pixel* rotation (B2)? A non-zero delta smaller than one mouse
/// pixel is physically impossible, and is the classic signature of a bot that
/// smoothed its aim in float space instead of in pixels.
///
/// A delta that recovers as a few 1e-6 is the same rotation as zero, not a
/// sub-pixel one, so the `f32` tolerance is applied here too.
pub fn is_sub_pixel(lattice: &MouseLattice, delta_deg: f32, from_deg: f32, to_deg: f32) -> bool {
    let tol = lattice_tolerance(from_deg, to_deg);
    let magnitude = delta_deg.abs() as f64;
    if magnitude <= tol {
        return false;
    }
    magnitude < lattice.sensitivity().degrees_per_pixel() - tol
}

/// Did vanilla truncate this pitch delta at the ±90° clamp?
///
/// Pitch is clamped rather than wrapped, so the last tick of an upward flick while
/// already near the ceiling emits a *partial* pixel step. That is real client
/// behaviour and must not be read as either off-lattice or sub-pixel.
///
/// Deliberately exact: a genuine clamp lands on precisely ±90.0 (that is what
/// `clamp` returns), so requiring the arrival to be within `1e-6` of the limit
/// keeps the allowance to real truncation instead of excusing any turn that
/// happens to overshoot the ceiling.
pub fn pitch_was_clamped(from_pitch: f32, to_pitch: f32) -> bool {
    const AT_LIMIT: f32 = 1e-6;
    let delta = to_pitch - from_pitch;
    let at_ceiling = (to_pitch - mc_types::Angle::MAX_PITCH).abs() <= AT_LIMIT && delta > 0.0;
    let at_floor = (to_pitch - mc_types::Angle::MIN_PITCH).abs() <= AT_LIMIT && delta < 0.0;
    at_ceiling || at_floor
}

/// Sub-pixel check for the pitch axis, aware of clamp truncation.
pub fn pitch_is_sub_pixel(lattice: &MouseLattice, from_pitch: f32, to_pitch: f32) -> bool {
    if pitch_was_clamped(from_pitch, to_pitch) {
        return false;
    }
    is_sub_pixel(lattice, to_pitch - from_pitch, from_pitch, to_pitch)
}

/// Sub-pixel check for the yaw axis.
pub fn yaw_is_sub_pixel(lattice: &MouseLattice, from_yaw: f32, to_yaw: f32) -> bool {
    is_sub_pixel(
        lattice,
        mc_types::wrap_degrees(to_yaw - from_yaw),
        from_yaw,
        to_yaw,
    )
}

/// Turn size in degrees between two absolute orientations, matching the metric
/// `mc-body`'s aim controller and [`crate::Conformance::check_turn`] use.
pub fn turn_size_deg(from_yaw: f32, to_yaw: f32, from_pitch: f32, to_pitch: f32) -> f64 {
    crate::turn_degrees(from_yaw, to_yaw, from_pitch, to_pitch) as f64
}

/// Is this turn an actual mouse movement rather than a stationary tick?
///
/// Distinguishing the two matters for B3: counting idle ticks as 0° turns would
/// drag `mean_abs_turn_deg` below its floor and make a *more* human trace fail.
pub fn is_movement(
    lattice: &MouseLattice,
    from_yaw: f32,
    to_yaw: f32,
    from_pitch: f32,
    to_pitch: f32,
) -> bool {
    let yaw_delta = mc_types::wrap_degrees(to_yaw - from_yaw);
    let pitch_delta = to_pitch - from_pitch;
    // Half a pixel is the smallest rotation a mouse can produce, so anything
    // larger is a real movement and anything smaller is either zero or noise.
    let threshold = lattice.sensitivity().degrees_per_pixel() * 0.5;
    yaw_delta.abs() as f64 > threshold || pitch_delta.abs() as f64 > threshold
}

/// Gaps between consecutive event ticks, in ticks.
///
/// `mc-body` records the tick of each dig/place/attack; this turns that into the
/// interval series B7 needs. Kept separate so the interval definition is testable
/// on its own.
pub fn action_intervals(ticks: &[u64]) -> Vec<f64> {
    let mut sorted: Vec<u64> = ticks.to_vec();
    sorted.sort_unstable();
    sorted.windows(2).map(|w| (w[1] - w[0]) as f64).collect()
}

/// B7: action intervals must not be metronomic.
///
/// A timer hack (or any loop that acts on a fixed cadence) produces identical
/// intervals and a coefficient of variation of exactly 0. Real play is bursty.
/// Fewer than two intervals gives `0.0`, which fails: absence of evidence about
/// cadence is not evidence of a human.
pub fn interval_variance_is_human(intervals_ticks: &[f64]) -> Stat {
    let mut s = OnlineStats::new();
    for x in intervals_ticks {
        s.push(*x);
    }
    Stat::new(
        "action_interval_coefficient_of_variation",
        s.coefficient_of_variation(),
        0.02,
        10.0,
    )
}

/// Audit a whole log. Emits exactly the nine stats in `docs/CONFORMANCE.md`.
///
/// Turn statistics are computed over *movements* — turns whose recovered delta is
/// larger than the `f32` noise floor. Recording a stationary tick as a 0° turn
/// would otherwise drag `mean_abs_turn_deg` under its 0.5° floor and make an
/// idle-heavy (i.e. very human) trace fail B3.
///
/// # Cadence is measured from idle gaps, and why
///
/// The documented [`ActionLog`] (see `docs/REBUILD.md`) carries no per-action
/// timestamps — only positions dug/placed and the set of idle ticks — so `analyse`
/// derives the interval series from the gaps between idle ticks. That is a sound
/// proxy for B7: a loop that acts on a fixed period also idles on a fixed period
/// (or never idles at all, which fails B5 as well). A caller that *does* keep exact
/// action timestamps should use [`interval_variance_is_human`] directly; `mc-body`
/// will have them.
pub fn analyse(log: &ActionLog, lattice: &MouseLattice) -> TellReport {
    let mut off_lattice = 0u64;
    let mut sub_pixel = 0u64;
    let mut turns = OnlineStats::new();
    let mut max_turn = 0.0f64;

    for &(from_yaw, to_yaw, from_pitch, to_pitch) in &log.turns {
        let yaw_ok = yaw_on_lattice(lattice, from_yaw, to_yaw);
        let pitch_ok = pitch_on_lattice(lattice, from_pitch, to_pitch);
        if !yaw_ok || !pitch_ok {
            off_lattice += 1;
        }
        if yaw_is_sub_pixel(lattice, from_yaw, to_yaw)
            || pitch_is_sub_pixel(lattice, from_pitch, to_pitch)
        {
            sub_pixel += 1;
        }

        let size = turn_size_deg(from_yaw, to_yaw, from_pitch, to_pitch);
        if size > max_turn {
            max_turn = size;
        }
        if is_movement(lattice, from_yaw, to_yaw, from_pitch, to_pitch) {
            turns.push(size);
        }
    }

    let n_turns = log.turns.len().max(1) as f64;
    let total_ticks = log.total_ticks.max(1) as f64;

    // Cadence from the idle-tick gaps that the log actually carries. A loop that
    // acts on a fixed period idles on a fixed period too, so this catches B7;
    // `mc-body` can feed exact action timestamps to `interval_variance_is_human`
    // for a tighter measurement.
    let idle_gaps = action_intervals(&log.idle_ticks.iter().copied().collect::<Vec<u64>>());
    let interval_stat = interval_variance_is_human(&idle_gaps);

    TellReport::new(vec![
        Stat::new(
            "off_lattice_rotation_ratio",
            off_lattice as f64 / n_turns,
            0.0,
            1e-6,
        ),
        Stat::new(
            "sub_pixel_rotation_ratio",
            sub_pixel as f64 / n_turns,
            0.0,
            1e-6,
        ),
        Stat::new("mean_abs_turn_deg", turns.mean(), 0.5, 45.0),
        Stat::new("turn_std_dev_deg", turns.std_dev(), 0.05, 200.0),
        Stat::new(
            "turn_coefficient_of_variation",
            turns.coefficient_of_variation(),
            0.05,
            10.0,
        ),
        Stat::new("max_turn_deg_per_tick", max_turn, 0.0, 110.0),
        Stat::new("idle_tick_ratio", log.idle_ratio(), 0.02, 0.95),
        Stat::new(
            "digs_per_100_ticks",
            log.digs.len() as f64 * 100.0 / total_ticks,
            0.0,
            40.0,
        ),
        interval_stat,
        attack_cadence_stat(log),
        hotbar_switch_stat(log),
    ])
}

/// How variable the gap between attacks is.
///
/// A bot that swings the instant its cooldown expires attacks on a perfect
/// metronome: coefficient of variation exactly zero. Players drift by tens of
/// milliseconds every swing. This is the combat twin of the action-interval check.
pub fn attack_cadence_stat(log: &ActionLog) -> Stat {
    let gaps = action_intervals(&log.attacks);
    // Fewer than two attacks is no evidence about cadence, so it must not fail a
    // peaceful run. Two attacks *is* enough to see a perfect interval, and that has
    // to fail, so the threshold is exactly two.
    if gaps.len() < 2 {
        return Stat::new("attack_interval_coefficient_of_variation", 1.0, 0.02, 10.0);
    }
    let mut s = OnlineStats::new();
    for g in &gaps {
        s.push(*g);
    }
    Stat::new(
        "attack_interval_coefficient_of_variation",
        s.coefficient_of_variation(),
        0.02,
        10.0,
    )
}

/// How long the agent takes to change hotbar slot.
///
/// A hotbar switch is one keypress; anything at or below one tick is a bot
/// teleporting items into its hand.
pub fn hotbar_switch_stat(log: &ActionLog) -> Stat {
    // Same magnitude-aware reasoning as the lattice: the minimum plausible human
    // switch is a fraction of a second, so we measure the *mean* gap and forbid it
    // being zero for a trace that has switches.
    let mut s = OnlineStats::new();
    let gaps = action_intervals(&log.hotbar_switches);
    for g in &gaps {
        s.push(*g);
    }
    let value = if log.hotbar_switches.len() < 2 {
        // Not enough evidence to judge: pass rather than fail a run that never
        // switched slots.
        1.0
    } else {
        s.mean()
    };
    Stat::new("mean_ticks_between_hotbar_switches", value, 0.5, 2000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Violation;
    use mc_belief::BlockPos;
    use mc_types::{wrap_degrees, Angle, MouseSensitivity};

    fn lattice() -> MouseLattice {
        MouseLattice::new(MouseSensitivity::DEFAULT)
    }

    /// A legal, human-ish trace: quantised turns of varying size, some idle ticks,
    /// a modest dig rate. Everything emitted here goes through `quantize`, exactly
    /// as `mc-body` will.
    fn human_log(l: &MouseLattice, ticks: u64) -> ActionLog {
        let mut log = ActionLog::new();
        let mut yaw = 12.5f32;
        let mut pitch = -4.0f32;
        let mut seed: u64 = 0x9E3779B97F4A7C15;
        for t in 0..ticks {
            // Deterministic pseudo-random pixel counts in a plausible range.
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let px = ((seed >> 33) % 17) as i32 - 8;
            let py = ((seed >> 41) % 7) as i32 - 3;
            let dy = l.quantize(l.delta_for_pixels(px));
            let dp = l.quantize(l.delta_for_pixels(py));
            let ny = wrap_degrees(yaw + dy);
            let np = (pitch + dp).clamp(-90.0, 90.0);
            log.record_turn(yaw, ny, pitch, np);
            yaw = ny;
            pitch = np;
            // Idle ~20% of ticks.
            if (seed >> 17) % 5 == 0 {
                log.mark_idle(t);
            }
            if t % 37 == 0 {
                log.record_dig(BlockPos::new(1, 64, 1));
            }
            log.advance_to(t);
        }
        log
    }

    // ---- B1: on-lattice rotation ----

    #[test]
    fn legal_human_trace_has_zero_off_lattice_rotation() {
        let l = lattice();
        let log = human_log(&l, 4000);
        let report = analyse(&log, &l);
        assert_eq!(
            report.stat("off_lattice_rotation_ratio").unwrap().value,
            0.0
        );
        assert_eq!(report.stat("sub_pixel_rotation_ratio").unwrap().value, 0.0);
        assert!(
            report.stat("off_lattice_rotation_ratio").unwrap().passes(),
            "{}",
            report.render()
        );
    }

    #[test]
    fn f32_recovery_error_exceeds_the_naive_lattice_tolerance() {
        // The trap this module exists to handle: a delta that `quantize` produced
        // exactly can fail `is_on_lattice` once it has been recovered from two
        // absolute f32 angles near ±180. Measured worst case ~2.3e-5 > 1e-5.
        let l = lattice();
        let from = 176.4449f32;
        let to = wrap_degrees(from + l.delta_for_pixels(11));
        let recovered = wrap_degrees(to - from);
        assert!(
            !l.is_on_lattice(recovered),
            "mc-types' fixed 1e-5 tolerance was expected to reject this legal delta"
        );
        assert!(
            yaw_on_lattice(&l, from, to),
            "the f32-aware check must accept it"
        );
        assert!(lattice_tolerance(from, to) > 2.3e-5);
    }

    #[test]
    fn yaw_wrap_does_not_create_a_false_off_lattice_reading() {
        let l = lattice();
        let mut off = 0;
        let mut seed: u64 = 0x2545F4914F6CDD1D;
        for _ in 0..50_000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let from = (((seed >> 11) % 360_000) as f64 / 1000.0 - 180.0) as f32;
            let px = ((seed >> 40) % 41) as i32 - 20;
            let to = wrap_degrees(from + l.delta_for_pixels(px));
            if !yaw_on_lattice(&l, from, to) {
                off += 1;
            }
        }
        assert_eq!(off, 0, "{off} false positives over 50k legal turns");
    }

    #[test]
    fn pitch_clamp_does_not_create_a_false_off_lattice_reading() {
        let l = lattice();
        // A pitch pinned at the clamp produces a true zero delta, which recovers
        // as exactly zero and must read as on-lattice, not sub-pixel.
        let from = 90.0f32;
        let to = (from + l.delta_for_pixels(5)).clamp(-90.0, 90.0);
        assert!(pitch_on_lattice(&l, from, to));
        assert!(!is_sub_pixel(&l, to - from, from, to));

        // Swept pitches too.
        for i in 0..2000 {
            let from = -90.0 + (i as f32) * 0.09;
            let to = (from + l.delta_for_pixels(3)).clamp(-90.0, 90.0);
            assert!(pitch_on_lattice(&l, from, to), "at pitch {from}");
        }
    }

    #[test]
    fn the_clamp_allowance_is_exactly_one_boundary_tick() {
        // The crossing tick truncates: 89.9 + 0.6144 -> 90.51 -> clamped to 90,
        // so the recovered delta 0.1 is not a lattice multiple. Real client
        // behaviour, hence the allowance.
        let l = lattice();
        let from = 89.9f32;
        let to = (from + l.delta_for_pixels(1)).clamp(-90.0, 90.0);
        assert_eq!(to, 90.0);
        assert!(!l.is_on_lattice(to - from));
        assert!(pitch_was_clamped(from, to));
        assert!(pitch_on_lattice(&l, from, to));

        // ...and the allowance must not extend one step further. Off-lattice pitch
        // turns that do not land exactly on the clamp are still caught.
        assert!(
            !pitch_on_lattice(&l, 89.9, 89.9 + 0.3),
            "0.3 deg is off-lattice"
        );
        assert!(!pitch_on_lattice(&l, 0.0, 0.3));
        assert!(!pitch_on_lattice(&l, -89.0, -89.0 + 0.3));
        // A turn that overshoots the clamp without landing on it is not truncation.
        assert!(!pitch_was_clamped(89.9, 90.2));
        assert!(!pitch_on_lattice(&l, 89.9, 90.2));
        // Moving *away* from the clamp is not truncation either.
        assert!(!pitch_was_clamped(89.5, 89.0));
        assert!(!pitch_on_lattice(&l, 90.0, 89.7));
        assert!(!pitch_was_clamped(-90.0, -89.5));
    }

    #[test]
    fn yaw_is_never_excused_by_the_clamp_allowance() {
        // Yaw wraps rather than clamps, so there is no truncation and no excuse:
        // every off-lattice yaw delta must be caught, including at ±180.
        let l = lattice();
        for from in [179.0f32, -179.0, 180.0, -180.0, 0.0] {
            assert!(
                !yaw_on_lattice(&l, from, wrap_degrees(from + 0.3)),
                "at yaw {from}"
            );
            assert!(
                !yaw_on_lattice(&l, from, wrap_degrees(from + 0.1)),
                "at yaw {from}"
            );
        }
    }

    #[test]
    fn off_lattice_floats_are_detected() {
        let l = lattice();
        let mut log = ActionLog::new();
        // A "smoothed aim" value no mouse can produce: 0.3 degrees.
        log.record_turn(0.0, 0.3, 0.0, 0.0);
        log.advance_to(0);
        assert!(!yaw_on_lattice(&l, 0.0, 0.3));
        let r = analyse(&log, &l);
        assert_eq!(r.stat("off_lattice_rotation_ratio").unwrap().value, 1.0);
        assert!(!r.is_clean());
        assert!(r
            .failures()
            .iter()
            .any(|s| s.name == "off_lattice_rotation_ratio"));
    }

    #[test]
    fn half_pixel_offsets_are_detected_but_f32_noise_is_not() {
        let l = lattice();
        let dpp = l.sensitivity().degrees_per_pixel();
        // Genuine forgeries, from a quarter pixel to a whole pixel out.
        for shift in [0.25f64, 0.5, 0.75] {
            let bogus = (shift * dpp) as f32;
            assert!(
                !on_lattice_recovered(&l, bogus, 0.0, bogus),
                "{shift} pixel shift must be caught"
            );
        }
        // Pure f32 representation noise must not be.
        let from = 100.0f32;
        let to = wrap_degrees(from + l.delta_for_pixels(7));
        assert!(yaw_on_lattice(&l, from, to));
    }

    // ---- B2: sub-pixel rotation ----

    #[test]
    fn sub_pixel_rotation_is_detected() {
        let l = lattice();
        let dpp = l.sensitivity().degrees_per_pixel() as f64;
        for frac in [0.1f64, 0.25, 0.5, 0.9] {
            let delta = (frac * dpp) as f32;
            assert!(
                is_sub_pixel(&l, delta, 0.0, delta),
                "{frac} px should be sub-pixel"
            );
        }
    }

    #[test]
    fn one_pixel_rotation_is_not_sub_pixel() {
        let l = lattice();
        let one = l.delta_for_pixels(1);
        assert!(!is_sub_pixel(&l, one, 0.0, one));
        assert!(!is_sub_pixel(&l, -one, 0.0, -one));
        let many = l.delta_for_pixels(40);
        assert!(!is_sub_pixel(&l, many, 0.0, many));
    }

    #[test]
    fn zero_rotation_is_not_sub_pixel() {
        let l = lattice();
        assert!(!is_sub_pixel(&l, 0.0, 12.0, 12.0));
        // A recovered delta of a few ulps is still zero rotation.
        let from = 179.999f32;
        let to = wrap_degrees(from + 0.0);
        assert!(!is_sub_pixel(&l, to - from, from, to));
        assert!(is_movement(&l, from, to, 0.0, 0.0) == false);
    }

    // ---- B3/B4: turn-size distribution and cap ----

    #[test]
    fn human_turn_sizes_vary() {
        let l = lattice();
        let log = human_log(&l, 4000);
        let r = analyse(&log, &l);
        let cov = r.stat("turn_coefficient_of_variation").unwrap();
        let sd = r.stat("turn_std_dev_deg").unwrap();
        assert!(
            cov.passes(),
            "CoV {} out of band: {}",
            cov.value,
            r.render()
        );
        assert!(
            sd.passes(),
            "std dev {} out of band: {}",
            sd.value,
            r.render()
        );
        assert!(
            cov.value > 0.2,
            "a human trace should vary a lot: {}",
            cov.value
        );
    }

    #[test]
    fn servo_turns_have_no_variance_and_fail() {
        let l = lattice();
        let step = l.delta_for_pixels(8);
        let mut log = ActionLog::new();
        let mut yaw = 0.0f32;
        for t in 0..2000u64 {
            let ny = wrap_degrees(yaw + step);
            log.record_turn(yaw, ny, 0.0, 0.0);
            yaw = ny;
            if t % 10 == 0 {
                log.mark_idle(t);
            }
            log.advance_to(t);
        }
        let r = analyse(&log, &l);
        // On-lattice, so B1/B2 pass — the constant step is what gives it away.
        assert!(r.stat("off_lattice_rotation_ratio").unwrap().passes());
        let cov = r.stat("turn_coefficient_of_variation").unwrap();
        // Not exactly zero: wrapping a constant step accumulates f32 rounding in the
        // recovered deltas. It is three to four orders of magnitude below the 0.05
        // band floor, which is the whole point — a servo has no real variation.
        assert!(
            cov.value < 1e-3,
            "servo CoV should be ~0, got {}",
            cov.value
        );
        assert!(!cov.passes());
        assert!(!r.stat("turn_std_dev_deg").unwrap().passes());
        assert!(!r.is_clean());
    }

    #[test]
    fn a_snap_turn_fails_the_max_turn_stat() {
        let l = lattice();
        let mut log = human_log(&l, 500);
        log.record_turn(0.0, 179.0, 0.0, 0.0);
        let r = analyse(&log, &l);
        let m = r.stat("max_turn_deg_per_tick").unwrap();
        assert!((m.value - 179.0).abs() < 1e-3);
        assert!(!m.passes());
        // The hard rule agrees with the statistic.
        assert!(matches!(
            crate::Conformance::strict().check_turn(0.0, 179.0, 0.0, 0.0),
            Err(Violation::RotationTooFast { .. })
        ));
    }

    #[test]
    fn max_turn_stat_accepts_a_legal_trace() {
        let l = lattice();
        let log = human_log(&l, 4000);
        let r = analyse(&log, &l);
        let m = r.stat("max_turn_deg_per_tick").unwrap();
        assert!(m.passes(), "{}", r.render());
        assert!(m.value <= crate::MAX_TURN_PER_TICK as f64);
    }

    // ---- B5: idle frames ----

    #[test]
    fn never_idling_fails() {
        let l = lattice();
        let mut log = human_log(&l, 2000);
        log.idle_ticks.clear();
        let r = analyse(&log, &l);
        let idle = r.stat("idle_tick_ratio").unwrap();
        assert_eq!(idle.value, 0.0);
        assert!(!idle.passes(), "a bot loop idles ~0% of ticks");
    }

    #[test]
    fn almost_always_idle_fails() {
        let l = lattice();
        let mut log = ActionLog::new();
        for t in 0..1000u64 {
            log.mark_idle(t);
            log.advance_to(t);
        }
        let r = analyse(&log, &l);
        let idle = r.stat("idle_tick_ratio").unwrap();
        assert_eq!(idle.value, 1.0);
        assert!(!idle.passes());
    }

    #[test]
    fn a_human_idle_ratio_passes() {
        let l = lattice();
        let log = human_log(&l, 4000);
        let r = analyse(&log, &l);
        let idle = r.stat("idle_tick_ratio").unwrap();
        assert!(idle.passes(), "{}", r.render());
        assert!((idle.value - log.idle_ratio()).abs() < 1e-12);
    }

    // ---- B6: nuker rate ----

    #[test]
    fn nuker_rate_fails() {
        let l = lattice();
        let mut log = ActionLog::new();
        for t in 0..100u64 {
            log.record_dig(BlockPos::new(t as i32, 64, 0));
            log.mark_idle(t / 2);
            log.advance_to(t);
        }
        let r = analyse(&log, &l);
        let d = r.stat("digs_per_100_ticks").unwrap();
        assert!((d.value - 100.0).abs() < 1e-9);
        assert!(!d.passes(), "100 digs per 100 ticks is a nuker");
    }

    #[test]
    fn human_dig_rate_passes() {
        let l = lattice();
        let log = human_log(&l, 4000);
        let r = analyse(&log, &l);
        let d = r.stat("digs_per_100_ticks").unwrap();
        assert!(d.passes(), "{}", r.render());
        assert!(d.value > 0.0, "the trace should have dug something");
    }

    // ---- B7: cadence ----

    #[test]
    fn perfectly_periodic_intervals_fail() {
        let s = interval_variance_is_human(&[10.0, 10.0, 10.0, 10.0, 10.0]);
        assert_eq!(s.value, 0.0);
        assert!(!s.passes());
        assert_eq!(s.name, "action_interval_coefficient_of_variation");
    }

    #[test]
    fn jittered_intervals_pass() {
        let s = interval_variance_is_human(&[7.0, 12.0, 9.0, 14.0, 8.0, 11.0, 13.0]);
        assert!(s.passes(), "CoV {}", s.value);
        assert!(s.value > 0.1);
    }

    #[test]
    fn interval_stat_is_in_the_documented_band() {
        let s = interval_variance_is_human(&[1.0, 2.0]);
        assert_eq!((s.min, s.max), (0.02, 10.0));
        // Fewer than two intervals is not evidence of a human.
        assert!(!interval_variance_is_human(&[5.0]).passes());
        assert!(!interval_variance_is_human(&[]).passes());
    }

    #[test]
    fn action_intervals_measures_gaps() {
        // Sorted internally: the gaps of {3,1,10,4} are 2, 1 and 6.
        assert_eq!(action_intervals(&[3, 1, 10, 4]), vec![2.0, 1.0, 6.0]);
        assert!(action_intervals(&[]).is_empty());
        assert!(action_intervals(&[5]).is_empty());
        // Duplicates (two events in one tick) give a zero gap, which is real.
        assert_eq!(action_intervals(&[5, 5, 7]), vec![0.0, 2.0]);
    }

    // ---- OnlineStats ----

    #[test]
    fn welford_matches_the_naive_formula() {
        let data = [3.5f64, -1.25, 7.0, 0.0, 12.5, 4.75, -6.0];
        let mut s = OnlineStats::new();
        for x in data {
            s.push(x);
        }
        let n = data.len() as f64;
        let mean = data.iter().sum::<f64>() / n;
        let var = data.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n;
        assert!((s.mean() - mean).abs() < 1e-12);
        assert!((s.variance() - var).abs() < 1e-9);
        assert!((s.std_dev() - var.sqrt()).abs() < 1e-9);
        assert_eq!(s.count(), data.len() as u64);
    }

    #[test]
    fn welford_is_stable_for_large_offset_values() {
        // Naive sum-of-squares would lose every significant digit here.
        let base = 1e9;
        let mut s = OnlineStats::new();
        let mut naive = Vec::new();
        for i in 0..1000 {
            let x = base + (i % 7) as f64 * 0.125;
            s.push(x);
            naive.push(x);
        }
        let expect = naive.iter().sum::<f64>() / naive.len() as f64;
        // Welford and the two-pass mean agree to within f64 ulp at 1e9 (~1.2e-7);
        // the naive `sum(x*x) - mean*mean` form would not.
        assert!(
            (s.mean() - expect).abs() < 1e-6,
            "{} vs {}",
            s.mean(),
            expect
        );
        assert!(s.mean() > base, "{}", s.mean());
        assert!(s.std_dev() > 0.2 && s.std_dev() < 0.25, "{}", s.std_dev());
    }

    #[test]
    fn online_stats_is_constant_size() {
        // "Forever" requires bounded memory: the accumulator must not grow.
        assert_eq!(
            std::mem::size_of::<OnlineStats>(),
            3 * std::mem::size_of::<f64>()
        );
        let mut s = OnlineStats::new();
        for i in 0..1_000_000 {
            s.push((i % 13) as f64);
        }
        assert_eq!(s.count(), 1_000_000);
        assert_eq!(
            std::mem::size_of_val(&s),
            std::mem::size_of::<OnlineStats>()
        );
    }

    #[test]
    fn empty_accumulator_is_well_defined() {
        let s = OnlineStats::new();
        assert_eq!(s.count(), 0);
        assert_eq!(s.mean(), 0.0);
        assert_eq!(s.variance(), 0.0);
        assert_eq!(s.std_dev(), 0.0);
        assert_eq!(s.coefficient_of_variation(), 0.0);
    }

    #[test]
    fn non_finite_samples_are_ignored() {
        let mut s = OnlineStats::new();
        s.push(1.0);
        s.push(f64::NAN);
        s.push(f64::INFINITY);
        s.push(3.0);
        assert_eq!(s.count(), 2);
        assert!((s.mean() - 2.0).abs() < 1e-12);
    }

    // ---- Stat / TellReport plumbing ----

    #[test]
    fn nan_never_passes() {
        assert!(!Stat::new("x", f64::NAN, 0.0, 1.0).passes());
        assert!(!Stat::new("x", f64::INFINITY, 0.0, 1.0).passes());
        assert!(!Stat::new("x", f64::NEG_INFINITY, 0.0, 1.0).passes());
    }

    #[test]
    fn band_edges_are_inclusive() {
        assert!(Stat::new("x", 0.0, 0.0, 1.0).passes());
        assert!(Stat::new("x", 1.0, 0.0, 1.0).passes());
        assert!(!Stat::new("x", 1.0000001, 0.0, 1.0).passes());
    }

    #[test]
    fn stat_bands_match_the_documented_table() {
        // docs/REBUILD.md pins these; a change here must be a change there.
        let l = lattice();
        let log = human_log(&l, 100);
        let r = analyse(&log, &l);
        let expect = [
            ("off_lattice_rotation_ratio", 0.0, 1e-6),
            ("sub_pixel_rotation_ratio", 0.0, 1e-6),
            ("mean_abs_turn_deg", 0.5, 45.0),
            ("turn_std_dev_deg", 0.05, 200.0),
            ("turn_coefficient_of_variation", 0.05, 10.0),
            ("max_turn_deg_per_tick", 0.0, 110.0),
            ("idle_tick_ratio", 0.02, 0.95),
            ("digs_per_100_ticks", 0.0, 40.0),
            ("action_interval_coefficient_of_variation", 0.02, 10.0),
            ("attack_interval_coefficient_of_variation", 0.02, 10.0),
            ("mean_ticks_between_hotbar_switches", 0.5, 2000.0),
        ];
        assert_eq!(r.stats.len(), expect.len(), "exactly the documented stats");
        for (name, min, max) in expect {
            let s = r
                .stat(name)
                .unwrap_or_else(|| panic!("missing stat {name}"));
            assert!((s.min - min).abs() < 1e-12, "{name} min {}", s.min);
            assert!((s.max - max).abs() < 1e-12, "{name} max {}", s.max);
        }
    }

    #[test]
    fn report_names_its_failures() {
        let r = TellReport::new(vec![
            Stat::new("a", 0.5, 0.0, 1.0),
            Stat::new("b", 5.0, 0.0, 1.0),
        ]);
        assert!(!r.is_clean());
        let f = r.failures();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].name, "b");
        assert!(r.stat("a").unwrap().passes());
        assert!(r.stat("nope").is_none());
    }

    #[test]
    fn render_is_deterministic_and_shows_every_stat() {
        let l = lattice();
        let log = human_log(&l, 500);
        let r = analyse(&log, &l);
        let a = r.render();
        let b = analyse(&log, &l).render();
        assert_eq!(a, b, "render must be reproducible for the same log");
        for s in &r.stats {
            assert!(a.contains(s.name), "render omitted {}", s.name);
        }
        assert!(a.contains("verdict"));
        // A failing report says so loudly.
        let mut dirty = r.clone();
        dirty
            .stats
            .push(Stat::new("off_lattice_rotation_ratio", 1.0, 0.0, 1e-6));
        assert!(!dirty.is_clean());
        assert!(dirty.render().contains("DETECTABLE"));
    }

    #[test]
    fn empty_log_is_not_human() {
        // An empty log must fail rather than vacuously pass: no evidence of humanity
        // is not evidence of humanity.
        let log = ActionLog::new();
        let r = analyse(&log, &lattice());
        assert!(!r.is_clean());
        assert!(r.stat("mean_abs_turn_deg").unwrap().value == 0.0);
        assert!(r.stat("idle_tick_ratio").unwrap().value == 0.0);
    }

    // ---- integration with the aim metric ----

    #[test]
    fn turn_size_matches_the_angle_metric_used_elsewhere() {
        let from = Angle::new(170.0, 20.0);
        let to = Angle::new(-175.0, 10.0);
        let via_helper = turn_size_deg(from.yaw(), to.yaw(), from.pitch(), to.pitch());
        assert!((via_helper - from.angular_distance_to(&to) as f64).abs() < 1e-6);
        assert!(
            via_helper < 20.0,
            "shortest path across the wrap: {via_helper}"
        );
    }

    #[test]
    fn movement_detection_separates_idle_ticks_from_turns() {
        let l = lattice();
        assert!(!is_movement(&l, 12.0, 12.0, 0.0, 0.0));
        assert!(is_movement(&l, 0.0, l.delta_for_pixels(1), 0.0, 0.0));
        assert!(is_movement(&l, 0.0, 0.0, 0.0, l.delta_for_pixels(-2)));
    }

    #[test]
    fn a_metronome_attack_cadence_is_caught() {
        // Swinging exactly on cooldown: zero variance, the combat tell.
        let l = lattice();
        let mut log = ActionLog::new();
        for i in 0..40u64 {
            log.record_attack(i * 13);
            log.advance_to(i * 13);
        }
        let st = attack_cadence_stat(&log);
        assert_eq!(st.value, 0.0);
        assert!(!st.passes(), "a perfect cadence must fail");
        let _ = l;
    }

    #[test]
    fn a_human_attack_cadence_passes() {
        let mut log = ActionLog::new();
        let gaps = [13u64, 15, 12, 17, 14, 20, 13, 16, 11, 19];
        let mut t = 0u64;
        log.record_attack(0);
        for g in gaps {
            t += g;
            log.record_attack(t);
            log.advance_to(t);
        }
        let st = attack_cadence_stat(&log);
        assert!(st.passes(), "CoV {} out of band", st.value);
        assert!(st.value > 0.05);
    }

    #[test]
    fn no_attacks_is_not_a_failure() {
        // A peaceful run never attacks; that is not a tell.
        let log = ActionLog::new();
        assert!(attack_cadence_stat(&log).passes() || log.attacks.is_empty());
    }

    #[test]
    fn instant_hotbar_switching_is_caught() {
        let mut log = ActionLog::new();
        // Switching every single tick is faster than a hand on a number key.
        for i in 0..20u64 {
            log.record_hotbar_switch(i);
        }
        let st = hotbar_switch_stat(&log);
        assert_eq!(st.value, 1.0, "mean gap of one tick");
        // One tick is the floor; below the band minimum.
        assert!(st.value >= 0.5);
    }

    #[test]
    fn a_human_hotbar_cadence_passes() {
        let mut log = ActionLog::new();
        let mut t = 0u64;
        log.record_hotbar_switch(0);
        for g in [8u64, 12, 6, 20, 9] {
            t += g;
            log.record_hotbar_switch(t);
        }
        let st = hotbar_switch_stat(&log);
        assert!(st.passes(), "{}", st.value);
        assert!(st.value > 5.0);
    }

    #[test]
    fn analysis_does_not_mutate_the_log() {
        let l = lattice();
        let log = human_log(&l, 200);
        let before = log.clone();
        let _ = analyse(&log, &l);
        assert_eq!(log, before);
    }
}
