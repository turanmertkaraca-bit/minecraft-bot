//! `mc-body` — humanised motor output.
//!
//! This crate is where an [`Intent`](mc_brain::Intent) becomes something a
//! Minecraft client can send: held keys, an on-lattice look angle, and dig/place
//! targets. It is the layer that makes the agent *look* like a person rather than
//! merely act like one.
//!
//! # Structure
//!
//! | module | job |
//! |---|---|
//! | [`rng`] | xoshiro256**, so every replay is bit-exact |
//! | [`profile`] | human parameters, **in milliseconds** |
//! | [`aim`] | proportional controller + error-scaled tremor, lattice-quantised |
//! | [`walk`] | waypoint following, eye-height look-ahead, stuck detection |
//! | [`exec`] | `Intent` → [`MotorOutput`], with conformance validated every tick |
//!
//! # The three carried bug fixes
//!
//! These are the fixes from the first build that must not be lost, each asserted
//! by a test that fails if the bug returns:
//!
//! 1. **Aim tremor scaled by error** ([`aim`], FINDINGS #6) — unscaled tremor is an
//!    accidental integrator that random-walks the aim off target.
//! 2. **Walk look-ahead at eye height** ([`walk`], FINDINGS #7) — aiming at foot
//!    level makes the agent stare at the floor and walk into terrain.
//! 3. **Stuck detection from the first tick** ([`walk`], FINDINGS #8) — gating it
//!    on `waypoint > 0` misses the commonest freeze.
//!
//! # On-lattice by construction
//!
//! `MotorOutput.angle` is only ever produced by [`aim::AimController`], which
//! quantises every delta through [`mc_types::MouseLattice`]. There is no other
//! constructor for the angle in this crate, so an off-lattice rotation would have
//! to be added deliberately.

pub mod aim;
pub mod exec;
pub mod profile;
pub mod rng;
pub mod walk;

pub use aim::{AimController, AimStep};
pub use exec::{Activity, Body, MotorOutput, Status};
pub use profile::{AimProfile, HumanProfile, InputProfile, ReactionModel, WalkProfile};
pub use rng::Rng;
pub use walk::{Input, Key, WalkOutput, Walker, EYE_HEIGHT};

#[cfg(test)]
mod tests {
    use super::*;
    use mc_belief::{Belief, BlockPos};
    use mc_brain::{Brain, Intent};
    use mc_types::{BlockId, MouseLattice, MouseSensitivity, Vec3};

    fn belief_with_log() -> (Belief, BlockPos) {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        b.me.feet = BlockPos::new(0, 64, 0);
        for x in -10..=10 {
            for z in -10..=10 {
                b.world
                    .see_block(BlockPos::new(x, 63, z), BlockId::new("stone"), 0, false);
                for y in 64..=66 {
                    b.world
                        .see_block(BlockPos::new(x, y, z), BlockId::new("air"), 0, true);
                }
            }
        }
        let log = BlockPos::new(2, 64, 0);
        for n in log.neighbours6() {
            b.world.see_block(n, BlockId::new("air"), 0, true);
        }
        b.world.see_block(log, BlockId::new("oak_log"), 0, false);
        (b, log)
    }

    fn body() -> Body {
        Body::new(
            MouseLattice::new(MouseSensitivity::DEFAULT),
            HumanProfile::default(),
        )
    }

    #[test]
    fn body_reach_agrees_with_conformance_reach() {
        // `mc-brain` copies REACH rather than depending on `mc-conformance`; this
        // crate sees both, so it is where the two are forced to agree.
        assert_eq!(mc_brain::REACH, mc_conformance::REACH_SURVIVAL);
    }

    #[test]
    fn illegal_intent_is_refused_at_begin() {
        let (b, _) = belief_with_log();
        let mut body = body();
        let mut rng = Rng::from_seed(1);
        // A block nobody observed.
        let illegal = BlockPos::new(5, 64, 5);
        assert!(!body.begin(Intent::Dig { target: illegal }, &b, &mut rng, 20));
        assert!(body.current_intent().is_none());
    }

