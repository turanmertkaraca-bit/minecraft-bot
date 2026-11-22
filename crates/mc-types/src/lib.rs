//! Foundation types: math, identifiers, and the mouse-sensitivity lattice.
//!
//! This crate has no external dependencies by design. `mc-brain` is only ever
//! allowed to depend on `mc-types`, `mc-knowledge` and `mc-belief` — never on
//! the game client — so the decision layer structurally cannot see the world.

pub mod angle;
pub mod ids;
pub mod sensitivity;
pub mod tick;
pub mod vec;

pub use angle::{wrap_degrees, yaw_to, Angle};
pub use ids::{BlockId, ItemId, Slot, HOTBAR_SLOTS, PLAYER_SLOTS};
pub use sensitivity::{MouseLattice, MouseSensitivity};
pub use tick::{ms_to_ticks, ticks_to_ms, TICK_MS, TPS};
pub use vec::Vec3;
