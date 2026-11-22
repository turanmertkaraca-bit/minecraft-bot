//! Stable identifiers for blocks and items.
//!
//! Namespaced names are used rather than numeric ids: numeric ids change between
//! Minecraft versions (and are absent in the registry era), while names are
//! stable, so a version bump becomes a data change instead of a code change.

use std::fmt;

/// Identifier for a block type, e.g. `minecraft:oak_log`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub String);

/// Identifier for an item type, e.g. `minecraft:iron_ingot`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId(pub String);

impl BlockId {
    pub fn new(s: impl Into<String>) -> Self {
        let s = s.into();
        BlockId(if s.contains(':') { s } else { format!("minecraft:{s}") })
    }

    pub fn path(&self) -> &str {
        self.0.split(':').nth(1).unwrap_or(&self.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl ItemId {
    pub fn new(s: impl Into<String>) -> Self {
        let s = s.into();
        ItemId(if s.contains(':') { s } else { format!("minecraft:{s}") })
    }

    pub fn path(&self) -> &str {
        self.0.split(':').nth(1).unwrap_or(&self.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A position in an inventory or container GUI, 0-based.
pub type Slot = u16;

/// Slots 0..9 are the hotbar, 9..36 the main inventory.
pub const PLAYER_SLOTS: usize = 36;
pub const HOTBAR_SLOTS: usize = 9;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_namespaced() {
        assert_eq!(BlockId::new("oak_log").0, "minecraft:oak_log");
        assert_eq!(BlockId::new("minecraft:oak_log").0, "minecraft:oak_log");
        assert_eq!(BlockId::new("oak_log").path(), "oak_log");
        assert_eq!(ItemId::new("iron_ingot").as_str(), "minecraft:iron_ingot");
    }

    #[test]
    fn custom_namespaces_are_preserved() {
        assert_eq!(BlockId::new("mymod:weird").path(), "weird");
    }
}
