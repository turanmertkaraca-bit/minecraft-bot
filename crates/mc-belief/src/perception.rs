//! The perception boundary: the single most important safety and realism
//! construct in the project.
//!
//! # The blindness invariant
//!
//! [`Perception`] is a *belief*, not a view of the world. It can only be updated
//! through the explicit methods below, each corresponding to something a real
//! player could legitimately learn:
//!
//! * [`Perception::see_block`] — a block or empty cell the player's eyes saw
//!   (line-of-sight raycast, no occlusion).
//! * [`Perception::reveal_from_dig`] — neighbours exposed by breaking a block.
//! * [`Perception::remember_placed`] — blocks the player itself placed.
//! * [`Perception::forget_stale`] / [`Perception::cap_size`] — staleness and
//!   memory bounds.
//!
//! There is deliberately **no** bulk-load, chunk-scan or "fill from world"
//! method. `mc-brain` physically cannot ask "where is the nearest diamond",
//! because this type has no way to answer that about unseen space. That is what
//! makes x-ray and tunnelling impossible by construction rather than by
//! discipline.
//!
//! Recording **empty cells** matters as much as recording solids. A player
//! looking across a field knows the field is air, and that knowledge is what
//! makes it legal to walk into it and to answer "does this block have an open
//! face". A version of this type that stored only solid hits left the agent
//! unable to legally mine anything at all.

use std::collections::{BTreeMap, BTreeSet};

use mc_types::{BlockId, Vec3};

use crate::pos::BlockPos;

/// How a piece of knowledge was obtained. Kept for auditing and for deciding
/// how much to trust it as time passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Provenance {
    /// Seen directly by the player's eyes.
    Seen,
    /// Exposed by breaking an adjacent block.
    RevealedByDig,
    /// Placed by the player.
    Placed,
}

/// A remembered block or empty cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownBlock {
    pub id: BlockId,
    pub provenance: Provenance,
    pub last_seen_tick: u64,
}

/// The agent's knowledge of terrain.
#[derive(Debug, Clone, Default)]
pub struct Perception {
    known: BTreeMap<BlockPos, KnownBlock>,
    /// Positions confidently known to be passable.
    open: BTreeSet<BlockPos>,
}

impl Perception {
    pub fn new() -> Self {
        Perception::default()
    }

    pub fn len(&self) -> usize {
        self.known.len()
    }

    pub fn is_empty(&self) -> bool {
        self.known.is_empty()
    }

    pub fn get(&self, pos: &BlockPos) -> Option<&KnownBlock> {
        self.known.get(pos)
    }

    pub fn is_open(&self, pos: &BlockPos) -> bool {
        self.open.contains(pos)
    }

    pub fn is_known(&self, pos: &BlockPos) -> bool {
        self.known.contains_key(pos)
    }

    pub fn open_positions(&self) -> impl Iterator<Item = &BlockPos> {
        self.open.iter()
    }

    pub fn solid_positions(&self) -> impl Iterator<Item = (&BlockPos, &KnownBlock)> {
        self.known.iter().filter(|(p, _)| !self.open.contains(p))
    }

    /// Record something the player legitimately saw: either a block or an
    /// empty cell (when `is_open` is true).
    pub fn see_block(&mut self, pos: BlockPos, id: BlockId, tick: u64, is_open: bool) {
        self.known.insert(
            pos,
            KnownBlock { id, provenance: Provenance::Seen, last_seen_tick: tick },
        );
        self.set_openness(pos, is_open);
    }

    fn set_openness(&mut self, pos: BlockPos, is_open: bool) {
        if is_open {
            self.open.insert(pos);
        } else {
            self.open.remove(&pos);
        }
    }

    /// Breaking `dug` exposes its six face neighbours. Each newly exposed
    /// neighbour becomes known via `neighbour`, which is called only for
    /// positions not already known.
    pub fn reveal_from_dig<F>(&mut self, dug: BlockPos, tick: u64, mut neighbour: F)
    where
        F: FnMut(&BlockPos) -> Option<(BlockId, bool)>,
    {
        // The dug block itself is now empty and known.
        self.see_block(dug, BlockId::new("air"), tick, true);

        for n in dug.neighbours6() {
            if let Some(k) = self.known.get_mut(&n) {
                // Refresh, since we can see it now.
                k.last_seen_tick = tick;
                k.provenance = Provenance::Seen;
                continue;
            }
            if let Some((id, is_open)) = neighbour(&n) {
                self.known.insert(
                    n,
                    KnownBlock { id, provenance: Provenance::RevealedByDig, last_seen_tick: tick },
                );
                self.set_openness(n, is_open);
            }
        }
    }

