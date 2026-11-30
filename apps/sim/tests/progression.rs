//! End-to-end progression. This is the test the whole project was blocked on:
//! *"agent moves and perceives correctly, but progression is still being
//! debugged"*.
//!
//! These run the full composed loop — perceive, decide, actuate, physics, audit —
//! and assert on the **inventory**, not on internals. A milestone reached by
//! accident cannot pass, because the assertion is "the agent holds the thing".

use mc_perception::WorldView;
use mc_types::Vec3;
use mcbot_sim::{AgentLoop, BlockPos, Milestone, World};

/// A superflat wood world: the agent stands in a small oak forest.
fn wood_world() -> World {
    World::superflat(32, 8, 6)
}

fn at_least(m: Milestone, target: Milestone) -> bool {
    m >= target
}

#[test]
fn the_agent_gathers_wood_within_400_ticks() {
    // FINDINGS #18: write the end-to-end assertion first and let it fail. This is
    // the first rung, and the one broken in the first build — drops were read after
    // physics removed the block, so the inventory stayed empty forever.
    let mut sim = AgentLoop::new(wood_world(), Vec3::new(4.5, 8.0, 4.5), 1);
    sim.run(400);
    assert!(
        sim.inventory_count("oak_log") > 0,
        "no wood after 400 ticks; inventory {:?}, last {:?}",
        sim.inventory.summary(),
        sim.trace.last()
    );
}

#[test]
fn the_agent_processes_wood_into_planks_and_a_table() {
    let mut sim = AgentLoop::new(wood_world(), Vec3::new(4.5, 8.0, 4.5), 1);
    sim.run(1200);
    // Crafting must actually change the inventory. An earlier version only animated
    // the craft, so the milestone never advanced.
    let planks_or_table = sim.inventory_count("oak_planks") + sim.inventory_count("crafting_table");
    assert!(
        planks_or_table > 0,
        "no planks or table after 1200 ticks; inventory: {:?}",
        sim.inventory.summary()
    );
}

#[test]
fn the_agent_crafts_a_wooden_pickaxe() {
    // The first tool is proof the whole loop is wired: wood, planks, sticks, table
    // placement, 3x3 crafting.
    let mut sim = AgentLoop::new(wood_world(), Vec3::new(4.5, 8.0, 4.5), 1);
    sim.run(1500);
    assert!(
        sim.inventory_count("wooden_pickaxe") > 0,
        "no wooden pickaxe after 1500 ticks; inventory: {:?}, last: {:?}",
        sim.inventory.summary(),
        sim.trace.last()
    );
}

#[test]
fn the_agent_reaches_stone_tools() {
    // Wood -> pickaxe -> dig down -> stone -> stone tools. The first point where the
    // agent must reason about terrain it cannot simply see.
    let mut sim = AgentLoop::new(wood_world(), Vec3::new(4.5, 8.0, 4.5), 7);
    let reached = sim.run_until(4000, |r| at_least(r.milestone, Milestone::StoneTools));
    assert!(
        reached.is_some(),
        "never reached stone tools in 4000 ticks; inventory: {:?}",
        sim.inventory.summary()
    );
    assert!(
        sim.inventory_count("cobblestone") > 0 || sim.inventory_count("stone_pickaxe") > 0,
        "no cobblestone gathered; inventory: {:?}",
        sim.inventory.summary()
    );
}

#[test]
fn the_agent_builds_and_places_a_furnace() {
    let mut sim = AgentLoop::new(wood_world(), Vec3::new(4.5, 8.0, 4.5), 7);
    let reached = sim.run_until(6000, |r| at_least(r.milestone, Milestone::RawIron));
    assert!(
        reached.is_some(),
        "never got past the furnace in 6000 ticks; inventory: {:?}",
        sim.inventory.summary()
    );
    assert!(
        sim.base.built.values().any(|b| b.path() == "furnace"),
        "did not place a furnace; built: {:?}",
        sim.base.built.keys().collect::<Vec<_>>()
    );
}

#[test]
fn the_agent_puts_iron_ore_into_its_inventory() {
    // Scoped deliberately: iron is placed directly under the agent's feet so the
    // test isolates "ore -> raw iron -> inventory". Locating a distant vein by
    // branch mining is a separate, smaller problem.
    let mut world = World::superflat(24, 8, 2);
    // A band of ore through the whole stone layer, so wherever the agent descends it
    // meets some. This test isolates "ore -> inventory", not vein-finding.
    // Ore through the *deep* stone only, leaving plenty of ordinary stone above it
    // to make a pickaxe from first.
    for x in 1..23 {
        for z in 1..23 {
            for y in 2..4 {
                let p = BlockPos::new(x, y, z);
                // Half ore, half stone: enough iron to find, enough stone to make the
                // pickaxe that mines it.
                if (x + z + y) % 2 == 0
                    && world
                        .block(&p)
                        .map(|b| b.path() == "stone")
                        .unwrap_or(false)
                {
                    world.set(p, "iron_ore");
                }
            }
        }
    }
    let mut sim = AgentLoop::new(world, Vec3::new(5.5, 8.0, 5.5), 3);
    sim.run(4000);
    let iron = sim.inventory_count("raw_iron")
        + sim.inventory_count("iron_ingot")
        + sim.inventory_count("iron_ore");
    assert!(
        iron > 0,
        "never picked up iron; inventory: {:?}, last: {:?}",
        sim.inventory.summary(),
        sim.trace.last()
    );
}

#[test]
fn a_whole_session_has_zero_conformance_violations() {
    // The invariant that matters most: the agent never does something illegal.
    // "Zero", not "few" (FINDINGS #18).
    let mut sim = AgentLoop::new(wood_world(), Vec3::new(4.5, 8.0, 4.5), 11);
    sim.run(3000);
    assert!(
        sim.violations.is_empty(),
        "conformance violations: {:?}",
        sim.violations
    );
}

#[test]
fn a_whole_session_is_on_the_mouse_lattice() {
    // The tellcheck audit over a real composed run, not a synthetic log.
    let mut sim = AgentLoop::new(wood_world(), Vec3::new(4.5, 8.0, 4.5), 13);
    sim.run(2000);
    let report = sim.tell_report();
    for name in [
        "off_lattice_rotation_ratio",
        "sub_pixel_rotation_ratio",
        "max_turn_deg_per_tick",
    ] {
        assert!(
            report.stat(name).map(|s| s.passes()).unwrap_or(false),
            "{name} failed on a real run:\n{}",
            report.render()
        );
    }
}
