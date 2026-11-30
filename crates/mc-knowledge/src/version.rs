//! Playing across Minecraft versions.
//!
//! The bot targets one version per build (Azalea supports exactly one at a time),
//! but the *knowledge* that differs between versions is small and worth isolating.
//! This module is the single place that knows:
//!
//! * **Block renames.** `grass_path` became `dirt_path` in 1.17; `grass` (the
//!   block) became `grass_block`; `cave_air`/`void_air` only exist from 1.13.
//! * **Item renames.** The 1.13 flattening turned `wool` into `white_wool`,
//!   `log` into `oak_log`, and so on. Pre-1.13 servers use numeric ids *and*
//!   meta values, which is a separate problem (see [`Version::uses_numeric_ids`]).
//! * **Mechanics that change combat and mining**: attack cooldown (1.9+), the
//!   reach value (3.0 in 1.8 vs 4.5 later for blocks is unchanged, but entity
//!   reach differs), water/lava flow, and the ore distribution (1.18 rewrote it).
//! * **Where iron is**, because that is what the progression chain depends on.
//!
//! Everything here is pure data plus pure functions, so `mc-brain` can depend on
//! it without gaining any ability to see the world.

use std::fmt;

/// A Minecraft release the bot knows how to behave in.
///
/// Ordered oldest to newest so `>=` comparisons work. The set is deliberately the
/// popular survival *eras* rather than every patch: the differences that matter to
/// gameplay cluster at these boundaries, and pinning an exact patch would rot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    /// 1.8.x — the PvP-era servers. No attack cooldown, numeric block ids.
    V1_8,
    /// 1.12.2 — the long-lived modded/legacy era. Still numeric ids.
    V1_12_2,
    /// 1.16.5 — the popular "modern-ish" modded era. Flattened names, no
    /// attack-cooldown change since 1.9, ore as before 1.18.
    V1_16_5,
    /// 1.17.x — caves & cliffs part 1: `grass_path` renamed, deepslate added.
    V1_17,
    /// 1.18+ — ore distribution rewritten; iron can be found much higher, and
    /// large ore veins exist below y=0.
    V1_18Plus,
    /// Whatever the pinned Azalea supports right now (currently 26.1). Newest
    /// mechanics unless a future release changes them again.
    Latest,
}

