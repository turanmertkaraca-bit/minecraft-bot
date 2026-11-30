//! The one place that talks to a server.
//!
//! Everything else in the project is written against this trait, which is why the
//! session logic is testable without a network: [`FakeTransport`] is a full
//! implementation that a test drives step by step.
//!
//! The real implementation lives behind the `live` feature and wraps `azalea`. It
//! is deliberately thin — connect, read the joined world, send input — because the
//! interesting behaviour (what to do about a lobby, a warp, a death) belongs in
//! [`crate::session`], where it can be tested.

use mc_belief::{BlockPos, EntityKind};
use mc_types::{BlockId, Vec3};

/// What the server has told us about where we are.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinInfo {
    /// The address we asked for.
    pub address: String,
    /// The world/dimension name the server placed us in, if it said.
    pub world: Option<String>,
    /// Whether the server accepted us (not `false` on a whitelist rejection).
    pub accepted: bool,
    /// Server brand / plugin hint, purely for logging.
    pub brand: Option<String>,
}

impl JoinInfo {
    pub fn accepted(address: impl Into<String>, world: impl Into<String>) -> Self {
        JoinInfo {
            address: address.into(),
            world: Some(world.into()),
            accepted: true,
            brand: None,
        }
    }

    pub fn rejected(address: impl Into<String>, why: impl Into<String>) -> Self {
        JoinInfo {
            address: address.into(),
            world: Some(why.into()),
            accepted: false,
            brand: None,
        }
    }
}

/// A snapshot of the live player, as only the client can see it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerState {
    pub pos: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub health: f32,
    pub food: f32,
    /// Can we break blocks here? Adventure mode and some regions say no.
    pub can_dig: bool,
    /// Whether the agent is currently dead / awaiting respawn.
    pub dead: bool,
}

impl Default for PlayerState {
    fn default() -> Self {
        PlayerState {
            pos: Vec3::new(0.5, 64.0, 0.5),
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: true,
            health: 20.0,
            food: 20.0,
            can_dig: true,
            dead: false,
        }
    }
}

/// An input packet the transport should send.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClientInput {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    /// Held "use item" (dig / place).
    pub use_item: bool,
    pub attack: bool,
    pub yaw: f32,
    pub pitch: f32,
    /// Chat line to send, if any. The agent uses this to ask a human for help.
    pub chat: Option<String>,
}

/// The result of one transport poll.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// Nothing happened this tick.
    Idle,
    /// The player state changed (or is being reported).
    Player(PlayerState),
    /// A chat line arrived (from a human, or the server).
    Chat { from: String, message: String },
    /// The connection closed, with a reason if the server gave one.
    Disconnected(String),
    /// The server moved us (respawn, warp, portal, /spawn).
    Teleported(Vec3),
    /// We died.
    Died,
}

/// The trait the rest of the project codes against.
///
/// Small on purpose. The fewer things a transport can do, the less of the agent is
/// untestable.
pub trait Transport {
    /// Connect and wait for the initial join.
    fn connect(&mut self) -> JoinInfo;

    /// Poll one tick. Must not block for longer than a tick.
    fn poll(&mut self) -> Frame;

    /// The current player state, without waiting for a frame.
    fn player(&mut self) -> PlayerState;

    /// The block at a position, or `None` if the chunk is not loaded.
    fn block(&mut self, pos: &BlockPos) -> Option<BlockId>;

    /// Entities within `radius`, as the client knows them.
    fn entities(&mut self, center: Vec3, radius: f64) -> Vec<(u32, EntityKind, Vec3)>;

    /// Send one tick of input.
    fn send(&mut self, input: &ClientInput);

    /// Disconnect cleanly.
    fn disconnect(&mut self, reason: &str);
}

/// The link state of a transport, so the session can back off sensibly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Connected,
    Dropped,
    Rejected,
}

/// A fully in-memory transport for tests.
///
/// Not a mock library: it is a small world plus a scripted frame queue, so tests
/// read like a session ("we join a lobby, we ask for help") rather than like
/// assertions about calls.
#[derive(Debug, Clone, Default)]
pub struct FakeTransport {
    pub join: Option<JoinInfo>,
    pub state: PlayerState,
    pub frames: std::collections::VecDeque<Frame>,
    pub sent: Vec<ClientInput>,
    pub blocks: std::collections::BTreeMap<BlockPos, BlockId>,
    pub entities: Vec<(u32, EntityKind, Vec3)>,
    pub link: Option<Link>,
    pub disconnects: u32,
}

