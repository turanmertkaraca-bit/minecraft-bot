//! Glue between the engine and a [`Transport`].
//!
//! Two jobs, both small:
//!
//! 1. [`LiveWorld`] implements [`WorldView`] over a transport, so the *same*
//!    perception code that runs in the simulator runs against a server.
//! 2. [`to_input`] maps a [`MotorOutput`] onto the transport's input packet. This is
//!    the only place the engine's vocabulary meets the network's, and it deliberately
//!    does no thinking: the angle it sends is already on the mouse lattice, because
//!    [`mc_body::Body`] is the only thing that produces one.

use mc_belief::{BlockPos, EntityKind};
use mc_body::{Input, Key, MotorOutput};
use mc_perception::WorldView;
use mc_types::{BlockId, Vec3};

use crate::transport::{ClientInput, Transport};

/// A [`WorldView`] over a live connection.
///
/// `WorldView` takes `&self` (perception should not mutate what it looks at), but a
/// real client's block read does touch its internal state. `RefCell` bridges the two
/// **safely**: the borrow is taken and released inside each call, and the adapter is
/// not shared across threads. No `unsafe` anywhere in this crate.
pub struct LiveWorld<'a> {
    transport: std::cell::RefCell<&'a mut dyn Transport>,
}

impl<'a> LiveWorld<'a> {
    pub fn new(transport: &'a mut dyn Transport) -> Self {
        LiveWorld {
            transport: std::cell::RefCell::new(transport),
        }
    }
}

impl WorldView for LiveWorld<'_> {
    fn block(&self, pos: &BlockPos) -> Option<BlockId> {
        self.transport.borrow_mut().block(pos)
    }

    fn entities_near(&self, center: Vec3, radius: f64) -> Vec<(u32, EntityKind, Vec3)> {
        self.transport.borrow_mut().entities(center, radius)
    }
}

/// Map an engine [`MotorOutput`] to a network input packet.
///
/// The angle is passed through unchanged: `mc_body` guarantees it is on the mouse
/// lattice, and re-quantising here would be a second place for the lattice rule to
/// rot.
pub fn to_input(out: &MotorOutput) -> ClientInput {
    let has = |k: Key| out.input.keys.contains(&k);
    ClientInput {
        forward: has(Key::Forward),
        back: has(Key::Back),
        left: has(Key::Left),
        right: has(Key::Right),
        jump: has(Key::Jump),
        sneak: has(Key::Sneak),
        sprint: has(Key::Sprint),
        use_item: out.input.use_item,
        attack: out.input.attack,
        yaw: out.angle.yaw(),
        pitch: out.angle.pitch(),
        chat: None,
    }
}

/// A chat-only input packet, for when the agent needs to ask a human something.
pub fn chat_input(message: impl Into<String>) -> ClientInput {
    ClientInput {
        chat: Some(message.into()),
        ..Default::default()
    }
}

/// Is this input a pure chat line?
pub fn is_chat_only(input: &ClientInput) -> bool {
    input.chat.is_some() && !input.forward && !input.back && !input.use_item && !input.attack
}

/// A movement input with nothing else pressed, used by tests.
pub fn walk_input() -> Input {
    Input {
        keys: vec![Key::Forward],
        use_item: false,
        attack: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{FakeTransport, JoinInfo};
    use mc_types::Angle;

    fn motor(keys: Vec<Key>, yaw: f32, pitch: f32) -> MotorOutput {
        MotorOutput {
            input: Input {
                keys,
                use_item: false,
                attack: false,
            },
            angle: Angle::new(yaw, pitch),
            break_target: None,
            place_target: None,
            place_item: None,
            tick: 1,
        }
    }

    #[test]
    fn keys_map_across_faithfully() {
        let m = motor(vec![Key::Forward, Key::Jump, Key::Sprint], 45.0, -10.0);
        let i = to_input(&m);
        assert!(i.forward && i.jump && i.sprint);
        assert!(!i.back && !i.left && !i.right);
        assert_eq!((i.yaw, i.pitch), (45.0, -10.0));
    }

    #[test]
    fn the_angle_is_passed_through_untouched() {
        // The body already quantised it; a second quantise here would be a second
        // place the lattice rule could drift.
        let mut m = motor(vec![], 123.456, -7.89);
        m.angle = Angle::new(123.456, -7.89);
        let i = to_input(&m);
        assert_eq!(i.yaw, m.angle.yaw());
        assert_eq!(i.pitch, m.angle.pitch());
    }

    #[test]
    fn use_and_attack_are_preserved() {
        let mut m = motor(vec![], 0.0, 0.0);
        m.input.use_item = true;
        assert!(to_input(&m).use_item);
        m.input.use_item = false;
        m.input.attack = true;
        assert!(to_input(&m).attack);
    }

    #[test]
    fn chat_is_separate_from_acting() {
        let c = chat_input("hello");
        assert_eq!(c.chat.as_deref(), Some("hello"));
        assert!(is_chat_only(&c));
        // An action is not a chat.
        let a = to_input(&motor(vec![Key::Forward], 0.0, 0.0));
        assert!(!is_chat_only(&a));
    }

    #[test]
    fn the_world_adapter_reads_blocks() {
        let mut t = FakeTransport::new(JoinInfo::accepted("x", "world"));
        t.fill(-2, 2, 63, "stone");
        {
            let w = LiveWorld::new(&mut t);
            assert_eq!(w.block(&BlockPos::new(0, 63, 0)).unwrap().path(), "stone");
            assert!(w.block(&BlockPos::new(99, 63, 99)).is_none());
        }
    }

    #[test]
    fn the_world_adapter_reports_entities() {
        let mut t = FakeTransport::new(JoinInfo::accepted("x", "world"));
        t.entities
            .push((9, EntityKind::Creeper, Vec3::new(1.0, 64.0, 0.0)));
        let w = LiveWorld::new(&mut t);
        let got = w.entities_near(Vec3::new(0.0, 64.0, 0.0), 3.0);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, EntityKind::Creeper);
    }

    #[test]
    fn walk_input_is_forward_only() {
        let i = walk_input();
        assert_eq!(i.keys, vec![Key::Forward]);
        assert!(!i.is_idle());
    }
}
