//! What the agent wants to do next, and roughly what it will cost.
//!
//! [`Intent`] is the entire vocabulary shared between the decision layer and the
//! motor layer. It carries *what*, never *where in the real world* — the body
//! turns an intent into aim, keys and clicks using only the [`crate::Brain`]'s
//! `Belief`.

use mc_belief::BlockPos;
use mc_types::ItemId;

/// A single high-level action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    /// Stand still for a while. Also covers "thinking" and reaction delay.
    Idle { ticks: u32 },
    /// Walk to a block position.
    GoTo { target: BlockPos },
    /// Break a specific known block.
    Dig { target: BlockPos },
    /// Place `item` at `target`.
    Place { target: BlockPos, item: ItemId },
    /// Run a crafting recipe `times` over.
    Craft { recipe: String, times: u32 },
    /// Smelt `recipe` `count` times.
    Smelt { recipe: String, count: u32 },
    /// Put `item` in the main hand.
    Equip { item: ItemId },
    /// Eat whatever food is held.
    Eat,
    /// Melee-attack an entity we can see.
    Attack { entity_id: u32 },
    /// Run away from a threat at `from`.
    Flee { from: BlockPos },
    /// Head for the edge of known space to learn more of the world.
    Explore,
    /// Put overflow items into a container.
    Store,
    /// Retreat indoors: get underground, out of sight of hostiles.
    Retreat,
    /// Open a container to look inside / deposit.
    OpenContainer { pos: BlockPos },
    /// Stop and ask a human for help.
    ///
    /// Emitted when the agent's own [`crate::situation`] check says it is somewhere
    /// it cannot play — a lobby, adventure mode, the void — or when it has stalled.
    /// The agent does not keep grinding against a world it cannot affect; it says so,
    /// the way a person would. `reason` is a short human-readable sentence.
    AwaitHuman { reason: String },
}

impl Intent {
    /// A rough lower bound on how many ticks this intent should take.
    ///
    /// Used to expire a stuck in-flight intent so it is reconsidered, which is
    /// the cheap half of the livelock guard. It deliberately under-estimates:
    /// expiry is a safety net, not a schedule.
    pub fn estimated_ticks(&self, tick_rate: u32) -> u32 {
        let rate = tick_rate.max(1);
        match self {
            Intent::Idle { ticks } => *ticks,
            // A few blocks per second, generously.
            Intent::GoTo { .. } | Intent::Flee { .. } | Intent::Explore | Intent::Retreat => {
                rate * 8
            }
            Intent::Dig { .. } => rate * 4,
            Intent::Place { .. } | Intent::Equip { .. } | Intent::OpenContainer { .. } => rate / 2,
            // GUI work: opening, moving items, closing.
            Intent::Craft { times, .. } => 20 + 15 * times,
            Intent::Smelt { count, .. } => 20 + 10 * count,
            Intent::Eat => rate,
            Intent::Attack { .. } => rate / 2,
            Intent::Store => rate * 3,
            // Waiting for a human is open-ended: it is re-decided every tick, and a
            // long estimate stops the expiry guard from interrupting it.
            Intent::AwaitHuman { .. } => rate * 5,
        }
    }

    /// Stable short name, for traces and telemetry.
    pub fn kind(&self) -> &'static str {
        match self {
            Intent::Idle { .. } => "idle",
            Intent::GoTo { .. } => "goto",
            Intent::Dig { .. } => "dig",
            Intent::Place { .. } => "place",
            Intent::Craft { .. } => "craft",
            Intent::Smelt { .. } => "smelt",
            Intent::Equip { .. } => "equip",
            Intent::Eat => "eat",
            Intent::Attack { .. } => "attack",
            Intent::Flee { .. } => "flee",
            Intent::Explore => "explore",
            Intent::Store => "store",
            Intent::Retreat => "retreat",
            Intent::OpenContainer { .. } => "open_container",
            Intent::AwaitHuman { .. } => "await_human",
        }
    }

    /// Does this intent move the player (and therefore need a path)?
    pub fn is_movement(&self) -> bool {
        matches!(
            self,
            Intent::GoTo { .. } | Intent::Flee { .. } | Intent::Explore | Intent::Retreat
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_distinct() {
        let all = [
            Intent::Idle { ticks: 1 },
            Intent::GoTo {
                target: BlockPos::new(0, 64, 0),
            },
            Intent::Dig {
                target: BlockPos::new(0, 64, 0),
            },
            Intent::Place {
                target: BlockPos::new(0, 64, 0),
                item: ItemId::new("dirt"),
            },
            Intent::Craft {
                recipe: "stick_from_planks".into(),
                times: 1,
            },
            Intent::Smelt {
                recipe: "iron_ingot_from_raw".into(),
                count: 1,
            },
            Intent::Equip {
                item: ItemId::new("stone_pickaxe"),
            },
            Intent::Eat,
            Intent::Attack { entity_id: 1 },
            Intent::Flee {
                from: BlockPos::new(0, 64, 0),
            },
            Intent::Explore,
            Intent::Store,
            Intent::Retreat,
            Intent::OpenContainer {
                pos: BlockPos::new(0, 64, 0),
            },
        ];
        let mut kinds: Vec<&str> = all.iter().map(|i| i.kind()).collect();
        let n = kinds.len();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), n, "every intent needs a distinct kind");
    }

    #[test]
    fn movement_classification() {
        assert!(Intent::GoTo {
            target: BlockPos::new(0, 0, 0)
        }
        .is_movement());
        assert!(Intent::Explore.is_movement());
        assert!(Intent::Flee {
            from: BlockPos::new(0, 0, 0)
        }
        .is_movement());
        assert!(!Intent::Dig {
            target: BlockPos::new(0, 0, 0)
        }
        .is_movement());
        assert!(!Intent::Eat.is_movement());
    }

    #[test]
    fn idle_estimates_its_own_ticks() {
        assert_eq!(Intent::Idle { ticks: 40 }.estimated_ticks(20), 40);
    }

    #[test]
    fn estimates_are_positive_and_scale_with_rate() {
        for i in [
            Intent::GoTo {
                target: BlockPos::new(0, 0, 0),
            },
            Intent::Dig {
                target: BlockPos::new(0, 0, 0),
            },
            Intent::Craft {
                recipe: "x".into(),
                times: 3,
            },
            Intent::Eat,
        ] {
            assert!(i.estimated_ticks(20) > 0, "{}", i.kind());
            assert!(
                i.estimated_ticks(80) >= i.estimated_ticks(20),
                "{}",
                i.kind()
            );
        }
    }

    #[test]
    fn zero_tick_rate_does_not_divide_by_zero() {
        assert!(Intent::Eat.estimated_ticks(0) > 0);
    }
}
