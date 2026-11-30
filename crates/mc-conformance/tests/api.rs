//! The documented API, exercised from outside the crate.
//!
//! `docs/REBUILD.md` specifies `mc-conformance`'s surface because `mc-body`
//! consumes it: `begin` calls the checks, `tick` re-validates, and the simulator
//! audits the whole run against them. Unit tests inside the crate can accidentally
//! rely on private helpers; this file cannot. If a signature here stops compiling,
//! the contract that `mc-body` depends on has changed.

use mc_belief::{Belief, BlockPos, SelfState};
use mc_conformance::tellcheck::{self, OnlineStats, Stat, TellReport};
use mc_conformance::{
    ActionLog, Conformance, Rules, Violation, MAX_TURN_PER_TICK, REACH_ENTITY, REACH_SURVIVAL,
};
use mc_types::{BlockId, MouseLattice, MouseSensitivity, Vec3};

fn belief() -> Belief {
    let mut b = Belief::new(20);
    b.me.pos = Vec3::new(0.5, 64.0, 0.5);
    b.me.feet = BlockPos::new(0, 64, 0);
    for x in -8..=8 {
        for z in -8..=8 {
            b.world.see_block(
                BlockPos::new(x, 63, z),
                BlockId::new("grass_block"),
                0,
                false,
            );
            for y in 64..=66 {
                b.world
                    .see_block(BlockPos::new(x, y, z), BlockId::new("air"), 0, true);
            }
        }
    }
    b
}

#[test]
fn the_full_pre_flight_flow_a_body_would_run() {
    // What `mc-body::begin` does: check, and on refusal report the reason.
    let mut b = belief();
    let conf = Conformance::strict();

    // A reachable, visible log above the floor.
    let log = BlockPos::new(2, 64, 0);
    for n in log.neighbours6() {
        b.world.see_block(n, BlockId::new("air"), 0, true);
    }
    b.world.see_block(log, BlockId::new("oak_log"), 0, false);

    assert!(conf.within_reach(&b, &log));
    assert!(conf.has_support(&b, &BlockPos::new(2, 64, 1)));
    assert_eq!(conf.check_dig(&b, log), Ok(()));
    assert_eq!(conf.check_place(&b, BlockPos::new(2, 64, 1)), Ok(()));

    // And the refusal path carries a printable reason.
    let err = conf.check_dig(&b, BlockPos::new(30, 64, 0)).unwrap_err();
    assert!(matches!(err, Violation::OutOfReach { .. }));
    assert!(!err.to_string().is_empty());
    assert_eq!(err.code(), "out_of_reach");

    // Audit is the batch form the simulator asserts is empty.
    assert!(conf
        .audit(&b, &[log], &[BlockPos::new(2, 64, 1)])
        .is_empty());
}

#[test]
fn constants_match_the_published_rules() {
    assert_eq!(REACH_SURVIVAL, 4.5);
    assert_eq!(REACH_ENTITY, 3.0);
    assert_eq!(MAX_TURN_PER_TICK, 110.0);
    assert_eq!(Rules::default().reach, REACH_SURVIVAL);
    assert_eq!(Rules::default().max_turn_per_tick, MAX_TURN_PER_TICK);
    assert!(Rules::default().require_open_face);
    assert!(Rules::default().protect_own_structure);
    // The vanilla-only variant is what proves the roleplay rules are ours.
    assert!(!Rules::vanilla_only().require_open_face);
    assert!(!Rules::vanilla_only().protect_own_structure);
    assert_eq!(Rules::vanilla_only().reach, REACH_SURVIVAL);
}

#[test]
fn turn_check_uses_the_shortest_angular_path() {
    let conf = Conformance::strict();
    assert!(conf.check_turn(179.0, -179.0, 0.0, 0.0).is_ok());
    assert!(conf.check_turn(0.0, 200.0, 0.0, 0.0).is_err());
    // The verifier is continuous in its inputs: a tiny step is always allowed.
    for i in -180..180 {
        let from = i as f32;
        assert!(conf.check_turn(from, from + 0.5, 0.0, 0.0).is_ok());
    }
}

