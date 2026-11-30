//! Block, tool and tier properties.
//!
//! Values are transcribed from vanilla 26.1. This is deliberately a *small
//! curated* registry — only the blocks the agent reasons about — rather than a
//! 1:1 dump that would rot on every version bump. Everything is derived from
//! namespaced ids so a version change is a data edit.

use mc_types::{BlockId, ItemId};

/// Tool material tiers, ordered so `>=` works for harvest gating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Tier {
    #[default]
    Hand = 0,
    Wood = 1,
    Stone = 2,
    Iron = 3,
    Diamond = 4,
    Netherite = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolKind {
    #[default]
    None,
    Pickaxe,
    Axe,
    Shovel,
    Hoe,
    Shears,
    Sword,
}

/// Properties of a held tool that affect mining.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolProps {
    pub kind: ToolKind,
    pub tier: Tier,
    /// Vanilla `destroySpeed`: hand 1, wood 2, stone 4, iron 6, diamond 8.
    pub speed: f32,
}

/// Properties of a block that affect mining and placement.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockProps {
    pub id: BlockId,
    /// Vanilla `destroyTime`. Negative means unbreakable.
    pub hardness: f32,
    /// Blocks drops unless the held tool is `tool` at tier `>= min_tier`.
    pub requires_tool: bool,
    pub tool: ToolKind,
    pub min_tier: Tier,
    pub unbreakable: bool,
    /// Solid cube that blocks movement and occludes sight.
    pub solid: bool,
    /// Opacity for line-of-sight tests (0 = fully transparent).
    pub opacity: u8,
    /// Can be stood on / used as a support for placement.
    pub support: bool,
    /// Falls when unsupported (sand, gravel).
    pub gravity: bool,
    pub drops: Vec<ItemId>,
}

impl BlockProps {
    /// Conservative default for unknown blocks: treat as generic stone. Never
    /// *overestimates* mining speed, so the agent can't accidentally fastbreak.
    pub fn unknown(id: BlockId) -> Self {
        BlockProps {
            id,
            hardness: 1.5,
            requires_tool: false,
            tool: ToolKind::Pickaxe,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: true,
            opacity: 15,
            support: true,
            gravity: false,
            drops: Vec::new(),
        }
    }

    pub fn is_air(&self) -> bool {
        let p = self.id.path();
        p == "air" || p == "cave_air" || p == "void_air"
    }
}

fn b(id: &str) -> BlockId {
    BlockId::new(id)
}

pub mod blocks {
    use super::*;

    pub fn air() -> BlockProps {
        BlockProps {
            id: b("air"),
            hardness: 0.0,
            requires_tool: false,
            tool: ToolKind::None,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: false,
            opacity: 0,
            support: false,
            gravity: false,
            drops: vec![],
        }
    }

    fn stone_like(id: &str, hardness: f32, drop: &str) -> BlockProps {
        BlockProps {
            id: b(id),
            hardness,
            requires_tool: true,
            tool: ToolKind::Pickaxe,
            min_tier: Tier::Wood,
            unbreakable: false,
            solid: true,
            opacity: 15,
            support: true,
            gravity: false,
            drops: vec![ItemId::new(drop)],
        }
    }

    pub fn stone() -> BlockProps {
        stone_like("stone", 1.5, "cobblestone")
    }

    pub fn cobblestone() -> BlockProps {
        stone_like("cobblestone", 2.0, "cobblestone")
    }

    fn dirt_like(id: &str, drop: &str) -> BlockProps {
        BlockProps {
            id: b(id),
            hardness: 0.5,
            requires_tool: false,
            tool: ToolKind::Shovel,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: true,
            opacity: 15,
            support: true,
            gravity: false,
            drops: vec![ItemId::new(drop)],
        }
    }

    pub fn dirt() -> BlockProps {
        dirt_like("dirt", "dirt")
    }

    pub fn grass_block() -> BlockProps {
        dirt_like("grass_block", "dirt")
    }

    pub fn sand() -> BlockProps {
        BlockProps {
            gravity: true,
            ..dirt_like("sand", "sand")
        }
    }

    pub fn gravel() -> BlockProps {
        BlockProps {
            gravity: true,
            ..dirt_like("gravel", "gravel")
        }
    }

    pub fn oak_log() -> BlockProps {
        BlockProps {
            id: b("oak_log"),
            hardness: 2.0,
            requires_tool: false,
            tool: ToolKind::Axe,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: true,
            opacity: 15,
            support: true,
            gravity: false,
            drops: vec![ItemId::new("oak_log")],
        }
    }