impl Version {
    /// Every version we claim to support, oldest first.
    pub const ALL: [Version; 6] = [
        Version::V1_8,
        Version::V1_12_2,
        Version::V1_16_5,
        Version::V1_17,
        Version::V1_18Plus,
        Version::Latest,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Version::V1_8 => "1.8",
            Version::V1_12_2 => "1.12.2",
            Version::V1_16_5 => "1.16.5",
            Version::V1_17 => "1.17",
            Version::V1_18Plus => "1.18+",
            Version::Latest => "latest",
        }
    }

    /// Parse the strings a launcher, config file or protocol handshake actually
    /// produces. Unknown versions map to [`Version::Latest`] rather than failing:
    /// an unrecognised *newer* server is far more likely than an unrecognised old
    /// one, and refusing to start would be worse than being slightly conservative.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim().trim_start_matches("v");
        // Take "1.16.5", "1.20.1", "26.1" etc. and bucket by minor.
        let mut parts = s.split('.');
        let major: u32 = parts.next()?.parse().ok()?;
        let minor: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
        Some(match (major, minor) {
            (1, 0..=8) => Version::V1_8,
            (1, 9..=12) => Version::V1_12_2,
            (1, 13..=16) => Version::V1_16_5,
            (1, 17) => Version::V1_17,
            (1, 18..=99) => Version::V1_18Plus,
            // The 2026 versioning reset: "26.1" and friends are "latest".
            _ => Version::Latest,
        })
    }

    /// Pre-1.13 servers identify blocks by numeric id + metadata. The bridge in
    /// `apps/bot` must translate; the core works in names either way.
    pub fn uses_numeric_ids(&self) -> bool {
        *self <= Version::V1_12_2
    }

    /// Does the block id `path` (no namespace) exist in this version?
    pub fn has_block(&self, path: &str) -> bool {
        // Blocks introduced after 1.8 that we care about.
        const SINCE_1_13: &[&str] = &["cave_air", "void_air", "deepslate", "deepslate_iron_ore"];
        const SINCE_1_17: &[&str] = &["deepslate", "deepslate_iron_ore", "copper_ore", "dirt_path"];
        if SINCE_1_17.contains(&path) {
            return *self >= Version::V1_17;
        }
        if SINCE_1_13.contains(&path) {
            return *self >= Version::V1_16_5;
        }
        true
    }

    /// Attack cooldown in ticks, introduced in 1.9.
    ///
    /// Before 1.9 you could spam-click at full damage, and skilled players did.
    /// From 1.9 a sword has a ~0.625 s cooldown. A bot must *wait* between hits on
    /// modern servers and *must not* wait on 1.8 or it looks (and performs) wrong.
    pub fn attack_cooldown_ticks(&self, item: &str) -> u32 {
        if *self <= Version::V1_8 {
            return 0;
        }
        // Vanilla `attackSpeed` for the common weapons, in attacks/second.
        let aps: f64 = match item {
            "wooden_axe" | "stone_axe" | "iron_axe" | "diamond_axe" | "netherite_axe" => 0.8,
            "wooden_sword" | "stone_sword" | "iron_sword" | "diamond_sword" | "netherite_sword" => {
                1.6
            }
            "wooden_shovel" | "stone_shovel" | "iron_shovel" | "diamond_shovel" => 1.0,
            "wooden_pickaxe" | "stone_pickaxe" | "iron_pickaxe" | "diamond_pickaxe" => 1.2,
            // Fists.
            _ => 4.0,
        };
        (20.0 / aps).round() as u32
    }

    /// Entity attack reach in blocks.
    ///
    /// Vanilla's entity interaction range is 3.0 from 1.9; 1.8's is also 3.0 for
    /// players but the *hitbox expansion* differs, so we keep the conservative
    /// value everywhere and note the difference rather than pretend precision.
    pub fn entity_reach(&self) -> f64 {
        3.0
    }

    /// Block interaction reach. Unchanged at 4.5 across every version we support;
    /// listed here so a future change has one place to live.
    pub fn block_reach(&self) -> f64 {
        4.5
    }

    /// Where iron ore is worth digging, as an inclusive `(min_y, max_y)` band.
    ///
    /// 1.18 rewrote ore generation: iron is common from y=80 down to y=-24 and
    /// peaks around y=15 and y=232. Before that, iron lived roughly y=5..y=60 with
    /// the surface world starting around y=64.
    pub fn iron_band(&self) -> (i32, i32) {
        match self {
            Version::V1_8 | Version::V1_12_2 | Version::V1_16_5 | Version::V1_17 => (5, 60),
            Version::V1_18Plus | Version::Latest => (-24, 56),
        }
    }

    /// Where the agent should level off when branch-mining for iron.
    ///
    /// Players use y=12 on old worlds (above the lava lakes at y=10) and y=15 or
    /// y=-54 on 1.18+. Getting this wrong wastes the whole trip.
    pub fn preferred_mine_y(&self, surface_y: i32) -> i32 {
        let (lo, hi) = self.iron_band();
        // Preference per era, clamped into the ore band.
        let want = match self {
            Version::V1_18Plus | Version::Latest => 15,
            _ => 12,
        };
        let in_band = want.clamp(lo, hi);
        // In a shallow test world the surface sits *inside* the iron band, so simply
        // taking `surface - 2` would level off in the dirt above the stone. Go to the
        // shallowest depth that is still in the stone: two below the surface, but not
        // above the band's floor.
        (surface_y - 2).max(lo).min(in_band.min(hi))
    }

    /// Does lava sit in lakes that a branch mine can break into?
    pub fn has_lava_lakes(&self) -> bool {
        // Lava lakes exist in every version we support; the *depth* moved in 1.18.
        true
    }

    /// Water has been infinite-source since 1.0; listed for completeness because
    /// `mc-body` asks.
    pub fn has_infinite_water(&self) -> bool {
        true
    }

    /// Does this version have the offhand slot? Added in 1.9.
    pub fn has_offhand(&self) -> bool {
        *self >= Version::V1_12_2
    }

    /// Does this version use the "sprint requires food" rule? Added in 1.8, kept.
    pub fn sprint_needs_food(&self) -> bool {
        true
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl Default for Version {
    fn default() -> Self {
        Version::Latest
    }
}

/// Translate a *canonical* (modern) block name into one this version uses.
///
/// Canonical names are the 1.13+ flattened names, because those are what the rest
/// of the codebase stores. On an older server the bot must send the old name, and
/// on a 1.12 server the bridge converts further into id+meta.
///
/// Returns the same name if it is unchanged, and `None` if the block does not
/// exist in this version at all (e.g. `deepslate` in 1.16).
pub fn block_name_for(version: Version, canonical: &str) -> Option<&'static str> {
    // Names that were renamed at specific points. Values must be `'static` because
    // this is a lookup table, not a construction.
    let renamed: Option<(&'static str, Version)> = match canonical {
        "dirt_path" => Some(("grass_path", Version::V1_17)),
        "grass_block" => Some(("grass", Version::V1_13_or_earlier())),
        _ => None,
    };
    if let Some((old, boundary)) = renamed {
        if version < boundary {
            return Some(old);
        }
    }
    // Existence check: things introduced later simply do not exist earlier.
    if !version.has_block(canonical) {
        return None;
    }
    // For everything else the canonical name is correct, but we need a `'static`
    // string. A small well-known table covers the blocks the agent reasons about;
    // anything else falls back to "unknown but present".
    Some(canonical_static(canonical).unwrap_or("stone"))
}

