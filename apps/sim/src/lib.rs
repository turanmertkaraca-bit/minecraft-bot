//! **`apps/sim` — the headless simulator.**
//!
//! A deterministic world, plausible player physics, and the composed agent loop.
//! This is the crate that proves the decision layer works end-to-end, before
//! anything touches a live server.
//!
//! # What it is for
//!
//! The last full build was blocked here: *"agent moves and perceives correctly, but
//! progression is still being debugged"*. So the acceptance test for this crate is
//! not "it compiles" or "it walks" — it is **"it collects wood, makes a pickaxe, and
//! advances milestones"**, asserted end-to-end.
//!
//! # Structure
//!
//! | module | job |
//! |---|---|
//! | [`world`] | voxel map + [`WorldView`] implementation |
//! | [`player`] | vanilla-ish physics, per-axis collision resolution |
//! | [`agent`] | sync → perceive → decide → actuate → physics → audit |
//!
//! # Why the simulator can be trusted
//!
//! Two things make its results meaningful:
//!
//! 1. **It can reject illegal actions.** Reach and support are enforced, so a bug
//!    in the brain surfaces as a *refusal*, not as silent success.
//! 2. **The agent cannot tell it apart from a server.** [`world::World`] is one of
//!    only two `WorldView` implementations; the brain never names either.

pub mod agent;
pub mod player;
pub mod replay;
pub mod world;

pub use agent::{AgentLoop, TickRecord};
pub use player::PlayerSim;
pub use replay::{Frame, Meta, Recording};
pub use world::World;

pub use mc_belief::BlockPos;
pub use mc_brain::Milestone;
pub use mc_types::Vec3;