    pub fn oak_planks() -> BlockProps {
        BlockProps {
            id: b("oak_planks"),
            hardness: 2.0,
            requires_tool: false,
            tool: ToolKind::Axe,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: true,
            opacity: 15,
            support: true,
            gravity: false,
            drops: vec![ItemId::new("oak_planks")],
        }
    }

    fn ore(id: &str, hardness: f32, min_tier: Tier, drop: &str) -> BlockProps {
        BlockProps {
            id: b(id),
            hardness,
            requires_tool: true,
            tool: ToolKind::Pickaxe,
            min_tier,
            unbreakable: false,
            solid: true,
            opacity: 15,
            support: true,
            gravity: false,
            drops: vec![ItemId::new(drop)],
        }
    }

    pub fn iron_ore() -> BlockProps {
        ore("iron_ore", 3.0, Tier::Stone, "raw_iron")
    }

    pub fn deepslate_iron_ore() -> BlockProps {
        ore("deepslate_iron_ore", 4.5, Tier::Stone, "raw_iron")
    }

    pub fn coal_ore() -> BlockProps {
        ore("coal_ore", 3.0, Tier::Wood, "coal")
    }

    pub fn diamond_ore() -> BlockProps {
        ore("diamond_ore", 3.0, Tier::Iron, "diamond")
    }

    pub fn bedrock() -> BlockProps {
        BlockProps {
            id: b("bedrock"),
            hardness: -1.0,
            requires_tool: false,
            tool: ToolKind::None,
            min_tier: Tier::Hand,
            unbreakable: true,
            solid: true,
            opacity: 15,
            support: true,
            gravity: false,
            drops: vec![],
        }
    }

    fn fluid(id: &str, opacity: u8) -> BlockProps {
        BlockProps {
            id: b(id),
            hardness: 100.0,
            requires_tool: false,
            tool: ToolKind::None,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: false,
            opacity,
            support: false,
            gravity: false,
            drops: vec![],
        }
    }

    pub fn water() -> BlockProps {
        fluid("water", 3)
    }

    pub fn lava() -> BlockProps {
        fluid("lava", 0)
    }

    pub fn torch() -> BlockProps {
        BlockProps {
            id: b("torch"),
            hardness: 0.0,
            requires_tool: false,
            tool: ToolKind::None,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: false,
            opacity: 0,
            support: false,
            gravity: false,
            drops: vec![ItemId::new("torch")],
        }
    }

    pub fn oak_leaves() -> BlockProps {
        BlockProps {
            id: b("oak_leaves"),
            hardness: 0.2,
            requires_tool: false,
            tool: ToolKind::Shears,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: true,
            opacity: 1,
            support: true,
            gravity: false,
            drops: vec![],
        }
    }

    pub fn crafting_table() -> BlockProps {
        BlockProps {
            id: b("crafting_table"),
            hardness: 2.5,
            requires_tool: false,
            tool: ToolKind::Axe,
            min_tier: Tier::Hand,
            unbreakable: false,
            solid: true,
            opacity: 15,
            support: true,
            gravity: false,
            drops: vec![ItemId::new("crafting_table")],
        }
    }

    pub fn furnace() -> BlockProps {
        BlockProps {
            id: b("furnace"),
            requires_tool: true,
            tool: ToolKind::Pickaxe,
            min_tier: Tier::Wood,
            drops: vec![ItemId::new("furnace")],
            ..stone_like("furnace", 3.5, "furnace")
        }
    }
}

/// Look up block properties by id, with a conservative fallback.
pub fn block_props(id: &BlockId) -> BlockProps {
    match id.path() {
        "stone" => blocks::stone(),
        "cobblestone" => blocks::cobblestone(),
        "dirt" => blocks::dirt(),
        "grass_block" => blocks::grass_block(),
        "sand" => blocks::sand(),
        "gravel" => blocks::gravel(),
        "oak_log" | "birch_log" | "spruce_log" | "jungle_log" | "acacia_log" | "dark_oak_log"
        | "mangrove_log" | "cherry_log" => BlockProps {
            id: id.clone(),
            ..blocks::oak_log()
        },
        "oak_planks" => blocks::oak_planks(),
        "iron_ore" => blocks::iron_ore(),
        "deepslate_iron_ore" => blocks::deepslate_iron_ore(),
        "coal_ore" => blocks::coal_ore(),
        "diamond_ore" => blocks::diamond_ore(),
        "bedrock" => blocks::bedrock(),
        "water" => blocks::water(),
        "lava" => blocks::lava(),
        "torch" => blocks::torch(),
        "oak_leaves" => blocks::oak_leaves(),
        "crafting_table" => blocks::crafting_table(),
        "furnace" => blocks::furnace(),
        "air" | "cave_air" | "void_air" => blocks::air(),
        _ => BlockProps::unknown(id.clone()),
    }
}

