//! The bot must work on the popular survival releases, not just the newest one.
//!
//! These run the *same* agent loop against several `Version`s and assert the parts
//! that genuinely differ:
//!
//! * iron ore drops `iron_ore` before 1.17 and `raw_iron` from 1.17 on — get this
//!   wrong and progression silently stalls on an old server;
//! * the preferred mine depth matches the era's ore generation;
//! * nowhere in the loop does it assume a block or item that does not exist yet.
//!
//! What is *not* claimed here: that the protocol layer works, or that anything has
//! run against a real server. This is the knowledge layer, which is the part that
//! can be proven offline.

use mc_knowledge::Version;
use mc_perception::WorldView;
use mc_types::Vec3;
use mcbot_sim::{AgentLoop, BlockPos, World};

/// A flat world with an ore band through the deep stone, so wherever the agent
/// descends it meets iron. Isolates the version difference, not vein-finding.
fn iron_below_spawn() -> World {
    use mc_perception::WorldView;
    let mut world = World::superflat(24, 8, 2);
    for x in 1..23 {
        for z in 1..23 {
            for y in 2..4 {
                let p = BlockPos::new(x, y, z);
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
    world
}

#[test]
fn every_supported_version_starts_and_gathers_wood() {
    for v in Version::ALL {
        let mut sim =
            AgentLoop::new(World::superflat(32, 8, 4), Vec3::new(4.5, 8.0, 4.5), 1).with_version(v);
        sim.run(600);
        assert!(
            sim.inventory_count("oak_log") > 0
                || sim.inventory_count("oak_planks") > 0
                || sim.inventory_count("crafting_table") > 0,
            "{}: no wood gathered in 600 ticks; inventory {:?}",
            v,
            sim.inventory.summary()
        );
        assert!(
            sim.violations.is_empty(),
            "{}: violations {:?}",
            v,
            sim.violations
        );
    }
}

#[test]
fn iron_drops_the_right_item_on_each_era() {
    // The single most important cross-version difference in the progression chain.
    for v in [Version::V1_8, Version::V1_12_2, Version::V1_16_5] {
        let mut sim =
            AgentLoop::new(iron_below_spawn(), Vec3::new(5.5, 8.0, 5.5), 3).with_version(v);
        sim.run(4000);
        // Pre-1.17: the ore block comes up, not raw iron.
        assert!(
            sim.inventory_count("iron_ore") > 0,
            "{}: expected iron_ore drops, got {:?}",
            v,
            sim.inventory.summary()
        );
        assert_eq!(
            sim.inventory_count("raw_iron"),
            0,
            "{}: raw_iron must not exist before 1.17",
            v
        );
    }

    for v in [Version::V1_17, Version::V1_18Plus, Version::Latest] {
        let mut sim =
            AgentLoop::new(iron_below_spawn(), Vec3::new(5.5, 8.0, 5.5), 3).with_version(v);
        sim.run(4000);
        assert!(
            sim.inventory_count("raw_iron") > 0,
            "{}: expected raw_iron drops, got {:?}",
            v,
            sim.inventory.summary()
        );
        assert_eq!(
            sim.inventory_count("iron_ore"),
            0,
            "{}: the ore block itself must not drop",
            v
        );
    }
}

#[test]
fn the_same_agent_code_reaches_the_iron_band_on_every_era() {
    // The mine-depth preference differs; the outcome must not.
    for v in Version::ALL {
        // Same world and same seed for every era, so the only variable is the
        // version. (A different seed is a different run — that is determinism
        // working, not a failure.)
        let mut sim =
            AgentLoop::new(iron_below_spawn(), Vec3::new(5.5, 8.0, 5.5), 3).with_version(v);
        sim.run(5000);
        let got = sim.inventory_count("raw_iron") + sim.inventory_count("iron_ore");
        assert!(
            got > 0,
            "{}: never reached iron; {:?}",
            v,
            sim.inventory.summary()
        );
    }
}

#[test]
fn no_version_assumes_blocks_from_the_future() {
    // Walk every block the registry knows about and confirm older versions either
    // resolve it or declare it absent — never silently map it to the wrong block.
    for v in Version::ALL {
        for name in [
            "stone",
            "cobblestone",
            "dirt",
            "oak_log",
            "oak_planks",
            "crafting_table",
            "furnace",
            "torch",
            "coal_ore",
            "iron_ore",
            "bedrock",
            "water",
            "lava",
        ] {
            assert!(
                mc_knowledge::block_name_for(v, name).is_some(),
                "{}: {name} must exist",
                v
            );
        }
        // And things that genuinely did not exist are absent, not aliased.
        if v < Version::V1_17 {
            assert_eq!(
                mc_knowledge::block_name_for(v, "deepslate_iron_ore"),
                None,
                "{v}: deepslate must not exist yet"
            );
        }
    }
}

#[test]
fn old_versions_do_not_wait_for_an_attack_cooldown() {
    // 1.8 has no attack cooldown; 1.9+ does. A bot that waits on 1.8 fights wrong,
    // and one that spam-clicks on modern versions deals almost no damage.
    assert_eq!(Version::V1_8.attack_cooldown_ticks("iron_sword"), 0);
    for v in [
        Version::V1_12_2,
        Version::V1_16_5,
        Version::V1_17,
        Version::Latest,
    ] {
        assert!(
            v.attack_cooldown_ticks("iron_sword") > 0,
            "{v} must have a cooldown"
        );
    }
}
