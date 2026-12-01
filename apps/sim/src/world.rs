//! A deterministic voxel world for the headless simulator.
//!
//! This is one of only two implementations of [`WorldView`] (the other being the
//! live Azalea adapter), which is the point: the agent cannot tell the difference
//! between them, so simulator results mean something about real play.
//!
//! The world is a `BTreeMap`, not a flat array, so it is sparse and deterministic:
//! iteration order is sorted, which keeps the twin-world blindness test meaningful.

use std::collections::BTreeMap;

use mc_belief::BlockPos;
use mc_belief::EntityKind;
use mc_perception::WorldView;
use mc_types::{BlockId, Vec3};

/// A finite voxel world.
#[derive(Debug, Clone, Default)]
pub struct World {
    blocks: BTreeMap<BlockPos, BlockId>,
    /// Entities in the world, by id.
    pub entities: Vec<(u32, EntityKind, Vec3)>,
    /// The world's seed, for reporting.
    pub seed: u64,
    /// Horizontal bounds. Outside these there is nothing, and the simulator must
    /// say so rather than reporting infinite air — an agent that walks off the edge
    /// falls forever and never reports stuck.
    pub bounds: Option<(i32, i32)>,
}

impl World {
    pub fn new(seed: u64) -> Self {
        World {
            blocks: BTreeMap::new(),
            entities: Vec::new(),
            seed,
            bounds: None,
        }
    }

    pub fn with_bounds(mut self, min: i32, max: i32) -> Self {
        self.bounds = Some((min, max));
        self
    }

    /// Is this position inside the loaded world? Unbounded worlds say yes.
    pub fn in_bounds(&self, pos: &BlockPos) -> bool {
        match self.bounds {
            Some((min, max)) => (min..max).contains(&pos.x) && (min..max).contains(&pos.z),
            None => true,
        }
    }

    /// Clamp a position to the walkable interior of the world.
    pub fn clamp(&self, pos: &BlockPos) -> BlockPos {
        match self.bounds {
            Some((min, max)) => BlockPos::new(
                pos.x.clamp(min + 1, max - 2),
                pos.y,
                pos.z.clamp(min + 1, max - 2),
            ),
            None => *pos,
        }
    }

    pub fn set(&mut self, pos: BlockPos, id: &str) {
        self.blocks.insert(pos, BlockId::new(id));
    }

