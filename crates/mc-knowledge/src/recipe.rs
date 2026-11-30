//! The crafting knowledge graph and the recipe planner.
//!
//! This turns "I want iron armour" into an ordered list of concrete actions.
//! Three things make it more than a recipe lookup:
//!
//! 1. **Recursive tool acquisition.** A stone pickaxe needs sticks, which need
//!    planks, which need logs; iron gear needs a stone pickaxe first. The planner
//!    expands the whole chain and reports exactly which raw materials must be dug
//!    out of the world.
//! 2. **Exact shaped grids.** Vanilla shaped recipes only produce the item when
//!    the ingredients occupy the right 3x3 slots, so `mc-body` drives the GUI
//!    from `Recipe::grid` rather than guessing.
//! 3. **Honest accounting.** Surplus output stays in the inventory instead of
//!    being silently dropped, and the top-level goal is *owned* while nested
//!    ingredients are *consumed*.

use std::collections::BTreeMap;

use mc_types::{ItemId, Slot};

/// Interned item name used inside recipes.
pub type ItemRef = &'static str;

/// A single stack of items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stack {
    pub item: ItemRef,
    pub count: u32,
}

impl Stack {
    pub const fn new(item: ItemRef, count: u32) -> Self {
        Stack { item, count }
    }
}

/// One ingredient requirement of a recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ingredient {
    /// Exactly this item and count.
    Exact(Stack),
    /// Any item from this set (e.g. any log species).
    AnyOf(Vec<ItemRef>, u32),
}

impl Ingredient {
    pub fn count(&self) -> u32 {
        match self {
            Ingredient::Exact(s) => s.count,
            Ingredient::AnyOf(_, c) => *c,
        }
    }

    pub fn options(&self) -> Vec<ItemRef> {
        match self {
            Ingredient::Exact(s) => vec![s.item],
            Ingredient::AnyOf(v, _) => v.clone(),
        }
    }
}

/// A 3x3 crafting grid. `None` is an empty slot.
pub type Grid = [[Option<ItemRef>; 3]; 3];

pub const EMPTY_GRID: Grid = [[None; 3]; 3];

/// A recipe the agent knows how to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub id: &'static str,
    pub output: Stack,
    /// Aggregate inputs, used by the planner for dependency expansion.
    pub inputs: Vec<Ingredient>,
    /// Exact slot placement, used by the body layer.
    pub grid: Grid,
    pub shapeless: bool,
    /// Needs a crafting table (3x3) rather than the 2x2 player grid.
    pub needs_table: bool,
    pub needs_furnace: bool,
    /// Smelting fuel units (planks-equivalent) consumed.
    pub fuel_units: u32,
}