    /// Record a block the player placed (they obviously know about it).
    pub fn remember_placed(&mut self, pos: BlockPos, id: BlockId, tick: u64) {
        self.known.insert(
            pos,
            KnownBlock { id, provenance: Provenance::Placed, last_seen_tick: tick },
        );
        self.open.remove(&pos);
    }

    /// Record that a block the player placed or mined is now gone.
    pub fn remember_cleared(&mut self, pos: BlockPos, tick: u64) {
        self.known.insert(
            pos,
            KnownBlock {
                id: BlockId::new("air"),
                provenance: Provenance::Seen,
                last_seen_tick: tick,
            },
        );
        self.open.insert(pos);
    }

    /// Drop knowledge that is not "Placed" and older than `max_age_ticks`.
    ///
    /// Only blocks the agent placed are trusted forever; everything else is a
    /// memory that can go stale (a creeper may have blown a hole in it). This is
    /// also the memory-growth bound that makes an unbounded run possible.
    pub fn forget_stale(&mut self, now: u64, max_age_ticks: u64) -> usize {
        let stale: Vec<BlockPos> = self
            .known
            .iter()
            .filter(|(_, k)| {
                k.provenance != Provenance::Placed
                    && now.saturating_sub(k.last_seen_tick) > max_age_ticks
            })
            .map(|(p, _)| *p)
            .collect();
        let n = stale.len();
        for p in stale {
            self.known.remove(&p);
            self.open.remove(&p);
        }
        n
    }

    /// Cap total remembered blocks by evicting the oldest non-placed entries,
    /// keeping the process's memory flat over an unbounded run.
    pub fn cap_size(&mut self, max_entries: usize) -> usize {
        if self.known.len() <= max_entries {
            return 0;
        }
        let mut evictable: Vec<(u64, BlockPos)> = self
            .known
            .iter()
            .filter(|(_, k)| k.provenance != Provenance::Placed)
            .map(|(p, k)| (k.last_seen_tick, *p))
            .collect();
        evictable.sort_unstable();
        let excess = self.known.len() - max_entries;
        let mut removed = 0;
        for (_, p) in evictable.into_iter().take(excess) {
            self.known.remove(&p);
            self.open.remove(&p);
            removed += 1;
        }
        removed
    }

    /// The edge of known space: open cells with at least one unknown neighbour.
    /// This is where a player would go to discover more of the world.
    pub fn frontier(&self) -> Vec<BlockPos> {
        self.open
            .iter()
            .filter(|p| p.neighbours6().iter().any(|n| !self.known.contains_key(n)))
            .copied()
            .collect()
    }

    /// Positions of blocks with the given id that the agent actually knows.
    pub fn find_known(&self, id: &BlockId) -> Vec<BlockPos> {
        self.known
            .iter()
            .filter(|(_, k)| &k.id == id)
            .map(|(p, _)| *p)
            .collect()
    }
}

/// The player's own state, as it can observe it.
#[derive(Debug, Clone, PartialEq)]
pub struct SelfState {
    pub pos: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub health: f32,
    pub food: f32,
    /// Block position of the feet.
    pub feet: BlockPos,
}

impl SelfState {
    /// Vanilla player eye height above the feet.
    pub const EYE_HEIGHT: f64 = 1.62;

    pub fn eye_pos(&self) -> Vec3 {
        Vec3::new(self.pos.x, self.pos.y + Self::EYE_HEIGHT, self.pos.z)
    }
}