    #[test]
    fn legal_intent_is_accepted() {
        let (b, log) = belief_with_log();
        let mut body = body();
        let mut rng = Rng::from_seed(2);
        assert!(body.begin(Intent::Dig { target: log }, &b, &mut rng, 20));
        assert_eq!(body.current_intent(), Some(&Intent::Dig { target: log }));
    }

    #[test]
    fn no_action_on_the_tick_it_was_decided() {
        // Reaction delay: B8 says no intent acts immediately.
        let (b, log) = belief_with_log();
        let mut body = body();
        let mut rng = Rng::from_seed(3);
        body.begin(Intent::Dig { target: log }, &b, &mut rng, 20);
        let (motor, status) = body.tick(&b, None, &mut rng, 20);
        assert!(motor.is_idle(), "acted on tick zero: {motor:?}");
        assert_eq!(status.note, "reacting");
    }

    #[test]
    fn a_dig_takes_exactly_the_vanilla_number_of_swings() {
        // Oak log by hand is 60 ticks (the published table, pinned in
        // mc-knowledge). Counting *swings* rather than "ticks spent in the Digging
        // state" is the honest measure: the breaking tick clears the intent before
        // `activity()` is read, so a state-based count is off by one.
        let (mut b, log) = belief_with_log();
        let mut body = body();
        let mut rng = Rng::from_seed(4);
        assert!(body.begin(Intent::Dig { target: log }, &b, &mut rng, 20));
        let mut swings = 0;
        let mut broke_after = None;
        for t in 0..400u64 {
            b.tick = t;
            let (motor, status) = body.tick(&b, None, &mut rng, 20);
            assert!(motor.angle.yaw().is_finite());
            if motor.input.use_item {
                swings += 1;
            }
            if status.finished {
                broke_after = Some(swings);
                break;
            }
        }
        let broke = broke_after.expect("never finished digging");
        assert_eq!(
            broke, 60,
            "broke after {broke} swings; vanilla oak_log is 60"
        );
    }

    #[test]
    fn a_dig_never_breaks_early() {
        // The anticheat-critical half: faster than vanilla is a flag. Check across
        // tools and blocks that the swing count equals the computed break time.
        let cases: [(&str, Option<&str>, u32); 3] = [
            ("oak_log", None, 60),
            ("stone", Some("wooden_pickaxe"), 23),
            ("dirt", None, 15),
        ];
        for (block, tool, expected) in cases {
            let mut b = Belief::new(20);
            b.me.pos = Vec3::new(0.5, 64.0, 0.5);
            b.me.feet = BlockPos::new(0, 64, 0);
            for x in -3..=3 {
                for z in -3..=3 {
                    b.world
                        .see_block(BlockPos::new(x, 63, z), BlockId::new("stone"), 0, false);
                    for y in 64..=66 {
                        b.world
                            .see_block(BlockPos::new(x, y, z), BlockId::new("air"), 0, true);
                    }
                }
            }
            let target = BlockPos::new(2, 64, 0);
            for n in target.neighbours6() {
                b.world.see_block(n, BlockId::new("air"), 0, true);
            }
            b.world.see_block(target, BlockId::new(block), 0, false);
            if let Some(t) = tool {
                b.inventory.add(mc_types::ItemId::new(t), 1);
                b.inventory.selected = 0;
            }

            let mut body = body();
            let mut rng = Rng::from_seed(99);
            assert!(
                body.begin(Intent::Dig { target }, &b, &mut rng, 20),
                "{block}"
            );
            let mut swings = 0;
            let mut done = false;
            for t in 0..600u64 {
                b.tick = t;
                let (m, s) = body.tick(&b, None, &mut rng, 20);
                if m.input.use_item {
                    swings += 1;
                }
                if s.finished {
                    done = true;
                    break;
                }
            }
            assert!(done, "{block} never broke");
            assert_eq!(swings, expected, "{block} with {tool:?}: {swings} swings");
        }
    }

