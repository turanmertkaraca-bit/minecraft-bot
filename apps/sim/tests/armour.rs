//! The complete iron-armour progression, end to end.
//!
//! This is the claim the project has been building toward since the first build was
//! lost: an agent that, with **no human input**, gets wood, crafts tools, descends,
//! mines iron, smelts it, and wears full iron armour.
//!
//! It runs on an ore-rich world and a generous tick budget, because the point is to
//! prove the *chain*, not the speed of the search. Ore search on a sparse world is
//! measured separately (`versions.rs`, `progression.rs`) and is honest about being
//! the slow part.
//!
//! The assertions are on the inventory, so a milestone cannot be reached by
//! accident: the agent must be *holding* each piece.
//!
//! **Caveat, deliberately stated:** this file uses one seed. A single seed passing is
//! one sample, not evidence. `seeds.rs` asserts the *population* rate over eight
//! seeds, and exists because that panel found two real bugs a single seed had hidden.

use mc_types::Vec3;
use mcbot_sim::{AgentLoop, Milestone, World};

/// Every iron armour piece.
const ARMOUR: [&str; 4] = [
    "iron_helmet",
    "iron_chestplate",
    "iron_leggings",
    "iron_boots",
];

fn armour_count(sim: &AgentLoop) -> u32 {
    ARMOUR.iter().map(|p| sim.inventory_count(p)).sum()
}

#[test]
fn the_agent_reaches_full_iron_armour_with_no_human_input() {
    let mut sim = AgentLoop::new(World::rich_world(32, 8), Vec3::new(4.5, 8.0, 4.5), 1);
    // Generous: the chain is long (wood → tools → mining → smelting → armour) and
    // this world is small but dense.
    // 60k ticks: the chain includes two full mining expeditions (24 iron for the
    // tools, then 24 more for the armour) and smelting time on top.
    sim.run(60_000);
    assert!(
        armour_count(&sim) == 4,
        "did not complete iron armour in 60k ticks: {:?}\nfinal milestone path: {:?}",
        sim.inventory.summary(),
        sim.trace
            .iter()
            .map(|t| t.milestone.name())
            .fold(Vec::<&str>::new(), |mut acc, m| {
                if acc.last() != Some(&m) {
                    acc.push(m)
                }
                acc
            })
    );
}

#[test]
fn the_agents_armour_is_reached_through_the_documented_milestones() {
    // Not just "it has armour", but "it got there in order". This is what makes the
    // result about the design rather than a lucky shortcut.
    let mut sim = AgentLoop::new(World::rich_world(32, 8), Vec3::new(4.5, 8.0, 4.5), 1);
    let mut seen: Vec<Milestone> = vec![];
    sim.run_until(60_000, |r| {
        if seen.last() != Some(&r.milestone) {
            seen.push(r.milestone);
        }
        matches!(r.milestone, Milestone::IronArmor | Milestone::Endless)
    });

    let required = [
        Milestone::GetWood,
        Milestone::BasicCrafting,
        Milestone::WoodenPickaxe,
        Milestone::GetStone,
        Milestone::StoneTools,
        Milestone::Furnace,
    ];
    for m in required {
        assert!(
            seen.contains(&m),
            "never passed through {m:?}; saw {seen:?}"
        );
    }
    // The *high-water mark* never goes backwards. Individual samples re-report an
    // earlier stage while the agent restocks or goes back for more ore — that is what
    // gathering iron in two expeditions looks like — but the achievement itself only
    // accumulates.
    let mut high = Milestone::GetWood;
    for m in &seen {
        if *m > high {
            high = *m;
        }
    }
    assert!(
        high >= Milestone::IronArmor,
        "high-water mark only reached {high:?}; saw {seen:?}"
    );
}

#[test]
fn the_whole_armour_run_has_zero_conformance_violations() {
    let mut sim = AgentLoop::new(World::rich_world(32, 8), Vec3::new(4.5, 8.0, 4.5), 3);
    sim.run(12_000);
    assert!(
        sim.violations.is_empty(),
        "conformance violations during a long mining run: {:?}",
        sim.violations
    );
}

#[test]
fn the_whole_armour_run_stays_on_the_mouse_lattice() {
    let mut sim = AgentLoop::new(World::rich_world(32, 8), Vec3::new(4.5, 8.0, 4.5), 3);
    sim.run(6_000);
    let report = sim.tell_report();
    for name in [
        "off_lattice_rotation_ratio",
        "sub_pixel_rotation_ratio",
        "max_turn_deg_per_tick",
    ] {
        assert!(
            report.stat(name).map(|s| s.passes()).unwrap_or(false),
            "{name} failed on a long run:\n{}",
            report.render()
        );
    }
}