    pub fn remove(&mut self, pos: &BlockPos) -> Option<BlockId> {
        self.blocks.remove(pos)
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Count blocks with a given id.
    /// Every block, for the replay recorder. Sorted by position, so a replay is
    /// byte-identical for a given world.
    pub fn blocks(&self) -> impl Iterator<Item = (&BlockPos, &BlockId)> {
        self.blocks.iter()
    }

    pub fn count(&self, id: &str) -> usize {
        let id = BlockId::new(id);
        self.blocks.values().filter(|b| **b == id).count()
    }

    /// Positions of blocks with a given id.
    pub fn positions_of(&self, id: &str) -> Vec<BlockPos> {
        let id = BlockId::new(id);
        self.blocks
            .iter()
            .filter(|(_, b)| **b == id)
            .map(|(p, _)| *p)
            .collect()
    }

    /// Is there solid ground at `pos` that a player could stand on?
    pub fn is_standable(&self, pos: &BlockPos) -> bool {
        if !self.in_bounds(pos) {
            return false;
        }
        let here = self
            .block(pos)
            .map(|b| !mc_perception::los::is_air_like(&b))
            .unwrap_or(false);
        let head = self
            .block(&pos.above())
            .map(|b| !mc_perception::los::is_air_like(&b))
            .unwrap_or(false);
        let below = self
            .block(&pos.below())
            .map(|b| mc_knowledge::block_props(&b).solid)
            .unwrap_or(false);
        !here && !head && below
    }

    /// The y of the topmost solid block at a column, if any.
    pub fn surface_y(&self, x: i32, z: i32) -> Option<i32> {
        self.blocks
            .iter()
            .filter(|(p, b)| p.x == x && p.z == z && mc_knowledge::block_props(b).solid)
            .map(|(p, _)| p.y)
            .max()
    }

    /// A superflat world: `size` x `size` of ground at `ground_y`, with `trees`
    /// oak trees scattered deterministically.
    pub fn superflat(size: i32, ground_y: i32, trees: u32) -> Self {
        let mut w = World::new(0xF1A7).with_bounds(0, size);
        // Stone beneath, dirt, grass on top.
        for x in 0..size {
            for z in 0..size {
                // Bedrock seals the floor: without it the agent digs a staircase
                // straight out of the bottom of the world and falls forever.
                w.set(BlockPos::new(x, 0, z), "bedrock");
                for y in 1..ground_y {
                    let id = if y == ground_y - 1 {
                        "grass_block"
                    } else if y >= ground_y - 4 {
                        "dirt"
                    } else {
                        "stone"
                    };
                    w.set(BlockPos::new(x, y, z), id);
                }
            }
        }
        // Trees on a jittered grid, never adjacent, always inside the world.
        let mut placed = 0;
        let mut n = 0u32;
        while placed < trees && n < 4000 {
            n += 1;
            let x = 3 + (hash(n, 1) % (size as u32 - 6)) as i32;
            let z = 3 + (hash(n, 2) % (size as u32 - 6)) as i32;
            let base = BlockPos::new(x, ground_y, z);
            // Skip if too close to another tree trunk.
            let crowded = (0..placed).count() > 0
                && w.positions_of("oak_log")
                    .iter()
                    .any(|p| (p.x - x).abs() <= 2 && (p.z - z).abs() <= 2);
            if crowded {
                continue;
            }
            w.plant_tree(&base);
            placed += 1;
        }
        w
    }

    /// A world with ore buried below the surface, for the mining phase.
    pub fn mining_world(size: i32, ground_y: i32, ore_veins: u32) -> Self {
        let mut w = World::superflat(size, ground_y, 24);
        let mut n = 0u32;
        let mut placed = 0;
        while placed < ore_veins && n < 4000 {
            n += 1;
            let x = 2 + (hash(n, 11) % (size as u32 - 4)) as i32;
            let z = 2 + (hash(n, 12) % (size as u32 - 4)) as i32;
            // Iron lives in the *stone* layer: above bedrock, below the dirt cap.
            // superflat puts dirt at ground-4..ground-1, so stone is below ground-4.
            let lo = 2;
            let hi = (ground_y - 4).max(lo + 1);
            let y = lo + (hash(n, 13) % (hi - lo) as u32) as i32;
            for (dx, dy, dz) in [(0, 0, 0), (1, 0, 0), (0, 0, 1), (1, 0, 1)] {
                let p = BlockPos::new(x + dx, y + dy, z + dz);
                // Ore replaces *stone*, never dirt or air: iron spawns in the stone
                // layer, and putting it in dirt made a shallow test world with ore
                // above the stone the agent was mining.
                if w.block(&p).map(|b| b.path() == "stone").unwrap_or(false) {
                    w.set(p, "iron_ore");
                }
            }
            placed += 1;
        }
        w
    }

    /// A world generous with iron, for proving the full armour chain without waiting
    /// for a sparse-ore search to stumble on enough.
    pub fn rich_world(size: i32, ground_y: i32) -> Self {
        let mut w = World::superflat(size, ground_y, 8);
        // Dense veins through the whole stone layer.
        let lo = 2;
        let hi = (ground_y - 4).max(lo + 1);
        for x in 1..size - 1 {
            for z in 1..size - 1 {
                for y in lo..hi {
                    // Deterministic scatter: ~12% of stone cells become ore.
                    if hash((x as u32) << 16 ^ (z as u32) << 8 ^ y as u32, 99) % 100 < 12 {
                        let p = BlockPos::new(x, y, z);
                        if w.block(&p).map(|b| b.path() == "stone").unwrap_or(false) {
                            w.set(p, "iron_ore");
                        }
                    }
                }
            }
        }
        w
    }

    /// Plant a small oak: trunk 4–5 high, a rough leaf blob on top.
    pub fn plant_tree(&mut self, base: &BlockPos) {
        let height = 4 + (hash(base.x as u32 ^ (base.z as u32) << 8, 7) % 2) as i32;
        // `base` is the first air cell above ground, so the trunk starts here and
        // its lowest log has the ground directly beneath it.
        for dy in 0..height {
            self.set(base.offset(0, dy, 0), "oak_log");
        }
        let top = base.offset(0, height, 0);
        for dy in -1i32..=1 {
            let r: i32 = if dy == 1 { 1 } else { 2 };
            for dx in -r..=r {
                for dz in -r..=r {
                    if dx == 0 && dz == 0 && dy <= 0 {
                        continue;
                    }
                    if dx.abs() == r && dz.abs() == r {
                        continue; // trim the corners
                    }
                    let p = top.offset(dx, dy, dz);
                    if self
                        .block(&p)
                        .map(|b| mc_perception::los::is_air_like(&b))
                        .unwrap_or(true)
                    {
                        self.set(p, "oak_leaves");
                    }
                }
            }
        }
    }
}

/// A tiny deterministic hash, for scattering features without an RNG dependency.
fn hash(n: u32, salt: u32) -> u32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2545_F491);
    x ^= x >> 13;
    x
}

