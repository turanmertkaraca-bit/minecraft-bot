//! Reading the agent's *holdings* and deciding which milestone it is on.
//!
//! This is a pure function of [`Belief`]: no world access, no "find nearest ore".
//! It answers one question — "given what I believe I own, what is the next thing
//! to achieve?" — and the answer is derived from inventory plus the base ledger,
//! never from terrain.
//!
//! # The milestone chain
//!
//! ```text
//! GetWood -> BasicCrafting -> WoodenPickaxe -> GetStone -> StoneTools
//!         -> Furnace -> RawIron -> IronIngots -> IronPickaxe -> IronArmor -> Endless
//! ```
//!
//! Armour costs, in ingots: boots 4, helmet 5, leggings 7, chestplate 8 = **24**.
//! Crafting is ordered cheapest-first so partial protection arrives early.

use mc_belief::{Belief, BlockPos};
use mc_knowledge::Planner;
use mc_types::ItemId;

/// Log species we treat as interchangeable.
pub const LOGS: &[&str] = &[
    "oak_log",
    "birch_log",
    "spruce_log",
    "jungle_log",
    "acacia_log",
    "dark_oak_log",
    "mangrove_log",
    "cherry_log",
];

/// Which stage of the iron progression the agent is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Milestone {
    GetWood,
    BasicCrafting,
    WoodenPickaxe,
    GetStone,
    StoneTools,
    Furnace,
    RawIron,
    IronIngots,
    IronPickaxe,
    IronArmor,
    Endless,
}

impl Milestone {
    pub fn name(&self) -> &'static str {
        match self {
            Milestone::GetWood => "GetWood",
            Milestone::BasicCrafting => "BasicCrafting",
            Milestone::WoodenPickaxe => "WoodenPickaxe",
            Milestone::GetStone => "GetStone",
            Milestone::StoneTools => "StoneTools",
            Milestone::Furnace => "Furnace",
            Milestone::RawIron => "RawIron",
            Milestone::IronIngots => "IronIngots",
            Milestone::IronPickaxe => "IronPickaxe",
            Milestone::IronArmor => "IronArmor",
            Milestone::Endless => "Endless",
        }
    }

    pub const ALL: [Milestone; 11] = [
        Milestone::GetWood,
        Milestone::BasicCrafting,
        Milestone::WoodenPickaxe,
        Milestone::GetStone,
        Milestone::StoneTools,
        Milestone::Furnace,
        Milestone::RawIron,
        Milestone::IronIngots,
        Milestone::IronPickaxe,
        Milestone::IronArmor,
        Milestone::Endless,
    ];
}

/// The inventory-and-ledger numbers the progression reasons about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Holdings {
    pub logs: u32,
    pub planks: u32,
    pub sticks: u32,
    pub cobblestone: u32,
    pub coal: u32,
    pub raw_iron: u32,
    pub iron_ingot: u32,
    /// A crafting table exists *somewhere* we may use it: inventory, base ledger,
    /// a known container, or a known block in the claimed area.
    pub has_table: bool,
    /// ...and specifically that one is *placed* in the world, which is what a
    /// 3x3 recipe needs. Keeping these separate is what stops the agent from
    /// crafting table after table: once placed, the item leaves the inventory, so
    /// a single `has_table` flag would read false forever.
    pub table_placed: bool,
    pub has_furnace: bool,
    pub furnace_placed: bool,
    /// The item itself, ready to be placed.
    pub table_item: bool,
    pub furnace_item: bool,
    pub wooden_pickaxe: bool,
    pub stone_pickaxe: bool,
    pub stone_axe: bool,
    pub stone_sword: bool,
    pub iron_pickaxe: bool,
    pub armor_pieces: u32,
}

/// Items the agent should keep in stock during Endless play.
pub const ENDLESS_TARGETS: &[(&str, u32)] = &[
    ("oak_log", 64),
    ("cobblestone", 128),
    ("coal", 32),
    ("torch", 32),
    ("iron_ingot", 16),
    ("bread", 16),
];

