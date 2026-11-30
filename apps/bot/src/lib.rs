//! **`apps/bot` — the live session layer.**
//!
//! Everything below `Transport` is the same code the simulator drives: perceive a
//! `WorldView`, decide from a `Belief`, actuate a `MotorOutput`. This crate supplies
//! the two things the simulator cannot: a real connection, and the *session* — the
//! part of "playing" that happens before and around gameplay.
//!
//! # What is proven, and what is not
//!
//! The session state machine in [`session`] is ordinary Rust with no network in it,
//! and it is covered by tests. It handles the things that actually go wrong when a
//! bot joins a strange server:
//!
//! * it lands in a **lobby**, not survival, and must say so rather than mine quartz;
//! * it is **warfed back** to spawn, repeatedly;
//! * it is in **adventure mode** and cannot break anything;
//! * it **dies** and must respawn and carry on;
//! * the connection **drops** and must back off and retry instead of hot-looping.
//!
//! What is *not* proven, and must not be claimed: that any of this has run against a
//! real server. The `live` feature is a thin adapter over `azalea`, written against
//! its documented API and **never compiled against a live server or executed**,
//! because the environment this was built in has no DNS, no raw TCP and no Java.
//! See `docs/STATUS.md`.
//!
//! # Layout
//!
//! | module | job |
//! |---|---|
//! | [`transport`] | the one trait that sees the network; fake + (feature-gated) live |
//! | [`session`] | join → detect → escalate → reconnect, with backoff |
//! | [`adapter`] | `WorldView` over a transport, and `MotorOutput` → input packets |

pub mod adapter;
pub mod live;
pub mod session;
pub mod transport;

pub use adapter::LiveWorld;
pub use session::{Escalation, Session, SessionConfig, SessionEvent, SessionState};
pub use transport::{FakeTransport, Link, Transport};