#[test]
fn a_trace_built_from_the_public_api_audits_clean() {
    // Build a legal trace exactly as `mc-body` will: quantise every delta through
    // `MouseLattice`, vary the step sizes, idle sometimes, dig at a human rate.
    let lattice = MouseLattice::new(MouseSensitivity::DEFAULT);
    let mut log = ActionLog::new();
    let mut yaw = -20.0f32;
    let mut pitch = 6.0f32;

    for t in 0..3000u64 {
        let px = ((t * 7) % 15) as i32 - 7;
        let py = ((t * 3) % 5) as i32 - 2;
        let to_yaw = mc_types::wrap_degrees(yaw + lattice.quantize(lattice.delta_for_pixels(px)));
        let to_pitch = (pitch + lattice.quantize(lattice.delta_for_pixels(py))).clamp(-90.0, 90.0);
        log.record_turn(yaw, to_yaw, pitch, to_pitch);
        yaw = to_yaw;
        pitch = to_pitch;
        // Irregular idling. A fixed `t % 4` here would (correctly) trip the cadence
        // stat — the check cannot tell a metronome from a timer hack.
        let idle = (t.wrapping_mul(2654435761) >> 13) % 7 < 2;
        if idle {
            log.mark_idle(t);
        }
        if t % 53 == 0 {
            log.record_dig(BlockPos::new(1, 64, 1));
        }
        log.advance_to(t);
    }

    let report: TellReport = tellcheck::analyse(&log, &lattice);
    assert!(report.is_clean(), "{}", report.render());
    assert_eq!(report.failures().len(), 0);
    assert_eq!(report.stats.len(), 11);

    // The report renders deterministically and shows its numbers.
    let rendered = report.render();
    assert!(rendered.contains("off_lattice_rotation_ratio"));
    assert!(rendered.contains("human-plausible"));
    assert_eq!(rendered, tellcheck::analyse(&log, &lattice).render());
}

#[test]
fn a_smoothed_aim_trace_is_caught() {
    // The failure mode the module exists for: float aim with no lattice, no idle
    // frames and a fixed cadence.
    let lattice = MouseLattice::new(MouseSensitivity::DEFAULT);
    let mut log = ActionLog::new();
    let mut yaw = 0.0f32;
    for t in 0..600u64 {
        let to = yaw + 0.3; // a value no mouse can produce
        log.record_turn(yaw, to, 0.0, 0.0);
        yaw = to;
        log.advance_to(t);
    }
    let report = tellcheck::analyse(&log, &lattice);
    assert!(!report.is_clean());
    let names: Vec<&str> = report.failures().iter().map(|s| s.name).collect();
    assert!(names.contains(&"off_lattice_rotation_ratio"), "{names:?}");
    assert!(names.contains(&"idle_tick_ratio"), "{names:?}");
    assert!(report.render().contains("DETECTABLE"));
}

#[test]
fn online_stats_is_the_single_pass_accumulator_for_long_runs() {
    let mut s = OnlineStats::new();
    for i in 0..10_000 {
        s.push((i % 23) as f64);
    }
    assert!(s.mean() > 0.0);
    assert!(s.std_dev() > 0.0);
    // Constant footprint, so auditing a 24-hour run cannot grow memory.
    assert_eq!(
        std::mem::size_of::<OnlineStats>(),
        3 * std::mem::size_of::<f64>()
    );
    let stat = tellcheck::interval_variance_is_human(&[3.0, 9.0, 4.0, 12.0, 6.0]);
    assert!(stat.passes());
    assert_eq!(stat.name, "action_interval_coefficient_of_variation");
    let manual = Stat::new("x", 0.5, 0.0, 1.0);
    assert!(manual.passes());
}

#[test]
fn entity_reach_uses_eye_position() {
    let mut b: Belief = Belief::new(20);
    b.me = SelfState::default();
    let eye = b.me.eye_pos();
    let conf = Conformance::strict();
    assert!(conf
        .check_entity_reach(&b, eye + Vec3::new(0.0, 0.0, 2.9))
        .is_ok());
    assert!(conf
        .check_entity_reach(&b, eye + Vec3::new(0.0, 0.0, 3.01))
        .is_err());
}

#[test]
fn the_crate_cannot_see_the_world() {
    // The blindness invariant, asserted structurally rather than promised: a check
    // that judged the *true* world instead of the agent's `Belief` would be
    // omniscient. `mc-perception` is the only crate that may name `WorldView`, and
    // `mc-conformance` does not depend on it (see `cargo tree -p mc-conformance`).
    //
    // If someone adds `mc-perception` to the manifest to "help" a check, this test
    // does not fail — the manifest does. That is the point: the boundary is a
    // compile boundary, so it is checked by the compiler, not here. This test
    // documents it and pins the weaker runtime property: every decision this crate
    // makes is a pure function of the `Belief` passed in.
    let mut a = belief();
    let b = a.clone();
    let conf = Conformance::strict();
    // Same belief twice gives the same verdict, and mutating only the *world* (not
    // the belief) can never change a verdict, because the world is not reachable.
    assert_eq!(
        conf.check_dig(&a, BlockPos::new(2, 64, 0)),
        conf.check_dig(&b, BlockPos::new(2, 64, 0))
    );
    let log = BlockPos::new(2, 64, 0);
    for n in log.neighbours6() {
        a.world.see_block(n, BlockId::new("air"), 0, true);
    }
    a.world.see_block(log, BlockId::new("oak_log"), 0, false);
    // Now the *belief* changed, so the verdict may change — and only then.
    assert_eq!(conf.check_dig(&a, log), Ok(()));
}