impl Holdings {
    /// Read holdings from a belief. Pure; does not mutate anything.
    pub fn read(b: &Belief) -> Self {
        let count = |s: &str| b.inventory.count(&ItemId::new(s));
        let any_log: u32 = LOGS.iter().map(|l| count(l)).sum();
        let armour = [
            "iron_helmet",
            "iron_chestplate",
            "iron_leggings",
            "iron_boots",
        ]
        .iter()
        .map(|p| count(p))
        .sum();

        let table_placed = b
            .base
            .built
            .values()
            .any(|id| id.path() == "crafting_table")
            || b.world
                .find_known(&mc_types::BlockId::new("crafting_table"))
                .into_iter()
                .any(|p| b.base.contains(&p));
        let furnace_placed = b.base.built.values().any(|id| id.path() == "furnace")
            || b.world
                .find_known(&mc_types::BlockId::new("furnace"))
                .into_iter()
                .any(|p| b.base.contains(&p));

        Holdings {
            logs: any_log,
            planks: count("oak_planks"),
            sticks: count("stick"),
            cobblestone: count("cobblestone"),
            coal: count("coal"),
            raw_iron: count("raw_iron"),
            iron_ingot: count("iron_ingot"),
            // A crafting table counts as available if it is in the inventory, in
            // the base ledger, or in a known container. Forgetting the last two
            // makes the agent craft endless tables.
            has_table: count("crafting_table") > 0
                || table_placed
                || b.base.stored_total(&ItemId::new("crafting_table")) > 0,
            table_placed,
            has_furnace: count("furnace") > 0
                || furnace_placed
                || b.base.stored_total(&ItemId::new("furnace")) > 0,
            furnace_placed,
            table_item: count("crafting_table") > 0,
            furnace_item: count("furnace") > 0,
            wooden_pickaxe: count("wooden_pickaxe") > 0,
            stone_pickaxe: count("stone_pickaxe") > 0,
            stone_axe: count("stone_axe") > 0,
            stone_sword: count("stone_sword") > 0,
            iron_pickaxe: count("iron_pickaxe") > 0,
            armor_pieces: armour,
        }
    }

    /// Full iron armour is the finish line for the scripted chain.
    pub fn has_full_iron_armor(&self) -> bool {
        self.armor_pieces >= 4
    }
}

/// Which milestone the holdings imply.
///
/// A pure decision tree over *holdings only*. Each clause is "do I have everything
/// this stage requires?", and the first unmet requirement wins. Written this way
/// rather than as a pile of thresholds because the earlier version could send the
/// agent *backwards* — having 4 planks banked was irrelevant once the table existed,
/// yet a `planks < 4` clause re-triggered crafting and stalled the chain.
pub fn current_milestone(h: &Holdings) -> Milestone {
    // Nothing to work with at all.
    if h.logs == 0 && h.planks == 0 {
        return Milestone::GetWood;
    }
    // Still holding raw logs: turn them into planks — but only while we do not yet
    // have the tools. Once the toolchain exists, spare logs are *restock* material,
    // not a reason to report the agent is back at the crafting stage. Without this
    // guard the milestone oscillated every time the agent topped up wood.
    let has_toolchain = h.wooden_pickaxe && h.stone_pickaxe;
    if h.logs > 0 && !has_toolchain {
        return Milestone::BasicCrafting;
    }
    // Need a table (craft it, then place it).
    if !h.has_table && !has_toolchain {
        return Milestone::BasicCrafting;
    }
    // A table exists but is only in the inventory: place it. `has_table` is true
    // for a held item, so this is the one case where BasicCrafting is still right.
    // Guard on `table_item` so a *placed* table (has_table true, table_item false)
    // does not loop back here forever.
    if h.table_item && !h.table_placed && !has_toolchain {
        return Milestone::BasicCrafting;
    }
    if !h.wooden_pickaxe {
        return Milestone::WoodenPickaxe;
    }
    if h.cobblestone < 3 {
        return Milestone::GetStone;
    }
    if !h.stone_pickaxe || !h.stone_axe || !h.stone_sword {
        return Milestone::StoneTools;
    }
    if !h.has_furnace {
        return Milestone::Furnace;
    }
    if h.furnace_item && !h.furnace_placed {
        return Milestone::Furnace;
    }
    if h.raw_iron < 24 && h.iron_ingot < 24 {
        return Milestone::RawIron;
    }
    if h.iron_ingot < 24 {
        return Milestone::IronIngots;
    }
    if !h.iron_pickaxe {
        return Milestone::IronPickaxe;
    }
    if !h.has_full_iron_armor() {
        return Milestone::IronArmor;
    }
    Milestone::Endless
}

