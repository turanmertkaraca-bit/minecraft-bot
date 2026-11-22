//! The agent's inventory belief.

use std::collections::BTreeMap;

use mc_types::{ItemId, Slot, HOTBAR_SLOTS};

/// One inventory slot's contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotItem {
    pub item: ItemId,
    pub count: u32,
}

pub const MAX_STACK: u32 = 64;

/// The player's inventory as the agent understands it.
///
/// Slots 0..9 are the hotbar, 9..36 the main inventory, 36..40 the armour slots,
/// 40 the offhand — matching vanilla container indices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub slots: BTreeMap<Slot, SlotItem>,
    /// Currently selected hotbar index (0..8).
    pub selected: u8,
}

pub const ARMOR_SLOTS: std::ops::Range<Slot> = 36..40;
pub const OFFHAND_SLOT: Slot = 40;

impl Inventory {
    pub fn new() -> Self {
        Inventory::default()
    }

    pub fn count(&self, item: &ItemId) -> u32 {
        self.slots.values().filter(|s| &s.item == item).map(|s| s.count).sum()
    }

    pub fn has(&self, item: &ItemId, n: u32) -> bool {
        self.count(item) >= n
    }

    pub fn used_slots(&self) -> usize {
        self.slots.len()
    }

    pub fn free_slots(&self) -> usize {
        (0..=OFFHAND_SLOT).filter(|s| !self.slots.contains_key(s)).count()
    }

    /// Add items, topping up existing stacks then filling empty slots hotbar
    /// first so new items are immediately usable. Returns the remainder that did
    /// not fit (0 means everything was stored).
    pub fn add(&mut self, item: ItemId, mut n: u32) -> u32 {
        let keys: Vec<Slot> = self.slots.keys().copied().collect();
        for slot in keys {
            if n == 0 {
                break;
            }
            if let Some(s) = self.slots.get_mut(&slot) {
                if s.item == item && s.count < MAX_STACK {
                    let put = (MAX_STACK - s.count).min(n);
                    s.count += put;
                    n -= put;
                }
            }
        }
        let mut slot = 0u16;
        while n > 0 && slot <= OFFHAND_SLOT {
            if !self.slots.contains_key(&slot) {
                let put = n.min(MAX_STACK);
                self.slots.insert(slot, SlotItem { item: item.clone(), count: put });
                n -= put;
            }
            slot += 1;
        }
        n
    }

    /// Remove up to `n` of an item; returns how many were actually removed.
    pub fn remove(&mut self, item: &ItemId, n: u32) -> u32 {
        let mut left = n;
        let keys: Vec<Slot> = self.slots.keys().copied().collect();
        for slot in keys {
            if left == 0 {
                break;
            }
            if let Some(s) = self.slots.get_mut(&slot) {
                if &s.item == item {
                    let take = s.count.min(left);
                    s.count -= take;
                    left -= take;
                    if s.count == 0 {
                        self.slots.remove(&slot);
                    }
                }
            }
        }
        n - left
    }

    /// Lowest-numbered slot holding `item`, so the hotbar is preferred.
    pub fn slot_of(&self, item: &ItemId) -> Option<Slot> {
        self.slots
            .iter()
            .filter(|(_, s)| &s.item == item)
            .map(|(slot, _)| *slot)
            .min()
    }

    pub fn in_hotbar(&self, item: &ItemId) -> bool {
        self.slot_of(item)
            .map(|s| s < HOTBAR_SLOTS as Slot)
            .unwrap_or(false)
    }

    pub fn selected_item(&self) -> Option<&SlotItem> {
        self.slots.get(&(self.selected as Slot))
    }

    /// Aggregated item -> count, for logging and decisions.
    pub fn summary(&self) -> BTreeMap<String, u32> {
        let mut m = BTreeMap::new();
        for s in self.slots.values() {
            *m.entry(s.item.0.clone()).or_insert(0) += s.count;
        }
        m
    }

    pub fn total_items(&self) -> u32 {
        self.slots.values().map(|s| s.count).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_tops_up_then_uses_new_slots() {
        let mut inv = Inventory::new();
        let cobble = ItemId::new("cobblestone");
        assert_eq!(inv.add(cobble.clone(), 64), 0);
        assert_eq!(inv.used_slots(), 1);
        assert_eq!(inv.add(cobble.clone(), 10), 0);
        assert_eq!(inv.used_slots(), 2);
        assert_eq!(inv.count(&cobble), 74);
    }

    #[test]
    fn remove_spans_stacks() {
        let mut inv = Inventory::new();
        let item = ItemId::new("dirt");
        inv.add(item.clone(), 100);
        assert_eq!(inv.remove(&item, 70), 70);
        assert_eq!(inv.count(&item), 30);
        assert_eq!(inv.remove(&item, 999), 30);
        assert_eq!(inv.used_slots(), 0);
    }

    #[test]
    fn full_inventory_reports_overflow() {
        let mut inv = Inventory::new();
        for i in 0..41 {
            inv.add(ItemId::new(format!("item{i}")), 64);
        }
        assert_eq!(inv.free_slots(), 0);
        assert_eq!(inv.add(ItemId::new("extra"), 5), 5);
    }

    #[test]
    fn hotbar_preference() {
        let mut inv = Inventory::new();
        for i in 0..9 {
            inv.add(ItemId::new(format!("junk{i}")), 1);
        }
        let pick = ItemId::new("stone_pickaxe");
        inv.add(pick.clone(), 1);
        assert!(!inv.in_hotbar(&pick));
        assert!(inv.slot_of(&pick).unwrap() >= 9);
    }

    #[test]
    fn selected_slot_item() {
        let mut inv = Inventory::new();
        inv.add(ItemId::new("torch"), 10);
        inv.selected = 0;
        assert_eq!(inv.selected_item().unwrap().item, ItemId::new("torch"));
        inv.selected = 5;
        assert!(inv.selected_item().is_none());
    }

    #[test]
    fn summary_aggregates() {
        let mut inv = Inventory::new();
        inv.add(ItemId::new("cobblestone"), 64);
        inv.add(ItemId::new("cobblestone"), 64);
        assert_eq!(inv.summary().get("minecraft:cobblestone"), Some(&128));
    }
}