/// Look up the mining properties of a held item, if it is a tool.
pub fn tool_props(item: &ItemId) -> Option<ToolProps> {
    let p = item.path();
    let pick = |tier, speed| {
        Some(ToolProps {
            kind: ToolKind::Pickaxe,
            tier,
            speed,
        })
    };
    let axe = |tier, speed| {
        Some(ToolProps {
            kind: ToolKind::Axe,
            tier,
            speed,
        })
    };
    let shovel = |tier, speed| {
        Some(ToolProps {
            kind: ToolKind::Shovel,
            tier,
            speed,
        })
    };
    let sword = |tier| {
        Some(ToolProps {
            kind: ToolKind::Sword,
            tier,
            speed: 1.5,
        })
    };

    match p {
        "wooden_pickaxe" => pick(Tier::Wood, 2.0),
        "stone_pickaxe" => pick(Tier::Stone, 4.0),
        "iron_pickaxe" => pick(Tier::Iron, 6.0),
        "diamond_pickaxe" => pick(Tier::Diamond, 8.0),
        "netherite_pickaxe" => pick(Tier::Netherite, 9.0),
        "wooden_axe" => axe(Tier::Wood, 2.0),
        "stone_axe" => axe(Tier::Stone, 4.0),
        "iron_axe" => axe(Tier::Iron, 6.0),
        "diamond_axe" => axe(Tier::Diamond, 8.0),
        "wooden_shovel" => shovel(Tier::Wood, 2.0),
        "stone_shovel" => shovel(Tier::Stone, 4.0),
        "iron_shovel" => shovel(Tier::Iron, 6.0),
        "diamond_shovel" => shovel(Tier::Diamond, 8.0),
        "wooden_sword" => sword(Tier::Wood),
        "stone_sword" => sword(Tier::Stone),
        "iron_sword" => sword(Tier::Iron),
        "diamond_sword" => sword(Tier::Diamond),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_ordering_supports_harvest_gating() {
        assert!(Tier::Iron >= Tier::Stone);
        assert!(Tier::Wood < Tier::Stone);
        assert!(Tier::Netherite > Tier::Diamond);
    }

    #[test]
    fn air_is_detected() {
        assert!(blocks::air().is_air());
        assert!(!blocks::stone().is_air());
        assert!(!blocks::water().is_air());
    }

    #[test]
    fn unknown_block_uses_conservative_fallback() {
        let u = block_props(&BlockId::new("modded:weird_block"));
        assert_eq!(u.hardness, 1.5);
        assert!(u.solid && u.support);
    }

    #[test]
    fn log_variants_share_properties() {
        let birch = block_props(&BlockId::new("birch_log"));
        assert_eq!(birch.hardness, blocks::oak_log().hardness);
        assert_eq!(birch.id.path(), "birch_log");
    }

    #[test]
    fn tool_lookup_by_item_id() {
        assert_eq!(tool_props(&ItemId::new("iron_pickaxe")).unwrap().speed, 6.0);
        assert_eq!(
            tool_props(&ItemId::new("wooden_axe")).unwrap().kind,
            ToolKind::Axe
        );
        assert!(tool_props(&ItemId::new("dirt")).is_none());
    }

    #[test]
    fn collider_flags_match_vanilla() {
        assert!(blocks::stone().solid && blocks::stone().support);
        assert!(!blocks::torch().solid && !blocks::torch().support);
        assert!(blocks::sand().gravity);
        assert!(!blocks::stone().gravity);
        assert!(blocks::water().opacity < blocks::stone().opacity);
    }

    #[test]
    fn harvest_gating_flags_are_correct() {
        assert_eq!(blocks::iron_ore().min_tier, Tier::Stone);
        assert_eq!(blocks::diamond_ore().min_tier, Tier::Iron);
        assert_eq!(blocks::coal_ore().min_tier, Tier::Wood);
        assert!(!blocks::oak_log().requires_tool);
        assert!(blocks::stone().requires_tool);
    }
}