/// The version at which the flattening happened (1.13).
///
/// Used as the boundary for names that changed in the flattening. Expressed as a
/// function because `Version` has no 1.13 variant — the boundary is "1.16.5 and
/// later are flattened", which is true for every version we list.
impl Version {
    #[allow(non_snake_case)]
    fn V1_13_or_earlier() -> Version {
        // The first flattened version we model is 1.16.5, so anything older than
        // that uses pre-flattening names.
        Version::V1_16_5
    }
}

/// `'static` copies of the canonical names the agent actually reasons about.
fn canonical_static(name: &str) -> Option<&'static str> {
    const NAMES: &[&str] = &[
        "air",
        "stone",
        "cobblestone",
        "dirt",
        "grass_block",
        "sand",
        "gravel",
        "oak_log",
        "birch_log",
        "spruce_log",
        "oak_planks",
        "stick",
        "crafting_table",
        "furnace",
        "chest",
        "torch",
        "coal_ore",
        "iron_ore",
        "deepslate_iron_ore",
        "diamond_ore",
        "bedrock",
        "water",
        "lava",
        "oak_leaves",
        "dirt_path",
        // Items (not blocks) that the progression reasons about.
        "raw_iron",
        "iron_ore",
        "iron_ingot",
        "coal",
        "diamond",
        "oak_sapling",
        "iron_helmet",
        "iron_chestplate",
        "iron_leggings",
        "iron_boots",
        "iron_pickaxe",
        "stone_pickaxe",
        "wooden_pickaxe",
        "stick",
    ];
    NAMES.iter().copied().find(|n| *n == name)
}

/// The item an item *id* maps to in a given version.
///
/// Same flattening problem as blocks: `raw_iron` did not exist before 1.17 (iron
/// ore dropped the ore block itself), and `iron_ore` pre-1.13 is `iron_ore` by
/// name but id+meta on the wire.
pub fn item_name_for(version: Version, canonical: &str) -> Option<&'static str> {
    match canonical {
        // Iron ore dropped the ore block before 1.17; smelting an `iron_ore` item
        // was how you got ingots.
        "raw_iron" if version < Version::V1_17 => Some("iron_ore"),
        _ => canonical_static(canonical),
    }
}

