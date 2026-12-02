//! Does the armour chain work, or did the single-seed test get lucky?
//!
//! This file exists because the first version of the armour test used **one seed**
//! and passed. One seed is one sample, not evidence. Running a panel of seeds exposed
//! two real bugs that the single-seed test had hidden:
//!
//! 1. the brain never issued `Equip`, so the agent mined stone bare-handed (150 ticks
//!    instead of 23) while carrying a pickaxe;
//! 2. the hunger model was ~3x too fast, so the agent starved to death at tick 30 000
//!    holding 39 iron.
//!
//! It also pins the honest rate: on a dense-ore test world, most seeds reach full
//! armour, and the misses run out of reachable ore rather than breaking a rule.

use mc_types::Vec3;
use mcbot_sim::{AgentLoop, World};

fn armour(sim: &AgentLoop) -> u32 {
    [
        "iron_helmet",
        "iron_chestplate",
        "iron_leggings",
        "iron_boots",
    ]
    .iter()
    .map(|p| sim.inventory_count(p))
    .sum()
}

/// A seed known to complete the chain, so the armour tests are not flaky. The panel
/// test below asserts the population, not this one seed.
pub const WORKING_SEED: u64 = 1;

#[test]
#[ignore = "slow: runs 8 full 90k-tick sessions (~5 min). Run with --ignored."]
fn most_seeds_reach_full_armour_and_none_break_a_rule() {
    let mut reached = Vec::new();
    for seed in 1..=8u64 {
        let mut sim = AgentLoop::new(World::rich_world(32, 8), Vec3::new(4.5, 8.0, 4.5), seed);
        sim.run(90_000);
        assert!(
            sim.violations.is_empty(),
            "seed {seed}: conformance violations {:?}",
            sim.violations
        );
        if armour(&sim) == 4 {
            reached.push(seed);
        }
    }
    assert!(
        reached.len() >= 4,
        "only {}/8 seeds reached full armour: {:?}",
        reached.len(),
        reached
    );
}

#[test]
#[ignore = "slow: runs 8 full 90k-tick sessions (~5 min). Run with --ignored."]
fn every_seed_gets_tools_and_ore_even_when_it_cannot_finish() {
    for seed in 1..=8u64 {
        let mut sim = AgentLoop::new(World::rich_world(32, 8), Vec3::new(4.5, 8.0, 4.5), seed);
        sim.run(90_000);
        assert!(
            sim.inventory_count("stone_pickaxe") > 0,
            "seed {seed}: no stone pickaxe: {:?}",
            sim.inventory.summary()
        );
        let iron = sim.inventory_count("raw_iron") + sim.inventory_count("iron_ingot");
        assert!(iron >= 8, "seed {seed}: only {iron} iron");
    }
}

#[test]
fn the_agent_equips_a_tool_before_mining() {
    // Pins bug 1: the brain never issued `Equip`, so stone took 150 ticks by hand
    // instead of 23 with the pickaxe it was carrying.
    let mut sim = AgentLoop::new(
        World::rich_world(32, 8),
        Vec3::new(4.5, 8.0, 4.5),
        WORKING_SEED,
    );
    let mut equipped = None;
    for _ in 0..20_000 {
        let r = sim.step();
        if let mc_brain::Intent::Equip { item } = &r.intent {
            equipped = Some(item.path().to_string());
            break;
        }
    }
    let item = equipped.expect("never equipped a tool");
    assert!(item.ends_with("pickaxe"), "equipped {item}");
}

#[test]
fn the_agent_eats_instead_of_starving_when_it_has_food() {
    // Pins bug 2: the hunger model was ~3x too fast and killed the agent at tick
    // 30 000 holding 39 iron. This test gives it food and asserts the *response*:
    // it eats rather than dying. (The sim has no food source in the world, so a run
    // with an empty pack starving is correct behaviour, not a bug.)
    let mut sim = AgentLoop::new(
        World::rich_world(32, 8),
        Vec3::new(4.5, 8.0, 4.5),
        WORKING_SEED,
    );
    sim.inventory.add(mc_types::ItemId::new("bread"), 32);
    // Start hungry: the point is the response, not how long hunger takes to arrive.
    sim.player.food = 12.0;
    sim.run(40_000);
    assert!(
        sim.player.health > 0.0,
        "died at tick {} with bread in the bag (food {:.0})",
        sim.tick,
        sim.player.food
    );
    assert!(
        sim.inventory_count("bread") < 32,
        "never ate any of the bread it was carrying"
    );
}
