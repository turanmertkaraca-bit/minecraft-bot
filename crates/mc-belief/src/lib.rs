//! `Belief` — the complete, closed view of the world that the brain may see.
//!
//! The brain's entry point is `fn decide(&mut self, b: &Belief) -> Decision`. It
//! cannot reach the client, the network or the real world, because those types
//! are not in its dependency graph. Every field here was produced by legitimate
//! observation (see `mc-perception`), so an accidentally-omniscient planner is a
//! compile error rather than a code-review miss.

pub mod base;
pub mod entities;
pub mod inventory;
pub mod perception;
pub mod pos;

use std::collections::BTreeMap;

use mc_types::ItemId;

pub use base::{BaseState, FurnitureKind, KnownContainer, Room};
pub use entities::{EntityKind, EntityMemory, SeenEntity, StaleEntity};
pub use inventory::Inventory;
pub use perception::{KnownBlock, Perception, Provenance, SelfState};
pub use pos::BlockPos;

/// Everything the agent currently believes about the world and itself.
#[derive(Debug, Clone, Default)]
pub struct Belief {
    /// Monotonic tick counter, in game ticks.
    pub tick: u64,
    /// Server tick rate, so timings can be converted to wall-clock ms.
    pub tick_rate: u32,
    pub me: SelfState,
    pub inventory: Inventory,
    pub world: Perception,
    pub entities: EntityMemory,
    pub base: BaseState,
    /// Current goal chain, for telemetry and persistence.
    pub goals: Vec<String>,
    /// Free-form notes (e.g. time of day) supplied by the adapter.
    pub notes: BTreeMap<String, String>,
}

impl Belief {
    pub fn new(tick_rate: u32) -> Self {
        Belief { tick_rate, ..Default::default() }
    }

    pub fn block_at(&self, pos: &BlockPos) -> Option<&mc_types::BlockId> {
        self.world.get(pos).map(|k| &k.id)
    }

    pub fn is_free(&self, pos: &BlockPos) -> bool {
        self.world.is_open(pos)
    }

    pub fn is_healthy(&self) -> bool {
        self.me.health > 16.0
    }

    pub fn is_hungry(&self) -> bool {
        self.me.food < 18.0
    }

    pub fn in_danger(&self) -> bool {
        self.me.health < 12.0 || self.entities.nearest_hostile().is_some()
    }

    pub fn has(&self, item: &str, n: u32) -> bool {
        self.inventory.count(&ItemId::new(item)) >= n
    }

    /// A deterministic digest of the belief. Two runs that produce the same
    /// digest made the same decisions from the same information; used by the
    /// blindness-invariant test.
    pub fn digest(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut h = DefaultHasher::new();
        self.tick.hash(&mut h);
        self.me.feet.hash(&mut h);
        self.me.yaw.to_bits().hash(&mut h);
        self.me.pitch.to_bits().hash(&mut h);
        self.me.health.to_bits().hash(&mut h);
        self.me.food.to_bits().hash(&mut h);
        self.world.len().hash(&mut h);
        for (pos, k) in self.world.solid_positions() {
            pos.hash(&mut h);
            k.id.0.hash(&mut h);
        }
        let summary: Vec<(String, u32)> = self.inventory.summary().into_iter().collect();
        summary.hash(&mut h);
        self.base.anchor.hash(&mut h);
        self.base.built_count().hash(&mut h);
        self.goals.hash(&mut h);
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_belief_is_sane() {
        let b = Belief::new(20);
        assert!(!b.in_danger());
        assert!(b.is_healthy());
        assert!(!b.base.is_founded());
        assert!(b.block_at(&BlockPos::new(0, 0, 0)).is_none());
    }

    #[test]
    fn danger_detection() {
        let mut b = Belief::new(20);
        assert!(!b.in_danger());
        b.me.health = 8.0;
        assert!(b.in_danger());
    }

    #[test]
    fn nearby_hostile_is_danger() {
        let mut b = Belief::new(20);
        b.entities.visible.push(SeenEntity {
            id: 1,
            kind: EntityKind::Zombie,
            pos: mc_types::Vec3::new(2.0, 64.0, 0.0),
            distance: 2.0,
            reachable: true,
        });
        assert!(b.in_danger());
    }

    #[test]
    fn hunger_threshold() {
        let mut b = Belief::new(20);
        b.me.food = 17.0;
        assert!(b.is_hungry());
        b.me.food = 20.0;
        assert!(!b.is_hungry());
    }

    #[test]
    fn digest_is_deterministic_and_sensitive() {
        let a = Belief::new(20);
        let mut b = Belief::new(20);
        assert_eq!(a.digest(), b.digest());

        b.me.feet = BlockPos::new(1, 64, 0);
        assert_ne!(a.digest(), b.digest());

        let mut c = Belief::new(20);
        c.inventory.add(ItemId::new("dirt"), 1);
        assert_ne!(a.digest(), c.digest());
    }
}