/// How many of each raw material the scripted chain wants.
///
/// Derived from the recipe planner so the numbers cannot drift from the recipes.
pub fn needs(planner: &Planner) -> std::collections::BTreeMap<String, u32> {
    planner.progression_requirements()
}

/// Armour pieces still missing, cheapest first (boots, helmet, leggings, chest).
pub fn missing_armor(_h: &Holdings, b: &Belief) -> Vec<&'static str> {
    mc_knowledge::IRON_ARMOR_PIECES
        .iter()
        .filter(|p| b.inventory.count(&ItemId::new(**p)) == 0)
        .copied()
        .collect()
}

/// The nearest known position of any of `ids`, measured from the agent's feet.
pub fn nearest_known(b: &Belief, ids: &[&str]) -> Option<BlockPos> {
    let from = b.me.feet;
    ids.iter()
        .flat_map(|id| b.world.find_known(&mc_types::BlockId::new(*id)))
        .min_by_key(|p| p.manhattan(&from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_types::{BlockId, Vec3};

    fn empty() -> Belief {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        b.me.feet = BlockPos::new(0, 64, 0);
        b
    }

    #[test]
    fn fresh_agent_starts_at_get_wood() {
        let h = Holdings::read(&empty());
        assert_eq!(current_milestone(&h), Milestone::GetWood);
    }

    #[test]
    fn a_single_log_moves_to_basic_crafting() {
        let mut b = empty();
        b.inventory.add(ItemId::new("oak_log"), 1);
        let h = Holdings::read(&b);
        assert_eq!(h.logs, 1);
        assert_eq!(current_milestone(&h), Milestone::BasicCrafting);
    }

    #[test]
    fn any_log_species_counts() {
        let mut b = empty();
        b.inventory.add(ItemId::new("birch_log"), 3);
        b.inventory.add(ItemId::new("cherry_log"), 2);
        assert_eq!(Holdings::read(&b).logs, 5);
    }

    #[test]
    fn career_progression_walks_the_chain_in_order() {
        let mut b = empty();
        let mut seen = vec![current_milestone(&Holdings::read(&b))];

        // Wood -> planks/sticks/table.
        b.inventory.add(ItemId::new("oak_log"), 4);
        seen.push(current_milestone(&Holdings::read(&b)));
        b.inventory.remove(&ItemId::new("oak_log"), 4);
        b.inventory.add(ItemId::new("oak_planks"), 8);
        b.inventory.add(ItemId::new("stick"), 8);
        b.base
            .record_built(BlockPos::new(2, 64, 0), BlockId::new("crafting_table"));
        seen.push(current_milestone(&Holdings::read(&b)));

        // Wooden pickaxe.
        b.inventory.add(ItemId::new("wooden_pickaxe"), 1);
        seen.push(current_milestone(&Holdings::read(&b)));

        // Stone.
        b.inventory.add(ItemId::new("cobblestone"), 3);
        seen.push(current_milestone(&Holdings::read(&b)));

        // Stone tools.
        for t in ["stone_pickaxe", "stone_axe", "stone_sword"] {
            b.inventory.add(ItemId::new(t), 1);
        }
        seen.push(current_milestone(&Holdings::read(&b)));

        // Furnace: crafted and then placed. In the inventory alone it is not usable
        // for smelting, so `furnace_placed` is what advances the chain.
        b.base
            .record_built(BlockPos::new(3, 64, 0), BlockId::new("furnace"));
        seen.push(current_milestone(&Holdings::read(&b)));

        // Raw iron.
        b.inventory.add(ItemId::new("raw_iron"), 24);
        seen.push(current_milestone(&Holdings::read(&b)));

        // Ingots.
        b.inventory.remove(&ItemId::new("raw_iron"), 24);
        b.inventory.add(ItemId::new("iron_ingot"), 24);
        seen.push(current_milestone(&Holdings::read(&b)));

        // Iron pickaxe.
        b.inventory.add(ItemId::new("iron_pickaxe"), 1);
        seen.push(current_milestone(&Holdings::read(&b)));

        // Armour.
        for p in mc_knowledge::IRON_ARMOR_PIECES {
            b.inventory.add(ItemId::new(p), 1);
        }
        seen.push(current_milestone(&Holdings::read(&b)));

        assert_eq!(
            seen,
            vec![
                Milestone::GetWood,
                Milestone::BasicCrafting,
                Milestone::WoodenPickaxe,
                Milestone::GetStone,
                Milestone::StoneTools,
                Milestone::Furnace,
                Milestone::RawIron,
                Milestone::IronIngots,
                Milestone::IronPickaxe,
                Milestone::IronArmor,
                Milestone::Endless,
            ]
        );
    }

    #[test]
    fn a_placed_crafting_table_still_counts() {
        // The bug this guards: once placed, the table leaves the inventory and a
        // naive check crafts an endless supply of tables.
        let mut b = empty();
        b.inventory.add(ItemId::new("oak_planks"), 8);
        b.base
            .record_built(BlockPos::new(2, 64, 0), BlockId::new("crafting_table"));
        let h = Holdings::read(&b);
        assert!(h.has_table, "a table in the base ledger must count");
        assert!(h.table_placed, "the ledger entry means it is in the world");
        assert!(!h.table_item, "and therefore not still in the inventory");
        // With a placed table the agent must move on to the pickaxe, not loop back
        // to crafting tables forever.
        assert_eq!(current_milestone(&h), Milestone::WoodenPickaxe);
    }

    #[test]
    fn a_table_in_a_known_container_counts() {
        let mut b = empty();
        b.base.add_container(mc_belief::KnownContainer::new(
            BlockPos::new(5, 64, 5),
            true,
            1,
        ));
        let mut contents = std::collections::BTreeMap::new();
        contents.insert(ItemId::new("crafting_table"), 1u32);
        b.base
            .observe_container(&BlockPos::new(5, 64, 5), contents, 2);
        assert!(Holdings::read(&b).has_table);
    }

    #[test]
    fn a_known_table_block_in_the_base_area_counts() {
        let mut b = empty();
        b.base.found(BlockPos::new(0, 64, 0), "base");
        b.world.see_block(
            BlockPos::new(3, 64, 3),
            BlockId::new("crafting_table"),
            0,
            false,
        );
        assert!(Holdings::read(&b).has_table);
    }

    #[test]
    fn requirements_come_from_the_recipe_planner() {
        let planner = Planner::default();
        let n = needs(&planner);
        // The armour alone is 24 raw iron (5+8+7+4 ingots); the planner's
        // progression figure is that plus the toolchain's share, so it is >= 24.
        assert!(n.get("raw_iron").copied().unwrap_or(0) >= 24, "{n:?}");
        // Enough cobble for a stone pickaxe and a furnace (3 + 8 = 11).
        assert!(n.get("cobblestone").copied().unwrap_or(0) >= 11, "{n:?}");
        assert!(n.contains_key("oak_log"), "{n:?}");
    }

    #[test]
    fn missing_armour_is_ordered_cheapest_first() {
        let mut b = empty();
        b.inventory.add(ItemId::new("iron_boots"), 1);
        let missing = missing_armor(&Holdings::read(&b), &b);
        assert_eq!(
            missing,
            vec!["iron_helmet", "iron_leggings", "iron_chestplate"]
        );
    }

    #[test]
    fn nearest_known_works_across_species() {
        let mut b = empty();
        b.world
            .see_block(BlockPos::new(9, 64, 0), BlockId::new("birch_log"), 0, false);
        b.world
            .see_block(BlockPos::new(3, 64, 0), BlockId::new("oak_log"), 0, false);
        assert_eq!(nearest_known(&b, LOGS), Some(BlockPos::new(3, 64, 0)));
    }

    #[test]
    fn milestone_names_are_unique_and_ordered() {
        let mut names: Vec<&str> = Milestone::ALL.iter().map(|m| m.name()).collect();
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n);
        assert!(Milestone::GetWood < Milestone::Endless);
    }
}