impl FakeTransport {
    pub fn new(join: JoinInfo) -> Self {
        FakeTransport {
            join: Some(join),
            link: Some(Link::Connected),
            ..Default::default()
        }
    }

    pub fn with_state(mut self, state: PlayerState) -> Self {
        self.state = state;
        self
    }

    pub fn push(&mut self, f: Frame) {
        self.frames.push_back(f);
    }

    pub fn fill(&mut self, lo: i32, hi: i32, y: i32, id: &str) {
        for x in lo..hi {
            for z in lo..hi {
                self.blocks.insert(BlockPos::new(x, y, z), BlockId::new(id));
            }
        }
    }

    /// Every chat line the agent sent.
    pub fn chats(&self) -> Vec<String> {
        self.sent.iter().filter_map(|i| i.chat.clone()).collect()
    }
}

impl Transport for FakeTransport {
    fn connect(&mut self) -> JoinInfo {
        self.link = Some(Link::Connected);
        self.join
            .clone()
            .unwrap_or_else(|| JoinInfo::accepted("fake", "world"))
    }

    fn poll(&mut self) -> Frame {
        self.frames.pop_front().unwrap_or(Frame::Idle)
    }

    fn player(&mut self) -> PlayerState {
        self.state.clone()
    }

    fn block(&mut self, pos: &BlockPos) -> Option<BlockId> {
        self.blocks.get(pos).cloned()
    }

    fn entities(&mut self, center: Vec3, radius: f64) -> Vec<(u32, EntityKind, Vec3)> {
        self.entities
            .iter()
            .filter(|(_, _, p)| p.distance_to(center) <= radius)
            .cloned()
            .collect()
    }

    fn send(&mut self, input: &ClientInput) {
        self.sent.push(input.clone());
    }

    fn disconnect(&mut self, _reason: &str) {
        self.link = Some(Link::Dropped);
        self.disconnects += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_transport_reports_what_it_was_given() {
        let mut t = FakeTransport::new(JoinInfo::accepted("mc.example.net", "world"));
        assert!(t.connect().accepted);
        assert_eq!(t.block(&BlockPos::new(0, 0, 0)), None);
        t.fill(-2, 2, 63, "stone");
        assert_eq!(t.block(&BlockPos::new(0, 63, 0)).unwrap().path(), "stone");
    }

    #[test]
    fn frames_come_out_in_order_then_idle() {
        let mut t = FakeTransport::new(JoinInfo::accepted("x", "world"));
        t.push(Frame::Chat {
            from: "admin".into(),
            message: "hi".into(),
        });
        assert_eq!(
            t.poll(),
            Frame::Chat {
                from: "admin".into(),
                message: "hi".into()
            }
        );
        assert_eq!(t.poll(), Frame::Idle);
    }

    #[test]
    fn sent_input_is_recorded() {
        let mut t = FakeTransport::new(JoinInfo::accepted("x", "world"));
        t.send(&ClientInput {
            forward: true,
            ..Default::default()
        });
        t.send(&ClientInput {
            chat: Some("help".into()),
            ..Default::default()
        });
        assert_eq!(t.sent.len(), 2);
        assert!(t.sent[0].forward);
        assert_eq!(t.chats(), vec!["help".to_string()]);
    }

    #[test]
    fn rejection_is_representable() {
        let j = JoinInfo::rejected("mc.example.net", "whitelist");
        assert!(!j.accepted);
        assert_eq!(j.world.as_deref(), Some("whitelist"));
    }

    #[test]
    fn entities_are_filtered_by_radius() {
        let mut t = FakeTransport::new(JoinInfo::accepted("x", "world"));
        t.entities
            .push((1, EntityKind::Zombie, Vec3::new(1.0, 0.0, 0.0)));
        t.entities
            .push((2, EntityKind::Zombie, Vec3::new(50.0, 0.0, 0.0)));
        let near = t.entities(Vec3::ZERO, 5.0);
        assert_eq!(near.len(), 1);
    }
}