impl Recipe {
    fn shaped(
        id: &'static str,
        out: ItemRef,
        n: u32,
        rows: [&'static str; 3],
        legend: &[(char, ItemRef)],
        table: bool,
    ) -> Self {
        let mut grid: Grid = EMPTY_GRID;
        let mut counts: BTreeMap<ItemRef, u32> = BTreeMap::new();
        for (r, row) in rows.iter().enumerate() {
            let bytes = row.as_bytes();
            assert!(bytes.len() <= 3, "recipe {id} row {r} is wider than 3");
            for (c, ch) in bytes.iter().enumerate() {
                let ch = *ch as char;
                if ch == ' ' {
                    continue;
                }
                let item = legend
                    .iter()
                    .find(|(k, _)| *k == ch)
                    .map(|(_, v)| *v)
                    .unwrap_or_else(|| panic!("recipe {id} has no legend entry for '{ch}'"));
                grid[r][c] = Some(item);
                *counts.entry(item).or_insert(0) += 1;
            }
        }
        let inputs = counts
            .into_iter()
            .map(|(item, count)| Ingredient::Exact(Stack::new(item, count)))
            .collect();
        Recipe {
            id,
            output: Stack::new(out, n),
            inputs,
            grid,
            shapeless: false,
            needs_table: table,
            needs_furnace: false,
            fuel_units: 0,
        }
    }

    fn shapeless(
        id: &'static str,
        out: ItemRef,
        n: u32,
        inputs: Vec<Ingredient>,
        table: bool,
    ) -> Self {
        Recipe {
            id,
            output: Stack::new(out, n),
            inputs,
            grid: EMPTY_GRID,
            shapeless: true,
            needs_table: table,
            needs_furnace: false,
            fuel_units: 0,
        }
    }

    fn smelt(id: &'static str, out: ItemRef, n: u32, input: ItemRef, fuel: u32) -> Self {
        Recipe {
            id,
            output: Stack::new(out, n),
            inputs: vec![Ingredient::Exact(Stack::new(input, 1))],
            grid: EMPTY_GRID,
            shapeless: true,
            needs_table: false,
            needs_furnace: true,
            fuel_units: fuel,
        }
    }

    /// Slot-level ingredient list for the GUI driver, in row-major order.
    pub fn placements(&self) -> Vec<(usize, ItemRef)> {
        let mut out = Vec::new();
        if self.shapeless {
            let mut i = 0usize;
            for ing in &self.inputs {
                for _ in 0..ing.count() {
                    out.push((i, ing.options()[0]));
                    i += 1;
                }
            }
        } else {
            for (r, row) in self.grid.iter().enumerate() {
                for (c, cell) in row.iter().enumerate() {
                    if let Some(item) = cell {
                        out.push((r * 3 + c, *item));
                    }
                }
            }
        }
        out
    }
}

const LOGS: &[ItemRef] = &[
    "oak_log",
    "birch_log",
    "spruce_log",
    "jungle_log",
    "acacia_log",
    "dark_oak_log",
    "mangrove_log",
    "cherry_log",
];

/// The agent's recipe book for the iron progression.
pub fn recipe_book() -> Vec<Recipe> {
    use Ingredient::AnyOf;

    vec![
        // ---------------- wood chain ----------------
        Recipe::shapeless(
            "planks_from_log",
            "oak_planks",
            4,
            vec![AnyOf(LOGS.to_vec(), 1)],
            false,
        ),
        Recipe::shaped(
            "stick_from_planks",
            "stick",
            4,
            ["P ", "P ", "  "],
            &[('P', "oak_planks")],
            false,
        ),
        Recipe::shaped(
            "crafting_table",
            "crafting_table",
            1,
            ["PP", "PP", "  "],
            &[('P', "oak_planks")],
            false,
        ),
        // ---------------- wooden tools ----------------
        Recipe::shaped(
            "wooden_pickaxe",
            "wooden_pickaxe",
            1,
            ["PPP", " S ", " S "],
            &[('P', "oak_planks"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "wooden_axe",
            "wooden_axe",
            1,
            ["PP ", "PS ", " S "],
            &[('P', "oak_planks"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "wooden_shovel",
            "wooden_shovel",
            1,
            [" P ", " S ", " S "],
            &[('P', "oak_planks"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "wooden_sword",
            "wooden_sword",
            1,
            [" P ", " P ", " S "],
            &[('P', "oak_planks"), ('S', "stick")],
            true,
        ),
        // ---------------- stone tools ----------------
        Recipe::shaped(
            "stone_pickaxe",
            "stone_pickaxe",
            1,
            ["CCC", " S ", " S "],
            &[('C', "cobblestone"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "stone_axe",
            "stone_axe",
            1,
            ["CC ", "CS ", " S "],
            &[('C', "cobblestone"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "stone_sword",
            "stone_sword",
            1,
            [" C ", " C ", " S "],
            &[('C', "cobblestone"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "stone_shovel",
            "stone_shovel",
            1,
            [" C ", " S ", " S "],
            &[('C', "cobblestone"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "furnace",
            "furnace",
            1,
            ["CCC", "C C", "CCC"],
            &[('C', "cobblestone")],
            true,
        ),
        Recipe::shaped(
            "torch",
            "torch",
            4,
            ["C  ", "S  ", "   "],
            &[('C', "coal"), ('S', "stick")],
            false,
        ),
        Recipe::shaped(
            "chest",
            "chest",
            1,
            ["PPP", "P P", "PPP"],
            &[('P', "oak_planks")],
            true,
        ),
        // ---------------- iron chain ----------------
        Recipe::smelt("iron_ingot_from_raw", "iron_ingot", 1, "raw_iron", 1),
        Recipe::shaped(
            "iron_pickaxe",
            "iron_pickaxe",
            1,
            ["III", " S ", " S "],
            &[('I', "iron_ingot"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "iron_axe",
            "iron_axe",
            1,
            ["II ", "IS ", " S "],
            &[('I', "iron_ingot"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "iron_sword",
            "iron_sword",
            1,
            [" I ", " I ", " S "],
            &[('I', "iron_ingot"), ('S', "stick")],
            true,
        ),
        Recipe::shaped(
            "iron_shovel",
            "iron_shovel",
            1,
            [" I ", " S ", " S "],
            &[('I', "iron_ingot"), ('S', "stick")],
            true,
        ),
        // ---------------- armour: the goal ----------------
        Recipe::shaped(
            "iron_helmet",
            "iron_helmet",
            1,
            ["III", "I I", "   "],
            &[('I', "iron_ingot")],
            true,
        ),
        Recipe::shaped(
            "iron_chestplate",
            "iron_chestplate",
            1,
            ["I I", "III", "III"],
            &[('I', "iron_ingot")],
            true,
        ),
        Recipe::shaped(
            "iron_leggings",
            "iron_leggings",
            1,
            ["III", "I I", "I I"],
            &[('I', "iron_ingot")],
            true,
        ),
        Recipe::shaped(
            "iron_boots",
            "iron_boots",
            1,
            ["I I", "I I", "   "],
            &[('I', "iron_ingot")],
            true,
        ),
    ]
}

/// Iron ingots required for a full suit: 5 + 8 + 7 + 4.
pub const IRON_ARMOR_INGOTS: u32 = 24;

/// The four armour pieces in crafting order (cheapest first).
pub const IRON_ARMOR_PIECES: [&str; 4] = [
    "iron_boots",
    "iron_helmet",
    "iron_leggings",
    "iron_chestplate",
];

/// A simple item to count map, ignoring slots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory(pub BTreeMap<String, u32>);

impl Inventory {
    pub fn new() -> Self {
        Inventory(BTreeMap::new())
    }

    pub fn from_pairs(pairs: &[(&str, u32)]) -> Self {
        let mut inv = Inventory::new();
        for (i, n) in pairs {
            inv.add(i, *n);
        }
        inv
    }

    pub fn get(&self, item: &str) -> u32 {
        *self.0.get(item).unwrap_or(&0)
    }

    pub fn add(&mut self, item: &str, n: u32) {
        *self.0.entry(item.to_string()).or_insert(0) += n;
    }

    pub fn remove(&mut self, item: &str, n: u32) {
        let e = self.0.entry(item.to_string()).or_insert(0);
        *e = e.saturating_sub(n);
        if *e == 0 {
            self.0.remove(item);
        }
    }

    pub fn has(&self, item: &str, n: u32) -> bool {
        self.get(item) >= n
    }

    pub fn total_of_any(&self, items: &[&str]) -> u32 {
        items.iter().map(|i| self.get(i)).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One step of a crafting plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CraftStep {
    /// Obtain N of an item from the world.
    Gather { item: String, count: u32 },
    /// Run a recipe `times` over.
    Craft { recipe: &'static str, times: u32 },
    /// Ensure a crafting table / furnace exists nearby.
    PlaceStation { block: String },
    /// Smelt in an already-placed furnace.
    Smelt { recipe: &'static str, times: u32 },
}

/// A complete ordered plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CraftPlan {
    pub steps: Vec<CraftStep>,
    /// Raw materials that must be gathered, aggregated.
    pub gather_totals: BTreeMap<String, u32>,
}

impl CraftPlan {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn craft_steps(&self) -> impl Iterator<Item = &CraftStep> {
        self.steps.iter()
    }

    /// Total individual craft operations, a proxy for GUI time.
    pub fn craft_ops(&self) -> u32 {
        self.steps
            .iter()
            .filter_map(|s| match s {
                CraftStep::Craft { times, .. } | CraftStep::Smelt { times, .. } => Some(*times),
                _ => None,
            })
            .sum()
    }
}

struct Expand<'a> {
    planner: &'a Planner,
    inv: Inventory,
    plan: CraftPlan,
    depth_limit: usize,
}

/// A recipe lookup and dependency-expanding planner.
#[derive(Debug, Clone)]
pub struct Planner {
    book: Vec<Recipe>,
}

impl Default for Planner {
    fn default() -> Self {
        Self::new(recipe_book())
    }
}

impl Planner {
    pub fn new(book: Vec<Recipe>) -> Self {
        Planner { book }
    }

    pub fn book(&self) -> &[Recipe] {
        &self.book
    }

    pub fn recipe(&self, id: &str) -> Option<&Recipe> {
        self.book.iter().find(|r| r.id == id)
    }

    pub fn recipe_for_output(&self, item: &str) -> Option<&Recipe> {
        self.book.iter().find(|r| r.output.item == item)
    }

    pub fn is_craftable(&self, item: &str) -> bool {
        self.recipe_for_output(item).is_some()
    }

    /// Plan making `want` of `target`, updating `inv`.
    ///
    /// The top-level target is left in the inventory (the caller wants to *own*
    /// it); nested ingredients are consumed by their recipe.
    pub fn plan(&self, inv: &mut Inventory, target: &str, want: u32) -> Option<CraftPlan> {
        let mut ex = Expand {
            planner: self,
            inv: inv.clone(),
            plan: CraftPlan::default(),
            depth_limit: 32,
        };
        ex.require(target, want, 0, true)?;
        *inv = ex.inv;
        Some(ex.plan)
    }

    /// Plan from an empty inventory. Items with no recipe become gather leaves.
    pub fn plan_from_scratch(&self, target: &str, want: u32) -> CraftPlan {
        let mut inv = Inventory::new();
        self.plan(&mut inv, target, want).unwrap_or_default()
    }

    /// Combined plan for a full iron armour set.
    pub fn iron_armor_plan_from_scratch(&self) -> CraftPlan {
        let mut combined = CraftPlan::default();
        let mut gather: BTreeMap<String, u32> = BTreeMap::new();
        let mut inv = Inventory::new();
        for piece in IRON_ARMOR_PIECES {
            if let Some(p) = self.plan(&mut inv, piece, 1) {
                combined.steps.extend(p.steps);
                for (k, v) in p.gather_totals {
                    *gather.entry(k).or_insert(0) += v;
                }
            }
        }
        combined.gather_totals = gather;
        combined
    }

    /// Raw materials for the armour itself only.
    pub fn iron_armor_requirements(&self) -> BTreeMap<String, u32> {
        self.iron_armor_plan_from_scratch().gather_totals
    }

    /// Everything needed to reach full iron armour *from an empty world*,
    /// including the prerequisite toolchain.
    pub fn progression_requirements(&self) -> BTreeMap<String, u32> {
        let mut total: BTreeMap<String, u32> = BTreeMap::new();
        let mut inv = Inventory::new();
        for (item, n) in [
            ("stone_pickaxe", 1u32),
            ("stone_axe", 1),
            ("stone_sword", 1),
            ("furnace", 1),
            ("torch", 8),
        ] {
            if let Some(p) = self.plan(&mut inv, item, n) {
                for (k, v) in p.gather_totals {
                    *total.entry(k).or_insert(0) += v;
                }
            }
        }
        for piece in IRON_ARMOR_PIECES {
            if let Some(p) = self.plan(&mut inv, piece, 1) {
                for (k, v) in p.gather_totals {
                    *total.entry(k).or_insert(0) += v;
                }
            }
        }
        total
    }
}

impl Expand<'_> {
    /// Ensure `need` of `item`. `keep` leaves it in the inventory (top-level
    /// goal) rather than consuming it as an ingredient.
    fn require(&mut self, item: &str, need: u32, depth: usize, keep: bool) -> Option<()> {
        if need == 0 {
            return Some(());
        }
        if depth > self.depth_limit {
            return None;
        }

        let have = self.inv.get(item);
        if have > 0 {
            let used = have.min(need);
            let remaining = need - used;
            if keep {
                if remaining == 0 {
                    return Some(());
                }
            } else {
                self.inv.remove(item, used);
                if remaining == 0 {
                    return Some(());
                }
            }
            return self.acquire(item, remaining, depth, keep);
        }
        self.acquire(item, need, depth, keep)
    }

    fn acquire(&mut self, item: &str, need: u32, depth: usize, keep: bool) -> Option<()> {
        let Some(recipe) = self.planner.recipe_for_output(item) else {
            // Leaf material: must come from the world.
            *self.plan.gather_totals.entry(item.to_string()).or_insert(0) += need;
            self.plan.steps.push(CraftStep::Gather {
                item: item.to_string(),
                count: need,
            });
            return Some(());
        };

        let recipe = recipe.clone();
        let per_craft = recipe.output.count.max(1);
        let times = need.div_ceil(per_craft);

        for ing in &recipe.inputs {
            let required = ing.count() * times;
            match ing {
                Ingredient::Exact(stack) => {
                    self.require(stack.item, required, depth + 1, false)?;
                }
                Ingredient::AnyOf(opts, _) => {
                    let mut remaining = required;
                    for opt in opts {
                        if remaining == 0 {
                            break;
                        }
                        let have = self.inv.get(opt);
                        if have > 0 {
                            let use_n = have.min(remaining);
                            self.inv.remove(opt, use_n);
                            remaining -= use_n;
                        }
                    }
                    if remaining > 0 {
                        let pick = *opts.first()?;
                        self.require(pick, remaining, depth + 1, false)?;
                    }
                }
            }
        }

        if recipe.needs_table {
            self.plan.steps.push(CraftStep::PlaceStation {
                block: "crafting_table".into(),
            });
        } else if recipe.needs_furnace {
            self.plan.steps.push(CraftStep::PlaceStation {
                block: "furnace".into(),
            });
        }

        if recipe.needs_furnace {
            self.plan.steps.push(CraftStep::Smelt {
                recipe: recipe.id,
                times,
            });
            self.require("oak_planks", recipe.fuel_units * times, depth + 1, false)?;
        } else {
            self.plan.steps.push(CraftStep::Craft {
                recipe: recipe.id,
                times,
            });
        }

        self.inv.add(recipe.output.item, times * per_craft);
        if !keep {
            self.inv.remove(recipe.output.item, need);
        }
        Some(())
    }
}

/// Slot-level view of a player inventory, for the body layer.
#[derive(Debug, Clone, Default)]
pub struct SlottedInventory {
    pub slots: BTreeMap<Slot, (ItemId, u32)>,
}

impl SlottedInventory {
    pub fn count(&self, item: &ItemId) -> u32 {
        self.slots
            .values()
            .filter(|(i, _)| i == item)
            .map(|(_, c)| *c)
            .sum()
    }

    pub fn slot_of(&self, item: &ItemId) -> Option<Slot> {
        self.slots
            .iter()
            .find(|(_, (i, _))| i == item)
            .map(|(s, _)| *s)
    }

    pub fn first_slot_with_room(&self, item: &ItemId, max_stack: u32) -> Option<Slot> {
        if let Some((s, _)) = self
            .slots
            .iter()
            .find(|(_, (i, c))| i == item && *c < max_stack)
        {
            return Some(*s);
        }
        (0..36)
            .find(|s| !self.slots.contains_key(&(*s as Slot)))
            .map(|s| s as Slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planner() -> Planner {
        Planner::default()
    }

    #[test]
    fn recipe_ids_are_unique() {
        let mut ids = std::collections::BTreeSet::new();
        for r in planner().book() {
            assert!(ids.insert(r.id), "duplicate recipe id {}", r.id);
        }
    }

    #[test]
    fn progression_recipes_exist() {
        let p = planner();
        for item in [
            "oak_planks",
            "stick",
            "crafting_table",
            "wooden_pickaxe",
            "stone_pickaxe",
            "furnace",
            "torch",
            "chest",
            "iron_ingot",
            "iron_pickaxe",
            "iron_helmet",
            "iron_chestplate",
            "iron_leggings",
            "iron_boots",
        ] {
            assert!(p.is_craftable(item), "missing recipe for {item}");
        }
    }

    #[test]
    fn one_log_makes_four_planks() {
        let p = planner();
        let mut inv = Inventory::from_pairs(&[("oak_log", 1)]);
        let plan = p.plan(&mut inv, "oak_planks", 4).unwrap();
        assert!(plan
            .craft_steps()
            .any(|s| matches!(s, CraftStep::Craft { recipe, .. } if *recipe == "planks_from_log")));
        assert_eq!(inv.get("oak_planks"), 4);
    }

    #[test]
    fn sticks_consume_planks_and_produce_four() {
        let p = planner();
        let mut inv = Inventory::from_pairs(&[("oak_planks", 2)]);
        let _ = p.plan(&mut inv, "stick", 4).unwrap();
        assert_eq!(inv.get("stick"), 4, "{inv:?}");
        assert_eq!(inv.get("oak_planks"), 0);
    }

    #[test]
    fn stone_pickaxe_gathers_logs_and_cobblestone() {
        let plan = planner().plan_from_scratch("stone_pickaxe", 1);
        assert!(!plan.is_empty());
        let g = &plan.gather_totals;
        assert!(g.keys().any(|k| k.ends_with("_log")), "no logs: {g:?}");
        assert!(
            g.get("cobblestone").copied().unwrap_or(0) >= 3,
            "no cobble: {g:?}"
        );
    }

    #[test]
    fn existing_stock_is_used_before_gathering() {
        let p = planner();
        let mut inv = Inventory::from_pairs(&[
            ("oak_planks", 64),
            ("cobblestone", 64),
            ("stick", 64),
            ("crafting_table", 1),
        ]);
        let plan = p.plan(&mut inv, "stone_pickaxe", 1).unwrap();
        assert_eq!(inv.get("stone_pickaxe"), 1);
        assert!(
            !plan.gather_totals.keys().any(|k| k.ends_with("_log")),
            "should not gather logs when stocked: {:?}",
            plan.gather_totals
        );
    }

    #[test]
    fn armour_ingot_costs_are_vanilla() {
        let p = planner();
        let costs: Vec<u32> = [
            "iron_helmet",
            "iron_chestplate",
            "iron_leggings",
            "iron_boots",
        ]
        .iter()
        .map(|n| {
            p.recipe_for_output(n)
                .unwrap()
                .inputs
                .iter()
                .map(|i| i.count())
                .sum()
        })
        .collect();
        assert_eq!(costs, vec![5, 8, 7, 4]);
        assert_eq!(costs.iter().sum::<u32>(), IRON_ARMOR_INGOTS);
    }

    #[test]
    fn armour_only_needs_raw_iron_and_fuel_wood() {
        let req = planner().iron_armor_requirements();
        assert_eq!(
            req.get("raw_iron").copied().unwrap_or(0),
            IRON_ARMOR_INGOTS,
            "{req:?}"
        );
        assert!(
            req.keys().any(|k| k.ends_with("_log")),
            "fuel wood missing: {req:?}"
        );
    }

    #[test]
    fn progression_requirements_include_the_toolchain() {
        let req = planner().progression_requirements();
        assert!(req.get("cobblestone").copied().unwrap_or(0) >= 3, "{req:?}");
        assert!(req.keys().any(|k| k.ends_with("_log")), "{req:?}");
        assert!(
            req.get("raw_iron").copied().unwrap_or(0) >= IRON_ARMOR_INGOTS,
            "{req:?}"
        );
    }

    #[test]
    fn smelting_plans_a_furnace_and_fuel() {
        let p = planner();
        let mut inv = Inventory::from_pairs(&[("raw_iron", 3), ("oak_planks", 8)]);
        let plan = p.plan(&mut inv, "iron_ingot", 3).unwrap();
        assert!(plan
            .craft_steps()
            .any(|s| matches!(s, CraftStep::PlaceStation { block } if block == "furnace")));
        assert!(plan
            .craft_steps()
            .any(|s| matches!(s, CraftStep::Smelt { .. })));
        assert_eq!(inv.get("iron_ingot"), 3, "{inv:?}");
    }

    #[test]
    fn shaped_grids_match_vanilla() {
        let p = planner();
        let pick = p.recipe("stone_pickaxe").unwrap();
        assert_eq!(pick.grid[0], [Some("cobblestone"); 3]);
        assert_eq!(pick.grid[1], [None, Some("stick"), None]);
        assert_eq!(pick.grid[2], [None, Some("stick"), None]);

        let helm = p.recipe("iron_helmet").unwrap();
        assert_eq!(helm.grid[0], [Some("iron_ingot"); 3]);
        assert_eq!(helm.grid[1], [Some("iron_ingot"), None, Some("iron_ingot")]);
        assert_eq!(helm.grid[2], [None, None, None]);

        let chest = p.recipe("iron_chestplate").unwrap();
        assert_eq!(
            chest.grid[0],
            [Some("iron_ingot"), None, Some("iron_ingot")]
        );
        assert_eq!(chest.grid[1], [Some("iron_ingot"); 3]);
        assert_eq!(chest.grid[2], [Some("iron_ingot"); 3]);
    }

    #[test]
    fn grid_placements_match_input_counts() {
        for r in planner().book() {
            if r.shapeless {
                continue;
            }
            let placed = r.placements().len() as u32;
            let counted: u32 = r.inputs.iter().map(|i| i.count()).sum();
            assert_eq!(placed, counted, "recipe {} grid/inputs mismatch", r.id);
        }
    }

    #[test]
    fn table_requirements_are_flagged() {
        let p = planner();
        assert!(!p.recipe("planks_from_log").unwrap().needs_table);
        assert!(!p.recipe("stick_from_planks").unwrap().needs_table);
        assert!(!p.recipe("crafting_table").unwrap().needs_table);
        assert!(p.recipe("stone_pickaxe").unwrap().needs_table);
    }

    #[test]
    fn unknown_items_become_gather_leaves_not_errors() {
        let p = planner();
        assert!(!p.is_craftable("netherite_sword"));
        let plan = p.plan_from_scratch("netherite_sword", 1);
        assert!(plan.gather_totals.contains_key("netherite_sword"));
    }

    #[test]
    fn planning_is_deterministic() {
        let p = planner();
        assert_eq!(
            p.iron_armor_plan_from_scratch(),
            p.iron_armor_plan_from_scratch()
        );
    }

    #[test]
    fn large_requests_terminate() {
        let p = planner();
        let mut inv = Inventory::new();
        let plan = p.plan(&mut inv, "iron_boots", 64).unwrap();
        assert!(plan.craft_ops() >= 64);
    }

    #[test]
    fn inventory_arithmetic() {
        let mut inv = Inventory::new();
        inv.add("cobblestone", 5);
        assert!(inv.has("cobblestone", 5));
        inv.remove("cobblestone", 3);
        assert_eq!(inv.get("cobblestone"), 2);
        inv.remove("cobblestone", 99);
        assert!(!inv.0.contains_key("cobblestone"));
    }
}
