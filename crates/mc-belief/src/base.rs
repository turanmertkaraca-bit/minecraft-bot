//! The base: where the agent lives, what it has built, and where it stores
//! things.
//!
//! Persistence of identity is a hard requirement ("it knows its own base
//! wherever it built it"), so the anchor is stored redundantly: a canonical
//! block position *plus* a ledger of placed blocks from which the anchor can be
//! re-derived if coordinates are ever lost.

use std::collections::BTreeMap;

use mc_types::{BlockId, ItemId};

use crate::pos::BlockPos;

/// One room in the base blueprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub name: String,
    /// Corner of the room at floor level.
    pub origin: BlockPos,
    pub width: u32,
    pub depth: u32,
    pub height: u32,
    pub furniture: Vec<FurnitureKind>,
    pub complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FurnitureKind {
    CraftingTable,
    Furnace,
    Chest,
    Bed,
    Torch,
    Door,
    FarmPlot,
}

/// A container the agent knows about and what it believes is inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownContainer {
    pub pos: BlockPos,
    /// Player-placed chests are trusted; found ones are guesses until opened.
    pub player_placed: bool,
    /// Best known contents, refreshed whenever the GUI is opened.
    pub contents: BTreeMap<ItemId, u32>,
    pub last_opened_tick: u64,
}

impl KnownContainer {
    pub fn new(pos: BlockPos, player_placed: bool, tick: u64) -> Self {
        KnownContainer { pos, player_placed, contents: BTreeMap::new(), last_opened_tick: tick }
    }

    pub fn count(&self, item: &ItemId) -> u32 {
        *self.contents.get(item).unwrap_or(&0)
    }

    pub fn distinct_items(&self) -> usize {
        self.contents.values().filter(|v| **v > 0).count()
    }
}

/// The agent's understanding of its home.
#[derive(Debug, Clone, Default)]
pub struct BaseState {
    /// Canonical anchor; `None` until the agent picks a site.
    pub anchor: Option<BlockPos>,
    pub name: String,
    pub rooms: Vec<Room>,
    pub containers: Vec<KnownContainer>,
    /// The agent's own construction ledger, keyed by position.
    pub built: BTreeMap<BlockPos, BlockId>,
    pub claimed_radius: u32,
}

impl BaseState {
    pub fn new() -> Self {
        BaseState::default()
    }

    pub fn found(&mut self, anchor: BlockPos, name: impl Into<String>) {
        self.anchor = Some(anchor);
        self.name = name.into();
        self.claimed_radius = 16;
    }

    pub fn is_founded(&self) -> bool {
        self.anchor.is_some()
    }

    pub fn anchor_or_default(&self) -> BlockPos {
        self.anchor.unwrap_or(BlockPos::new(0, 64, 0))
    }

    /// Is `pos` inside the claimed base area (horizontally)?
    pub fn contains(&self, pos: &BlockPos) -> bool {
        match self.anchor {
            Some(a) => {
                (pos.x - a.x).abs() <= self.claimed_radius as i32
                    && (pos.z - a.z).abs() <= self.claimed_radius as i32
            }
            None => false,
        }
    }

    /// Record a block the agent placed. Used both for "don't mine your own
    /// walls" and for re-deriving the base after a restart.
    pub fn record_built(&mut self, pos: BlockPos, id: BlockId) {
        self.built.insert(pos, id);
    }

    pub fn record_removed(&mut self, pos: &BlockPos) {
        self.built.remove(pos);
    }

    pub fn is_own_block(&self, pos: &BlockPos) -> bool {
        self.built.contains_key(pos)
    }

    pub fn add_room(&mut self, room: Room) {
        self.rooms.push(room);
    }

    pub fn built_count(&self) -> usize {
        self.built.len()
    }

    pub fn completed_rooms(&self) -> usize {
        self.rooms.iter().filter(|r| r.complete).count()
    }

    pub fn add_container(&mut self, c: KnownContainer) {
        match self.containers.iter_mut().find(|e| e.pos == c.pos) {
            Some(existing) => *existing = c,
            None => self.containers.push(c),
        }
    }

    /// Update a container's known contents after opening it.
    pub fn observe_container(
        &mut self,
        pos: &BlockPos,
        contents: BTreeMap<ItemId, u32>,
        tick: u64,
    ) -> bool {
        match self.containers.iter_mut().find(|c| &c.pos == pos) {
            Some(c) => {
                c.contents = contents;
                c.last_opened_tick = tick;
                true
            }
            None => false,
        }
    }

    /// The nearest container holding at least `n` of `item`.
    pub fn find_item(&self, item: &ItemId, n: u32, from: &BlockPos) -> Option<&KnownContainer> {
        self.containers
            .iter()
            .filter(|c| c.count(item) >= n)
            .min_by_key(|c| c.pos.manhattan(from))
    }

    pub fn stored_total(&self, item: &ItemId) -> u32 {
        self.containers.iter().map(|c| c.count(item)).sum()
    }

    /// A player-placed container that still has room (chests hold 27 stacks).
    pub fn container_with_room(&self, max_distinct: usize) -> Option<&KnownContainer> {
        self.containers
            .iter()
            .filter(|c| c.player_placed)
            .filter(|c| c.distinct_items() < max_distinct)
            .min_by_key(|c| c.pos.y)
    }

