//! The agent must notice when it is somewhere it cannot play, and ask for help.
//!
//! Servers put you in a lobby, hub, tutorial or creative plot before survival. A
//! bot that keeps mining at the lobby's quartz is both useless and obvious. The
//! requirement is that it **stops and says so**, the way a person would.
//!
//! These run the whole composed loop over a purpose-built world, so this is the
//! behaviour of the agent, not just of the detection function.

use mc_types::Vec3;
use mcbot_sim::{AgentLoop, World};

/// A world made only of lobby blocks: a quartz plinth under glass.
fn lobby_world() -> World {
    let mut w = World::new(7);
    for x in 0..24 {
        for z in 0..24 {
            // A polished plinth with nothing natural about it.
            w.set(mcbot_sim::BlockPos::new(x, 7, z), "smooth_quartz");
            w.set(mcbot_sim::BlockPos::new(x, 6, z), "smooth_stone");
            for y in 8..11 {
                let wall = x == 0 || z == 0 || x == 23 || z == 23;
                if wall {
                    w.set(mcbot_sim::BlockPos::new(x, y, z), "white_stained_glass");
                }
            }
        }
    }
    w
}

#[test]
fn the_agent_asks_for_help_in_a_lobby_instead_of_mining_it() {
    let mut sim = AgentLoop::new(lobby_world(), Vec3::new(12.5, 8.0, 12.5), 1);
    let rec = sim.run_until(600, |r| {
        matches!(r.intent, mc_brain::Intent::AwaitHuman { .. })
    });
    let rec = rec.expect("never asked for help in a lobby");
    match &rec.intent {
        mc_brain::Intent::AwaitHuman { reason } => {
            assert!(
                reason.contains("lobby") || reason.contains("terrain"),
                "unhelpful request: {reason}"
            );
        }
        _ => unreachable!(),
    }
    // And it is not digging the lobby to pieces while it waits.
    let dug = sim.trace.iter().filter(|t| !t.broke.is_empty()).count();
    assert_eq!(dug, 0, "mined {dug} blocks of the lobby");
}

#[test]
fn the_agent_does_not_ask_for_help_in_normal_survival() {
    // The counterpart that matters: this must not fire on ordinary play, or every
    // join would immediately beg for assistance.
    let mut sim = AgentLoop::new(World::superflat(24, 8, 4), Vec3::new(4.5, 8.0, 4.5), 1);
    sim.run(1500);
    let asked = sim
        .trace
        .iter()
        .any(|t| matches!(t.intent, mc_brain::Intent::AwaitHuman { .. }));
    assert!(!asked, "asked for help during ordinary survival play");
    assert!(
        sim.inventory_count("oak_log") > 0
            || sim.inventory_count("oak_planks") > 0
            || sim.inventory_count("cobblestone") > 0,
        "did not play at all: {:?}",
        sim.inventory.summary()
    );
}

#[test]
fn adventure_mode_makes_the_agent_ask_immediately() {
    // The adapter reports that the server refuses block breaking.
    let mut sim = AgentLoop::new(World::superflat(24, 8, 4), Vec3::new(4.5, 8.0, 4.5), 1);
    sim.notes.insert("can_dig".into(), "false".into());
    let rec = sim.run_until(200, |r| {
        matches!(r.intent, mc_brain::Intent::AwaitHuman { .. })
    });
    let rec = rec.expect("did not notice adventure mode");
    match &rec.intent {
        mc_brain::Intent::AwaitHuman { reason } => {
            assert!(
                reason.contains("adventure") || reason.contains("break"),
                "{reason}"
            )
        }
        _ => unreachable!(),
    }
}

#[test]
fn the_help_request_is_stable_while_it_waits() {
    // Once it has asked, it should keep asking the same thing rather than flickering
    // between intents — that flicker is itself a bot tell.
    let mut sim = AgentLoop::new(lobby_world(), Vec3::new(12.5, 8.0, 12.5), 1);
    sim.run(300);
    let last: Vec<&mc_brain::Intent> = sim.trace.iter().rev().take(50).map(|t| &t.intent).collect();
    let all_waiting = last
        .iter()
        .all(|i| matches!(i, mc_brain::Intent::AwaitHuman { .. }));
    assert!(all_waiting, "flickered out of the help state");
}
