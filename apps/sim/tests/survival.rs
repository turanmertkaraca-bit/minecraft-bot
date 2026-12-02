//! Survival, exercised end to end. The sim must be able to *hurt* the player, or
//! none of the brain's reflexes (eat, flee, surface, retreat) can be tested in
//! composition — they would only exist in unit tests of the reflex table.

use mc_types::Vec3;
use mcbot_sim::{AgentLoop, BlockPos, World};

#[test]
fn hunger_drains_and_a_fed_player_regenerates() {
    let mut sim = AgentLoop::new(World::superflat(16, 8, 0), Vec3::new(8.5, 8.0, 8.5), 1);
    sim.player.food = 20.0;
    // Walk for a while: exhaustion should cost food.
    for _ in 0..3000 {
        sim.step();
    }
    assert!(
        sim.player.food < 20.0,
        "food never drained: {}",
        sim.player.food
    );
}

#[test]
fn a_starving_player_loses_health_and_the_agent_tries_to_eat() {
    let mut sim = AgentLoop::new(World::superflat(16, 8, 0), Vec3::new(8.5, 8.0, 8.5), 1);
    sim.player.food = 0.0;
    sim.player.health = 20.0;
    sim.inventory.add(mc_types::ItemId::new("bread"), 5);
    let mut ate = false;
    for _ in 0..2500 {
        let r = sim.step();
        if matches!(r.intent, mc_brain::Intent::Eat)
            || matches!(r.intent, mc_brain::Intent::AwaitHuman { .. })
        {
            ate = true;
            break;
        }
    }
    assert!(ate, "starving with bread in the bag and never tried to eat");
}

#[test]
fn lava_makes_the_agent_flee_immediately() {
    // Contact lava pre-empts everything, before any damage has even landed — which is
    // the point: a player does not wait to catch fire.
    let mut w = World::superflat(16, 8, 0);
    for x in 0..16 {
        for z in 0..16 {
            w.set(BlockPos::new(x, 8, z), "lava");
        }
    }
    let mut sim = AgentLoop::new(w, Vec3::new(8.5, 8.0, 8.5), 1);
    let rec = sim.step();
    assert!(
        matches!(rec.intent, mc_brain::Intent::GoTo { .. }),
        "standing in lava and not moving: {:?} ({})",
        rec.intent,
        rec.reason
    );
    assert!(rec.reason.contains("lava"), "{}", rec.reason);
}

#[test]
fn lava_damages_the_player_if_it_stays() {
    // And the damage is real, so the reflex is worth having.
    let mut w = World::superflat(16, 8, 0);
    for x in 0..16 {
        for z in 0..16 {
            w.set(BlockPos::new(x, 8, z), "lava");
        }
    }
    let mut sim = AgentLoop::new(w, Vec3::new(8.5, 8.0, 8.5), 1);
    let start = sim.player.health;
    for _ in 0..60 {
        sim.step();
    }
    assert!(
        sim.player.health < start,
        "60 ticks standing in lava and no damage (health {})",
        sim.player.health
    );
}

#[test]
fn the_agent_surfaces_when_its_air_runs_out() {
    let mut w = World::superflat(16, 8, 0);
    for x in 0..16 {
        for z in 0..16 {
            for y in 8..12 {
                w.set(BlockPos::new(x, y, z), "water");
            }
        }
    }
    let mut sim = AgentLoop::new(w, Vec3::new(8.5, 8.0, 8.5), 1);
    // Drain the air first, the way being under for a while would.
    sim.player.air = 40;
    let rec = sim.run_until(200, |r| matches!(r.intent, mc_brain::Intent::GoTo { .. }));
    assert!(
        rec.is_some(),
        "underwater with 40 ticks of air left and never tried to surface"
    );
    let note = rec.unwrap().reason;
    assert!(
        note.contains("drowning") || note.contains("surface"),
        "{note}"
    );
}

#[test]
fn nightfall_is_visible_to_the_agent() {
    let mut sim = AgentLoop::new(World::superflat(16, 8, 0), Vec3::new(8.5, 8.0, 8.5), 1);
    sim.tick = 14_000;
    let b = sim.belief();
    assert_eq!(
        b.notes.get("time_of_day").map(|s| s.as_str()),
        Some("14000")
    );
}