    /// Re-derive the anchor from built-block density if `anchor` was lost.
    /// The median of everything built is stable even if individual coordinates
    /// were corrupted.
    pub fn rederive_anchor(&mut self) -> Option<BlockPos> {
        if self.built.is_empty() {
            return None;
        }
        let mut xs: Vec<i32> = self.built.keys().map(|p| p.x).collect();
        let mut ys: Vec<i32> = self.built.keys().map(|p| p.y).collect();
        let mut zs: Vec<i32> = self.built.keys().map(|p| p.z).collect();
        xs.sort_unstable();
        ys.sort_unstable();
        zs.sort_unstable();
        let m = xs.len() / 2;
        let anchor = BlockPos::new(xs[m], ys[m], zs[m]);
        self.anchor = Some(anchor);
        Some(anchor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfounded_base_contains_nothing() {
        let mut b = BaseState::new();
        assert!(!b.is_founded());
        assert!(!b.contains(&BlockPos::new(0, 64, 0)));
        assert_eq!(b.rederive_anchor(), None);
    }

    #[test]
    fn founding_claims_an_area() {
        let mut b = BaseState::new();
        b.found(BlockPos::new(100, 64, 100), "base-1");
        assert!(b.is_founded());
        assert!(b.contains(&BlockPos::new(110, 70, 95)));
        assert!(!b.contains(&BlockPos::new(200, 64, 100)));
        assert_eq!(b.name, "base-1");
    }

    #[test]
    fn built_ledger_tracks_own_blocks() {
        let mut b = BaseState::new();
        let p = BlockPos::new(1, 64, 1);
        b.record_built(p, BlockId::new("oak_planks"));
        assert!(b.is_own_block(&p));
        assert_eq!(b.built_count(), 1);
        b.record_removed(&p);
        assert!(!b.is_own_block(&p));
    }

    #[test]
    fn containers_are_found_by_item_and_proximity() {
        let mut b = BaseState::new();
        let item = ItemId::new("iron_ingot");
        b.add_container(KnownContainer::new(BlockPos::new(0, 64, 0), true, 1));
        b.add_container(KnownContainer::new(BlockPos::new(50, 64, 0), true, 1));

        let mut far = BTreeMap::new();
        far.insert(item.clone(), 10);
        b.observe_container(&BlockPos::new(50, 64, 0), far, 5);
        let mut near = BTreeMap::new();
        near.insert(item.clone(), 4);
        b.observe_container(&BlockPos::new(0, 64, 0), near, 5);

        let from = BlockPos::new(2, 64, 0);
        assert_eq!(b.find_item(&item, 3, &from).unwrap().pos, BlockPos::new(0, 64, 0));
        assert_eq!(b.find_item(&item, 8, &from).unwrap().pos, BlockPos::new(50, 64, 0));
    }

    #[test]
    fn stored_totals_sum_across_containers() {
        let mut b = BaseState::new();
        let item = ItemId::new("cobblestone");
        for (i, n) in [(0i32, 10u32), (1, 25)] {
            b.add_container(KnownContainer::new(BlockPos::new(i, 64, 0), true, 1));
            let mut m = BTreeMap::new();
            m.insert(item.clone(), n);
            b.observe_container(&BlockPos::new(i, 64, 0), m, 2);
        }
        assert_eq!(b.stored_total(&item), 35);
    }

    #[test]
    fn observing_unknown_container_fails() {
        let mut b = BaseState::new();
        assert!(!b.observe_container(&BlockPos::new(9, 64, 9), Default::default(), 1));
    }

    #[test]
    fn anchor_can_be_rederived_from_built_blocks() {
        let mut b = BaseState::new();
        for x in 0..5 {
            for z in 0..5 {
                b.record_built(BlockPos::new(100 + x, 64, 200 + z), BlockId::new("stone"));
            }
        }
        b.anchor = None;
        let a = b.rederive_anchor().unwrap();
        assert!((a.x - 102).abs() <= 1, "derived {a}");
        assert!((a.z - 202).abs() <= 1, "derived {a}");
    }

    #[test]
    fn container_with_room_ignores_found_or_full_chests() {
        let mut b = BaseState::new();
        b.add_container(KnownContainer::new(BlockPos::new(0, 64, 0), false, 1));
        let mut full = KnownContainer::new(BlockPos::new(1, 64, 0), true, 1);
        for i in 0..27 {
            full.contents.insert(ItemId::new(format!("item{i}")), 1);
        }
        b.add_container(full);
        assert!(b.container_with_room(27).is_none());
        b.add_container(KnownContainer::new(BlockPos::new(2, 64, 0), true, 1));
        assert_eq!(b.container_with_room(27).unwrap().pos, BlockPos::new(2, 64, 0));
    }

    #[test]
    fn room_completion_tracking() {
        let mut b = BaseState::new();
        b.add_room(Room {
            name: "workshop".into(),
            origin: BlockPos::new(0, 64, 0),
            width: 7,
            depth: 7,
            height: 4,
            furniture: vec![FurnitureKind::CraftingTable, FurnitureKind::Furnace],
            complete: false,
        });
        assert_eq!(b.completed_rooms(), 0);
        b.rooms[0].complete = true;
        assert_eq!(b.completed_rooms(), 1);
    }
}
