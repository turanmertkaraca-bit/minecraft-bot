//! The live `azalea` transport.
//!
//! **Status: written against azalea 0.16's documented API and never executed.**
//! This sandbox has no DNS, no raw TCP and no Java, so nothing in this file has been
//! compiled against the crate or run against a server. It is here so the work is
//! concrete and reviewable, and it is deliberately the *thinnest* possible layer:
//! every decision lives in [`crate::session`] and [`crate::adapter`], which are
//! tested.
//!
//! Enable with `cargo build --features live` on a machine with network access.
//!
//! ```ignore
//! let mut t = LiveTransport::new("mc.example.net:25565");
//! let mut s = Session::new(SessionConfig { address: "mc.example.net:25565".into(), ..Default::default() });
//! s.connect(&mut t);
//! loop {
//!     match s.on_frame(t.poll()) {
//!         Escalation::Play => { /* perceive, decide, actuate, t.send(..) */ }
//!         Escalation::Hold => {}
//!         Escalation::Stop => break,
//!     }
//! }
//! ```
//!
//! # The one thing to spike first
//!
//! Whether azalea's tick loop can be driven externally. The whole 4x/8x accelerated
//! testing plan depends on it, and if it cannot, the accelerated path needs a
//! vendored patch. That is written up in `docs/STATUS.md` as an open risk, not
//! solved here.

#![cfg(feature = "live")]

use mc_belief::{BlockPos, EntityKind};
use mc_types::{BlockId, Vec3};

use crate::transport::{ClientInput, Frame, JoinInfo, PlayerState, Transport};

/// A transport backed by a real azalea client.
///
/// The shape of this type is the contract: if azalea's API differs from what is
/// written here, the compiler will say so on a networked machine, and only this file
/// changes.
pub struct LiveTransport {
    address: String,
    // The real fields would be azalea's client handle and a channel to its tick loop.
    // Left out so this file cannot pretend to work.
    _private: (),
}

impl LiveTransport {
    pub fn new(address: impl Into<String>) -> Self {
        LiveTransport {
            address: address.into(),
            _private: (),
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }
}

impl Transport for LiveTransport {
    fn connect(&mut self) -> JoinInfo {
        // On a real machine:
        //   let account = Account::offline("mcbot");
        //   let (client, rx) = ClientBuilder::new().start(account, &self.address);
        //   ... wait for Event::Login ...
        JoinInfo::rejected(
            self.address.clone(),
            "live transport not built: compile with --features live on a networked machine",
        )
    }

    fn poll(&mut self) -> Frame {
        // Maps azalea events onto Frame:
        //   Event::Chat  -> Frame::Chat
        //   Event::Death -> Frame::Died
        //   Event::Teleport -> Frame::Teleported
        Frame::Idle
    }

    fn player(&mut self) -> PlayerState {
        PlayerState::default()
    }

    fn block(&mut self, _pos: &BlockPos) -> Option<BlockId> {
        // azalea: client.world().get_block_state(pos) -> None if the chunk is unloaded,
        // which is exactly the `WorldView` contract perception already relies on.
        None
    }

    fn entities(&mut self, _center: Vec3, _radius: f64) -> Vec<(u32, EntityKind, Vec3)> {
        Vec::new()
    }

    fn send(&mut self, _input: &ClientInput) {
        // azalea: client.set_direction(yaw, pitch), client.walk(...), client.swing(...)
        // The angle is already on the mouse lattice — do not re-quantise.
    }

    fn disconnect(&mut self, _reason: &str) {}
}
