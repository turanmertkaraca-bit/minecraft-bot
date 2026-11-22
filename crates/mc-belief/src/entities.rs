//! Entities the agent is aware of.
//!
//! Same blindness rule as blocks: an entity exists here only because the agent
//! saw it, and it becomes a decaying memory when it leaves sight. There is no
//! global entity list.

use mc_types::Vec3;

use crate::pos::BlockPos;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Player,
    Zombie,
    Skeleton,
    Spider,
    Creeper,
    Enderman,
    Witch,
    Slime,
    Cow,
    Pig,
    Sheep,
    Chicken,
    Item,
    Other,
}

impl EntityKind {
    pub fn is_hostile(&self) -> bool {
        matches!(
            self,
            EntityKind::Zombie
                | EntityKind::Skeleton
                | EntityKind::Spider
                | EntityKind::Creeper
                | EntityKind::Enderman
                | EntityKind::Witch
                | EntityKind::Slime
        )
    }

    pub fn is_explosive(&self) -> bool {
        matches!(self, EntityKind::Creeper)
    }

    /// Ranged attacker: needs cover or a different approach.
    pub fn is_ranged(&self) -> bool {
        matches!(self, EntityKind::Skeleton | EntityKind::Witch)
    }
}

/// An entity currently in line of sight.
#[derive(Debug, Clone, PartialEq)]
pub struct SeenEntity {
    pub id: u32,
    pub kind: EntityKind,
    pub pos: Vec3,
    /// Distance from the player's eyes.
    pub distance: f64,
    /// Whether the agent has an unobstructed melee line to it.
    pub reachable: bool,
}

/// An entity that left line of sight but is remembered.
#[derive(Debug, Clone, PartialEq)]
pub struct StaleEntity {
    pub id: u32,
    pub kind: EntityKind,
    pub last_pos: Vec3,
    pub last_seen_tick: u64,
    /// How far it could have travelled since it was last seen.
    pub uncertainty: f64,
}

/// All entity knowledge for one tick.
#[derive(Debug, Clone, Default)]
pub struct EntityMemory {
    pub visible: Vec<SeenEntity>,
    pub remembered: Vec<StaleEntity>,
}

impl EntityMemory {
    pub fn new() -> Self {
        EntityMemory::default()
    }

    pub fn nearest_hostile(&self) -> Option<&SeenEntity> {
        self.visible
            .iter()
            .filter(|e| e.kind.is_hostile())
            .min_by(|a, b| {
                a.distance
                    .partial_cmp(&b.distance)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    pub fn nearest_creeper(&self) -> Option<&SeenEntity> {
        self.visible
            .iter()
            .filter(|e| e.kind.is_explosive())
            .min_by(|a, b| {
                a.distance
                    .partial_cmp(&b.distance)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    pub fn count_hostiles(&self) -> usize {
        self.visible.iter().filter(|e| e.kind.is_hostile()).count()
    }

    /// Record that an entity left sight.
    pub fn remember(&mut self, seen: &SeenEntity, tick: u64) {
        self.remembered.retain(|r| r.id != seen.id);
        self.remembered.push(StaleEntity {
            id: seen.id,
            kind: seen.kind,
            last_pos: seen.pos,
            last_seen_tick: tick,
            uncertainty: 0.0,
        });
    }

    /// Age remembered entities and drop them past `max_age_ticks`.
    pub fn decay(&mut self, now: u64, max_age_ticks: u64, tick_rate: u32) {
        let seconds_per_tick = 1.0 / tick_rate as f64;
        for r in &mut self.remembered {
            let age_ticks = now.saturating_sub(r.last_seen_tick);
            // ~4.3 blocks/s is the max plausible hostile walking speed.
            r.uncertainty = age_ticks as f64 * seconds_per_tick * 4.3;
        }
        self.remembered
            .retain(|r| now.saturating_sub(r.last_seen_tick) <= max_age_ticks);
    }

    /// Where a remembered hostile could be. Used to avoid walking blindly into
    /// something we lost track of.
    pub fn threat_zones(&self) -> Vec<(BlockPos, f64)> {
        self.remembered
            .iter()
            .filter(|r| r.kind.is_hostile())
            .map(|r| (BlockPos::from_vec(r.last_pos), r.uncertainty))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: u32, kind: EntityKind, x: f64, z: f64) -> SeenEntity {
        SeenEntity {
            id,
            kind,
            pos: Vec3::new(x, 64.0, z),
            distance: (x * x + z * z).sqrt(),
            reachable: true,
        }
    }

    #[test]
    fn hostility_classification() {
        assert!(EntityKind::Zombie.is_hostile());
        assert!(EntityKind::Creeper.is_explosive());
        assert!(EntityKind::Skeleton.is_ranged());
        assert!(!EntityKind::Cow.is_hostile());
    }

    #[test]
    fn nearest_hostile_ignores_closer_passives() {
        let mut m = EntityMemory::new();
        m.visible.push(mk(1, EntityKind::Zombie, 10.0, 0.0));
        m.visible.push(mk(2, EntityKind::Zombie, 3.0, 0.0));
        m.visible.push(mk(3, EntityKind::Cow, 1.0, 0.0));
        assert_eq!(m.nearest_hostile().unwrap().id, 2);
    }

    #[test]
    fn no_hostiles_is_none() {
        let mut m = EntityMemory::new();
        m.visible.push(mk(1, EntityKind::Cow, 1.0, 0.0));
        assert!(m.nearest_hostile().is_none());
        assert_eq!(m.count_hostiles(), 0);
    }

    #[test]
    fn creeper_is_found_separately() {
        let mut m = EntityMemory::new();
        m.visible.push(mk(1, EntityKind::Zombie, 2.0, 0.0));
        m.visible.push(mk(2, EntityKind::Creeper, 6.0, 0.0));
        assert_eq!(m.nearest_creeper().unwrap().id, 2);
    }

    #[test]
    fn vanishing_entity_becomes_a_growing_memory() {
        let mut m = EntityMemory::new();
        m.remember(&mk(7, EntityKind::Zombie, 5.0, 0.0), 100);
        m.decay(120, 1000, 20); // one second later
        assert!((m.remembered[0].uncertainty - 4.3).abs() < 1e-6);
        m.decay(140, 1000, 20);
        assert!((m.remembered[0].uncertainty - 8.6).abs() < 1e-6);
    }

    #[test]
    fn old_memories_are_dropped() {
        let mut m = EntityMemory::new();
        m.remember(&mk(1, EntityKind::Zombie, 1.0, 0.0), 0);
        m.decay(5000, 100, 20);
        assert!(m.remembered.is_empty());
    }

    #[test]
    fn re_seen_entity_updates_rather_than_duplicates() {
        let mut m = EntityMemory::new();
        m.remember(&mk(1, EntityKind::Zombie, 1.0, 0.0), 0);
        m.remember(&mk(1, EntityKind::Zombie, 2.0, 0.0), 5);
        assert_eq!(m.remembered.len(), 1);
        assert_eq!(m.remembered[0].last_pos.x, 2.0);
    }

    #[test]
    fn threat_zones_only_include_hostiles() {
        let mut m = EntityMemory::new();
        m.remember(&mk(1, EntityKind::Cow, 1.0, 0.0), 0);
        m.remember(&mk(2, EntityKind::Zombie, 5.0, 0.0), 0);
        let z = m.threat_zones();
        assert_eq!(z.len(), 1);
        assert_eq!(z[0].0, BlockPos::new(5, 64, 0));
    }
}