impl Default for SelfState {
    fn default() -> Self {
        SelfState {
            pos: Vec3::new(0.0, 64.0, 0.0),
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: true,
            health: 20.0,
            food: 20.0,
            feet: BlockPos::new(0, 64, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn see(p: &mut Perception, pos: BlockPos, id: &str, t: u64, open: bool) {
        p.see_block(pos, BlockId::new(id), t, open);
    }

    #[test]
    fn fresh_perception_knows_nothing() {
        let p = Perception::new();
        assert!(p.is_empty());
        assert!(!p.is_known(&BlockPos::new(0, 64, 0)));
        assert!(p.find_known(&BlockId::new("diamond_ore")).is_empty());
    }

    #[test]
    fn seeing_records_block_and_openness() {
        let mut p = Perception::new();
        let a = BlockPos::new(1, 64, 1);
        see(&mut p, a, "stone", 10, false);
        assert!(p.is_known(&a) && !p.is_open(&a));
        let b = BlockPos::new(2, 64, 1);
        see(&mut p, b, "air", 10, true);
        assert!(p.is_open(&b));
    }

    #[test]
    fn digging_reveals_exactly_six_faces() {
        let mut p = Perception::new();
        let dug = BlockPos::new(0, 64, 0);
        let mut asked = Vec::new();
        p.reveal_from_dig(dug, 5, |n| {
            asked.push(*n);
            Some((BlockId::new("stone"), false))
        });
        assert_eq!(asked.len(), 6);
        assert!(p.is_open(&dug));
        for n in dug.neighbours6() {
            assert!(p.is_known(&n));
        }
    }

    #[test]
    fn dig_reveal_skips_already_known_neighbours() {
        let mut p = Perception::new();
        let dug = BlockPos::new(5, 64, 5);
        let pre = dug.offset(1, 0, 0);
        see(&mut p, pre, "dirt", 1, false);
        let mut asked = Vec::new();
        p.reveal_from_dig(dug, 2, |n| {
            asked.push(*n);
            Some((BlockId::new("stone"), false))
        });
        assert!(!asked.contains(&pre));
        assert_eq!(asked.len(), 5);
    }

    #[test]
    fn blindness_invariant_unseen_ore_depends_on_no_global_lookup() {
        let mut p = Perception::new();
        let hidden = BlockPos::new(1000, -50, 1000);
        for x in 0..40 {
            for z in 0..40 {
                see(&mut p, BlockPos::new(x, 64, z), "stone", 1, false);
            }
        }
        // No API exists to learn this; it can only become known explicitly.
        assert!(!p.is_known(&hidden));
        assert!(p.find_known(&BlockId::new("diamond_ore")).is_empty());
        p.see_block(hidden, BlockId::new("diamond_ore"), 2, false);
        assert_eq!(p.find_known(&BlockId::new("diamond_ore")).len(), 1);
    }

    #[test]
    fn placed_blocks_survive_forgetting() {
        let mut p = Perception::new();
        let placed = BlockPos::new(0, 64, 0);
        let seen = BlockPos::new(1, 64, 0);
        p.remember_placed(placed, BlockId::new("oak_planks"), 0);
        see(&mut p, seen, "stone", 0, false);
        assert_eq!(p.forget_stale(10_000, 100), 1);
        assert!(p.is_known(&placed));
        assert!(!p.is_known(&seen));
    }

    #[test]
    fn forgetting_respects_the_age_threshold() {
        let mut p = Perception::new();
        let a = BlockPos::new(0, 64, 0);
        see(&mut p, a, "stone", 100, false);
        assert_eq!(p.forget_stale(150, 100), 0);
        assert_eq!(p.forget_stale(201, 100), 1);
    }

    #[test]
    fn memory_cap_evicts_oldest_first_and_keeps_placed() {
        let mut p = Perception::new();
        let anchor = BlockPos::new(-100, 64, -100);
        p.remember_placed(anchor, BlockId::new("oak_planks"), 0);
        for i in 0..100 {
            see(&mut p, BlockPos::new(i, 64, 0), "stone", i as u64, false);
        }
        assert!(p.cap_size(50) > 0);
        assert!(p.len() <= 50);
        assert!(p.is_known(&anchor));
        assert!(!p.is_known(&BlockPos::new(0, 64, 0)));
        assert!(p.is_known(&BlockPos::new(99, 64, 0)));
    }

    #[test]
    fn frontier_is_the_edge_of_known_space() {
        let mut p = Perception::new();
        let c = BlockPos::new(0, 64, 0);
        see(&mut p, c, "air", 1, true);
        assert_eq!(p.frontier(), vec![c]);
        for n in c.neighbours6() {
            see(&mut p, n, "stone", 2, false);
        }
        assert!(p.frontier().is_empty());
    }

    #[test]
    fn clearing_a_placed_block_makes_it_open() {
        let mut p = Perception::new();
        let pos = BlockPos::new(3, 64, 3);
        p.remember_placed(pos, BlockId::new("dirt"), 1);
        assert!(!p.is_open(&pos));
        p.remember_cleared(pos, 2);
        assert!(p.is_open(&pos));
    }

    #[test]
    fn eye_height_is_1_62() {
        let s = SelfState::default();
        assert!((s.eye_pos().y - s.pos.y - 1.62).abs() < 1e-9);
    }
}