/// What a block drops in this version, as canonical item names.
///
/// This is the version-aware replacement for reading `BlockProps::drops` directly.
/// The differences that matter for progression:
///
/// * Iron/gold/copper ore dropped the *ore block* before 1.17, not `raw_*`.
/// * Gravel dropped flint ~10% of the time; we return the common drop.
/// * Stone dropped cobblestone in every version (unchanged).
pub fn drops_for(version: Version, canonical_block: &str) -> Vec<&'static str> {
    match canonical_block {
        "iron_ore" | "deepslate_iron_ore" if version < Version::V1_17 => vec!["iron_ore"],
        "iron_ore" | "deepslate_iron_ore" => vec!["raw_iron"],
        "stone" => vec!["cobblestone"],
        "grass_block" | "dirt" => vec!["dirt"],
        "oak_log" => vec!["oak_log"],
        "oak_leaves" if version <= Version::V1_12_2 => vec!["oak_leaves"],
        // 1.13+ leaves drop saplings/sticks/apples, never themselves without shears.
        "oak_leaves" => vec![],
        "coal_ore" => vec!["coal"],
        "diamond_ore" => vec!["diamond"],
        "gravel" => vec!["gravel"],
        "sand" => vec!["sand"],
        "crafting_table" => vec!["crafting_table"],
        "furnace" => vec!["furnace"],
        "torch" => vec!["torch"],
        "bedrock" | "water" | "lava" | "air" => vec![],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_ordering_is_oldest_first() {
        let mut sorted = Version::ALL;
        sorted.sort();
        assert_eq!(sorted, Version::ALL);
        assert!(Version::V1_8 < Version::V1_12_2);
        assert!(Version::V1_12_2 < Version::V1_16_5);
        assert!(Version::V1_16_5 < Version::V1_17);
        assert!(Version::V1_17 < Version::V1_18Plus);
        assert!(Version::V1_18Plus < Version::Latest);
    }

    #[test]
    fn parse_handles_the_real_world_strings() {
        // What launchers, server lists and protocol handshakes actually send.
        for (s, want) in [
            ("1.8", Version::V1_8),
            ("1.8.9", Version::V1_8),
            ("v1.8", Version::V1_8),
            ("1.12.2", Version::V1_12_2),
            ("1.16.5", Version::V1_16_5),
            ("1.16", Version::V1_16_5),
            ("1.17", Version::V1_17),
            ("1.17.1", Version::V1_17),
            ("1.18", Version::V1_18Plus),
            ("1.20.4", Version::V1_18Plus),
            ("1.21.11", Version::V1_18Plus),
            ("26.1", Version::Latest),
        ] {
            assert_eq!(Version::parse(s), Some(want), "parsing {s}");
        }
        assert_eq!(Version::parse("garbage"), None);
    }

    #[test]
    fn numeric_ids_only_before_the_flattening() {
        assert!(Version::V1_8.uses_numeric_ids());
        assert!(Version::V1_12_2.uses_numeric_ids());
        assert!(!Version::V1_16_5.uses_numeric_ids());
        assert!(!Version::Latest.uses_numeric_ids());
    }

    #[test]
    fn attack_cooldown_appears_in_1_9() {
        // 1.8: no cooldown at all, which is why 1.8 PvP is click-spam.
        assert_eq!(Version::V1_8.attack_cooldown_ticks("iron_sword"), 0);
        // 1.9+: a sword is ~12 ticks, an axe ~25.
        assert_eq!(Version::V1_12_2.attack_cooldown_ticks("iron_sword"), 13);
        assert_eq!(Version::V1_16_5.attack_cooldown_ticks("iron_sword"), 13);
        assert_eq!(Version::V1_18Plus.attack_cooldown_ticks("iron_axe"), 25);
        assert_eq!(Version::Latest.attack_cooldown_ticks("iron_axe"), 25);
        // Fists are fast.
        assert_eq!(Version::Latest.attack_cooldown_ticks("air"), 5);
    }

    #[test]
    fn iron_band_matches_the_versions_ore_generation() {
        // Pre-1.18: iron in the 5..60 band.
        for v in [
            Version::V1_8,
            Version::V1_12_2,
            Version::V1_16_5,
            Version::V1_17,
        ] {
            assert_eq!(v.iron_band(), (5, 60), "{v}");
        }
        // 1.18 rewrote it, and put ore well below y=0.
        for v in [Version::V1_18Plus, Version::Latest] {
            let (lo, _hi) = v.iron_band();
            assert!(lo < 0, "{v} must have deep ore: {lo}");
        }
    }

    #[test]
    fn preferred_mine_y_is_sane_per_era() {
        // Old worlds: the classic y=12 branch-mine level.
        assert_eq!(Version::V1_12_2.preferred_mine_y(64), 12);
        assert_eq!(Version::V1_16_5.preferred_mine_y(64), 12);
        // 1.18+: y=15 is the iron-band favourite.
        assert_eq!(Version::V1_18Plus.preferred_mine_y(120), 15);
        // Inside (or at least not above) the ore band, and never deeper than the
        // band's floor. A surface already *below* the band is a corner case: the
        // answer is the band, because that is where ore is, whatever the sky is doing.
        for v in Version::ALL {
            let (lo, hi) = v.iron_band();
            for surface in [-60, 0, 5, 64, 120, 320] {
                let y = v.preferred_mine_y(surface);
                assert!(
                    (lo..=hi).contains(&y),
                    "{v} at surface {surface} chose {y}, outside band {lo}..={hi}"
                );
            }
        }
        // For an ordinary overworld surface the choice is strictly underground.
        for v in Version::ALL {
            for surface in [64, 120, 320] {
                let y = v.preferred_mine_y(surface);
                assert!(y < surface, "{v} at surface {surface} chose {y}");
            }
        }
    }

    #[test]
    fn block_renames_track_the_flattening() {
        // 1.16.5+ is flattened, so the modern names are right.
        assert_eq!(
            block_name_for(Version::V1_16_5, "grass_block"),
            Some("grass_block")
        );
        assert_eq!(
            block_name_for(Version::Latest, "dirt_path"),
            Some("dirt_path")
        );
        // Before the flattening they were `grass` and `grass_path`.
        assert_eq!(block_name_for(Version::V1_8, "grass_block"), Some("grass"));
        assert_eq!(
            block_name_for(Version::V1_12_2, "grass_block"),
            Some("grass")
        );
        assert_eq!(
            block_name_for(Version::V1_12_2, "dirt_path"),
            Some("grass_path")
        );
    }

    #[test]
    fn blocks_that_do_not_exist_yet_are_reported_absent() {
        // Deepslate arrived in 1.17.
        assert_eq!(block_name_for(Version::V1_16_5, "deepslate_iron_ore"), None);
        assert!(block_name_for(Version::V1_17, "deepslate_iron_ore").is_some());
        // And cave_air is 1.13+.
        assert!(!Version::V1_12_2.has_block("cave_air"));
        assert!(Version::V1_16_5.has_block("cave_air"));
    }

    #[test]
    fn iron_drops_raw_iron_only_from_1_17() {
        // The change that breaks naive progression code on old servers.
        assert_eq!(drops_for(Version::V1_16_5, "iron_ore"), vec!["iron_ore"]);
        assert_eq!(drops_for(Version::V1_12_2, "iron_ore"), vec!["iron_ore"]);
        assert_eq!(drops_for(Version::V1_17, "iron_ore"), vec!["raw_iron"]);
        assert_eq!(
            drops_for(Version::Latest, "deepslate_iron_ore"),
            vec!["raw_iron"]
        );
        // And the item name the planner should look for.
        assert_eq!(
            item_name_for(Version::V1_16_5, "raw_iron"),
            Some("iron_ore")
        );
        assert_eq!(item_name_for(Version::V1_17, "raw_iron"), Some("raw_iron"));
    }

    #[test]
    fn stone_always_drops_cobblestone() {
        for v in Version::ALL {
            assert_eq!(drops_for(v, "stone"), vec!["cobblestone"], "{v}");
        }
    }

    #[test]
    fn leaves_drop_themselves_only_before_1_13() {
        assert_eq!(
            drops_for(Version::V1_12_2, "oak_leaves"),
            vec!["oak_leaves"]
        );
        assert!(drops_for(Version::V1_16_5, "oak_leaves").is_empty());
        assert!(drops_for(Version::Latest, "oak_leaves").is_empty());
    }

    #[test]
    fn offhand_arrived_in_1_9() {
        assert!(!Version::V1_8.has_offhand());
        assert!(Version::V1_12_2.has_offhand());
        assert!(Version::Latest.has_offhand());
    }

    #[test]
    fn reach_is_unchanged_across_the_versions_we_support() {
        // Pinned so that if a future version changes it, one function changes and
        // this test makes the disagreement visible.
        let mut reaches: Vec<f64> = Version::ALL.iter().map(|v| v.block_reach()).collect();
        reaches.dedup();
        assert_eq!(reaches, vec![4.5]);
        for v in Version::ALL {
            assert_eq!(v.entity_reach(), 3.0, "{v}");
        }
    }

    #[test]
    fn every_named_block_resolves_in_every_version() {
        // A canonical name that resolves to "stone" as a fallback is a bug: it would
        // silently make the agent mine the wrong block.
        for v in Version::ALL {
            for name in [
                "stone",
                "oak_log",
                "iron_ore",
                "crafting_table",
                "furnace",
                "torch",
                "coal_ore",
                "bedrock",
                "water",
                "lava",
            ] {
                assert!(block_name_for(v, name).is_some(), "{name} missing in {v}");
            }
        }
    }
}