    #[test]
    fn reached_angle_is_always_on_lattice_through_a_real_intent() {
        let (mut b, log) = belief_with_log();
        let mut body = body();
        let mut rng = Rng::from_seed(5);
        body.begin(Intent::Dig { target: log }, &b, &mut rng, 20);
        let mut prev = body.aim().current();
        for t in 0..200u64 {
            b.tick = t;
            let (motor, _) = body.tick(&b, None, &mut rng, 20);
            let dy = mc_types::wrap_degrees(motor.angle.yaw() - prev.yaw());
            let dp = motor.angle.pitch() - prev.pitch();
            // Only check when the delta is large enough to be a real movement.
            if dy.abs() > 1e-3 {
                assert!(
                    dy.abs() < 110.0 && (dy / 0.6144 - (dy / 0.6144).round()).abs() < 0.01,
                    "off-lattice yaw delta {dy}"
                );
            }
            if dp.abs() > 1e-3 && motor.angle.pitch().abs() < 90.0 {
                assert!(
                    (dp / 0.6144 - (dp / 0.6144).round()).abs() < 0.01,
                    "off-lattice pitch delta {dp}"
                );
            }
            prev = motor.angle;
        }
    }

    #[test]
    fn walking_intent_emits_movement_keys() {
        let (mut b, _) = belief_with_log();
        let mut body = body();
        let mut rng = Rng::from_seed(6);
        let target = BlockPos::new(6, 64, 0);
        assert!(body.begin(Intent::GoTo { target }, &b, &mut rng, 20));
        let mut moved = false;
        for t in 0..200u64 {
            b.tick = t;
            let (motor, _) = body.tick(&b, None, &mut rng, 20);
            if !motor.input.keys.is_empty() {
                moved = true;
                break;
            }
        }
        assert!(moved, "walking never pressed a movement key");
    }

    #[test]
    fn unreachable_dig_is_refused_rather_than_retried_forever() {
        // The end-to-end version of FINDINGS #4: brain says walk, body says no,
        // brain is told and changes.
        let (mut b, _) = belief_with_log();
        let far = BlockPos::new(30, 64, 0);
        for n in far.neighbours6() {
            b.world.see_block(n, BlockId::new("air"), 0, true);
        }
        b.world.see_block(far, BlockId::new("oak_log"), 0, false);
        let mut brain = Brain::new();
        let mut body = body();
        let mut rng = Rng::from_seed(7);
        let mut refusals = 0;
        for t in 0..50u64 {
            b.tick = t;
            let d = brain.decide(&b);
            // The brain must never even ask to dig out of reach: it walks.
            assert!(
                !matches!(d.intent, Intent::Dig { target } if target == far),
                "brain issued a dig at an out-of-reach block"
            );
            if body.begin(d.intent.clone(), &b, &mut rng, 20) {
                body.tick(&b, None, &mut rng, 20);
            } else {
                refusals += 1;
                brain.on_intent_failed();
            }
        }
        assert_eq!(refusals, 0, "the body should never have had to refuse");
    }

