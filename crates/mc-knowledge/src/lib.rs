//! Game knowledge: what blocks are, how long they take to break, and how items
//! turn into other items.
//!
//! Pure data and pure functions. This crate never touches the world, the network
//! or the client, which is what lets `mc-brain` depend on it without gaining any
//! ability to see things it shouldn't.

pub mod breaktime;
pub mod recipe;
pub mod registry;
pub mod version;

pub use breaktime::{
    break_ticks, break_time, can_harvest, destroy_speed, BreakTime, MiningConditions,
};
pub use recipe::{
    CraftPlan, CraftStep, Ingredient, Inventory, Planner, Recipe, Stack, IRON_ARMOR_INGOTS,
    IRON_ARMOR_PIECES,
};
pub use registry::{block_props, tool_props, BlockProps, Tier, ToolKind, ToolProps};
pub use version::{block_name_for, drops_for, item_name_for, Version};