impl WorldView for World {
    fn block(&self, pos: &BlockPos) -> Option<BlockId> {
        // Outside the world is an **unloaded chunk**, not air. That distinction is
        // load-bearing: `None` stops a ray dead, so the agent cannot see into the
        // void, cannot learn it as open, and cannot path off the edge of the map.
        // Answering `air` there made the agent walk off the world and fall forever.
        if !self.in_bounds(pos) {
            return None;
        }
        // Unset cells *inside* the world are air.
        Some(
            self.blocks
                .get(pos)
                .cloned()
                .unwrap_or_else(|| BlockId::new("air")),
        )
    }

    fn entities_near(&self, center: Vec3, radius: f64) -> Vec<(u32, EntityKind, Vec3)> {
        self.entities
            .iter()
            .filter(|(_, _, p)| p.distance_to(center) <= radius)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_cells_are_air() {
        let w = World::new(1);
        assert_eq!(w.block(&BlockPos::new(0, 0, 0)).unwrap().path(), "air");
    }

    #[test]
    fn superflat_has_a_floor_and_a_surface() {
        let w = World::superflat(16, 8, 0);
        assert_eq!(w.surface_y(5, 5), Some(7));
        assert_eq!(w.count("grass_block"), 16 * 16);
        assert!(w.is_standable(&BlockPos::new(5, 8, 5)));
        assert!(
            !w.is_standable(&BlockPos::new(5, 7, 5)),
            "inside the ground"
        );
    }

    #[test]
    fn superflat_is_deterministic() {
        let a = World::superflat(16, 8, 6);
        let b = World::superflat(16, 8, 6);
        assert_eq!(a.len(), b.len());
        assert_eq!(a.positions_of("oak_log"), b.positions_of("oak_log"));
    }

    #[test]
    fn trees_have_logs_and_leaves() {
        let w = World::superflat(24, 8, 5);
        assert!(w.count("oak_log") > 0);
        assert!(w.count("oak_leaves") > 0);
        // No trunk floats: every log has another log below it or ground.
        for p in w.positions_of("oak_log") {
            let below = w.block(&p.below()).unwrap().path().to_string();
            assert!(
                below == "oak_log" || below == "grass_block" || below == "dirt",
                "{below}"
            );
        }
    }

    #[test]
    fn trees_do_not_overlap() {
        let w = World::superflat(24, 8, 8);
        let logs = w.positions_of("oak_log");
        // Group by column: each column should hold exactly one trunk.
        let mut columns: std::collections::BTreeSet<(i32, i32)> = Default::default();
        for p in &logs {
            columns.insert((p.x, p.z));
        }
        for c in &columns {
            let neighbours = columns
                .iter()
                .filter(|o| o != &c && (o.0 - c.0).abs() <= 1 && (o.1 - c.1).abs() <= 1)
                .count();
            assert_eq!(neighbours, 0, "trees at {c:?} overlap");
        }
    }

    #[test]
    fn mining_world_buries_iron_below_the_surface() {
        let w = World::mining_world(24, 8, 6);
        let ore = w.positions_of("iron_ore");
        assert!(!ore.is_empty());
        for p in &ore {
            assert!(p.y < 8, "ore at {p} is not buried");
        }
    }

    #[test]
    fn entities_are_filtered_by_radius() {
        let mut w = World::new(1);
        w.entities
            .push((1, EntityKind::Zombie, Vec3::new(0.0, 0.0, 0.0)));
        w.entities
            .push((2, EntityKind::Zombie, Vec3::new(20.0, 0.0, 0.0)));
        let near = w.entities_near(Vec3::ZERO, 5.0);
        assert_eq!(near.len(), 1);
        assert_eq!(near[0].0, 1);
    }

    #[test]
    fn world_is_a_believable_view() {
        // The simulator must be able to reject illegal actions, which means its
        // blocks must report solidity correctly.
        let w = World::superflat(8, 8, 0);
        assert!(w.is_solid(&BlockPos::new(3, 7, 3)));
        assert!(!w.is_solid(&BlockPos::new(3, 8, 3)));
    }
}