    #[test]
    fn determinism_is_bit_exact() {
        let run = || {
            let (mut b, log) = belief_with_log();
            let mut body = body();
            let mut rng = Rng::from_seed(77);
            body.begin(Intent::Dig { target: log }, &b, &mut rng, 20);
            let mut trace = Vec::new();
            for t in 0..120u64 {
                b.tick = t;
                let (m, s) = body.tick(&b, None, &mut rng, 20);
                trace.push((
                    m.angle.yaw().to_bits(),
                    m.angle.pitch().to_bits(),
                    s.finished,
                ));
            }
            trace
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn a_1_8_attack_does_not_wait_for_a_cooldown() {
        // 1.8 has no attack cooldown; a bot that waits there fights wrong.
        use mc_belief::SeenEntity;
        let (mut b, _) = belief_with_log();
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        b.entities.visible.push(SeenEntity {
            id: 1,
            kind: mc_belief::EntityKind::Zombie,
            pos: Vec3::new(1.5, 64.0, 0.5),
            distance: 1.0,
            reachable: true,
        });
        let mut body = Body::new(
            MouseLattice::new(MouseSensitivity::DEFAULT),
            HumanProfile::default(),
        )
        .with_version(mc_knowledge::Version::V1_8);
        let mut rng = Rng::from_seed(1);
        assert!(body.begin(Intent::Attack { entity_id: 1 }, &b, &mut rng, 20));
        let mut swings = 0;
        for t in 0..80u64 {
            b.tick = t;
            let (m, s) = body.tick(&b, None, &mut rng, 20);
            if m.input.attack {
                swings += 1;
            }
            if s.finished {
                break;
            }
        }
        assert_eq!(swings, 1, "1.8 should swing on the first ready tick");
    }

    #[test]
    fn a_modern_attack_waits_for_the_cooldown() {
        use mc_belief::SeenEntity;
        let (mut b, _) = belief_with_log();
        b.inventory.add(mc_types::ItemId::new("iron_sword"), 1);
        b.inventory.selected = 0;
        b.entities.visible.push(SeenEntity {
            id: 1,
            kind: mc_belief::EntityKind::Zombie,
            pos: Vec3::new(1.5, 64.0, 0.5),
            distance: 1.0,
            reachable: true,
        });
        let mut body = Body::new(
            MouseLattice::new(MouseSensitivity::DEFAULT),
            HumanProfile::default(),
        )
        .with_version(mc_knowledge::Version::Latest);
        let mut rng = Rng::from_seed(1);
        assert!(body.begin(Intent::Attack { entity_id: 1 }, &b, &mut rng, 20));
        let mut first_swing_at = None;
        for t in 0..80u64 {
            b.tick = t;
            let (m, s) = body.tick(&b, None, &mut rng, 20);
            if m.input.attack && first_swing_at.is_none() {
                first_swing_at = Some(t);
            }
            if s.finished {
                break;
            }
        }
        let at = first_swing_at.expect("never swung");
        // Reaction delay + 13-tick sword cooldown + a little lateness.
        assert!(at >= 13, "swung at tick {at}, before the cooldown");
    }

    #[test]
    fn eat_holds_use_for_32_ticks() {
        let (mut b, _) = belief_with_log();
        b.inventory.add(mc_types::ItemId::new("bread"), 1);
        let mut body = body();
        let mut rng = Rng::from_seed(8);
        assert!(body.begin(Intent::Eat, &b, &mut rng, 20));
        let mut use_ticks = 0;
        for t in 0..80u64 {
            b.tick = t;
            let (m, s) = body.tick(&b, None, &mut rng, 20);
            if m.input.use_item {
                use_ticks += 1;
            }
            if s.finished {
                break;
            }
        }
        assert_eq!(use_ticks, 32, "eating must hold use for exactly 32 ticks");
    }

    #[test]
    fn status_reports_each_activity() {
        let (mut b, log) = belief_with_log();
        let mut body = body();
        let mut rng = Rng::from_seed(9);
        body.begin(Intent::Dig { target: log }, &b, &mut rng, 20);
        let mut saw_aiming = false;
        let mut saw_digging = false;
        for t in 0..200u64 {
            b.tick = t;
            let (_, s) = body.tick(&b, None, &mut rng, 20);
            if matches!(s.activity, Activity::Aiming) {
                saw_aiming = true;
            }
            if matches!(s.activity, Activity::Digging { .. }) {
                saw_digging = true;
            }
            if s.finished {
                break;
            }
        }
        assert!(saw_aiming, "dig should aim before it swings");
        assert!(saw_digging, "dig should reach the digging state");
    }

    #[test]
    fn idle_intent_completes_after_its_ticks() {
        let (mut b, _) = belief_with_log();
        let mut body = body();
        let mut rng = Rng::from_seed(10);
        body.begin(Intent::Idle { ticks: 5 }, &b, &mut rng, 20);
        let mut ticks = 0;
        for t in 0..100u64 {
            b.tick = t;
            let (_, s) = body.tick(&b, None, &mut rng, 20);
            ticks += 1;
            if s.finished {
                break;
            }
        }
        // reaction delay + 5 ticks
        assert!(ticks >= 5, "{ticks}");
        assert!(ticks < 40, "{ticks}");
    }
}
