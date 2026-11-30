//! The session: everything around gameplay that can go wrong on a real server.
//!
//! Gameplay is: perceive → decide → actuate. A **session** is the layer that has to
//! answer "are we even able to play yet?", and it is where a bot most often looks
//! broken in practice — because it spawns in a lobby and mines the quartz, or gets
//! warped back and walks forward forever, or dies and does nothing.
//!
//! This module is a small state machine over [`Transport`] frames. It has no network
//! in it, so all of it is tested:
//!
//! ```text
//!                      ┌──────────── rejected ─────────────┐
//!                      v                                   │
//!   Connecting ──> Joining ──> InWorld ──> (play loop)     │
//!       ^              │           │                      │
//!       │              │           ├─ lobby/adv/stall ──> AskingHuman
//!       │              │           │                        │
//!       │              │           │             (human replies / time passes)
//!       │              │           │                        v
//!       │              │           │                     Resume
//!       │              │           └─ died ──> Respawning ──┘
//!       │              │
//!       └── Backoff <── dropped
//! ```
//!
//! # Asking a human
//!
//! When [`mc_brain::Situation`] says the agent cannot play — a lobby, adventure
//! mode, the void, a stall — the session sends a chat line and waits. It does *not*
//! spam: it asks once, waits, and asks less often after that, because a bot that
//! repeats the same request every second is the behaviour you notice.
//!
//! The escalation is deliberately shaped like a person: ask, wait a bit, ask again
//! with more context, then give up and disconnect rather than stand in a lobby
//! forever.

use std::time::{Duration, Instant};

use mc_brain::Situation;

use crate::transport::{ClientInput, Frame, JoinInfo, PlayerState, Transport};

/// How the session is configured.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionConfig {
    /// Address to join.
    pub address: String,
    /// How many times to retry a dropped connection before giving up.
    pub max_reconnects: u32,
    /// Backoff base; doubles each attempt, capped.
    pub backoff_base: Duration,
    pub backoff_cap: Duration,
    /// How long to wait for a human after asking, before asking again.
    pub ask_repeat: Duration,
    /// How many times to ask before disconnecting.
    pub max_asks: u32,
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig {
            address: "localhost:25565".into(),
            max_reconnects: 5,
            backoff_base: Duration::from_secs(1),
            backoff_cap: Duration::from_secs(30),
            ask_repeat: Duration::from_secs(20),
            max_asks: 3,
        }
    }
}

/// Where the session is.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionState {
    Connecting,
    /// Connected, waiting for the world to be ready.
    Joining {
        info: JoinInfo,
    },
    /// Playing normally.
    InWorld,
    /// Found somewhere we cannot play; has asked a human and is waiting.
    AskingHuman {
        situation: Situation,
        asks: u32,
    },
    /// Dead, waiting to respawn.
    Respawning,
    /// Backing off before a reconnect.
    Backoff {
        attempt: u32,
        until: Instant,
    },
    /// Gave up.
    Ended(String),
}

impl SessionState {
    pub fn is_playing(&self) -> bool {
        matches!(self, SessionState::InWorld)
    }

    pub fn is_over(&self) -> bool {
        matches!(self, SessionState::Ended(_))
    }

    pub fn name(&self) -> &'static str {
        match self {
            SessionState::Connecting => "connecting",
            SessionState::Joining { .. } => "joining",
            SessionState::InWorld => "in_world",
            SessionState::AskingHuman { .. } => "asking_human",
            SessionState::Respawning => "respawning",
            SessionState::Backoff { .. } => "backoff",
            SessionState::Ended(_) => "ended",
        }
    }
}

/// Something the operator (or a log) wants to know about.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    Joined(JoinInfo),
    /// Sent to chat. `attempt` counts from 1.
    AskedForHelp {
        message: String,
        attempt: u32,
    },
    /// A human replied, so the agent can stop asking.
    HumanReplied {
        from: String,
        message: String,
    },
    Died,
    Respawned,
    Disconnected(String),
    Reconnecting {
        attempt: u32,
        after: Duration,
    },
    GaveUp(String),
}

/// One instruction back to the driver: what the gameplay loop should do this tick.
#[derive(Debug, Clone, PartialEq)]
pub enum Escalation {
    /// Play normally.
    Play,
    /// Do not play; the session is handling it.
    Hold,
    /// Stop entirely.
    Stop,
}

/// The session driver.
pub struct Session {
    config: SessionConfig,
    state: SessionState,
    /// Tick counter, so tests need no wall clock for the deterministic paths.
    tick: u64,
    /// When the agent last asked for help.
    last_ask: Option<Instant>,
    /// How many times help has been requested this session.
    asks: u32,
    /// Consecutive drops, for backoff.
    drops: u32,
    pub events: Vec<SessionEvent>,
}

impl Session {
    pub fn new(config: SessionConfig) -> Self {
        Session {
            config,
            state: SessionState::Connecting,
            tick: 0,
            last_ask: None,
            asks: 0,
            drops: 0,
            events: Vec::new(),
        }
    }

    pub fn state(&self) -> &SessionState {
        &self.state
    }

    pub fn config(&self) -> &SessionConfig {
        &self.config
    }

    /// Connect once and enter the joining state.
    pub fn connect(&mut self, t: &mut dyn Transport) -> JoinInfo {
        let info = t.connect();
        self.events.push(SessionEvent::Joined(info.clone()));
        if info.accepted {
            self.drops = 0;
            self.state = SessionState::Joining { info: info.clone() };
        } else {
            self.state = SessionState::Ended(format!("rejected: {:?}", info.world));
            self.events.push(SessionEvent::GaveUp("rejected".into()));
        }
        info
    }

    /// Handle one incoming frame. Returns what the gameplay loop should do.
    pub fn on_frame(&mut self, frame: Frame) -> Escalation {
        match frame {
            Frame::Disconnected(why) => {
                self.on_drop(why);
                Escalation::Hold
            }
            Frame::Died => {
                if self.state.is_playing() {
                    self.state = SessionState::Respawning;
                    self.events.push(SessionEvent::Died);
                }
                Escalation::Hold
            }
            Frame::Teleported(_) => {
                // A warp is normal (respawn, portal). The *brain* notices repeated
                // warps via its own situation watcher, which is where the judgement
                // belongs; the session just keeps playing.
                Escalation::self_play(&self.state)
            }
            Frame::Chat { from, message } => {
                // Any human speech resolves the "waiting for help" state. We cannot
                // understand it, and we do not need to: a reply means someone is
                // there, which is the condition we were waiting on.
                if matches!(self.state, SessionState::AskingHuman { .. }) {
                    self.events.push(SessionEvent::HumanReplied {
                        from: from.clone(),
                        message: message.clone(),
                    });
                    self.state = SessionState::InWorld;
                }
                Escalation::self_play(&self.state)
            }
            Frame::Player(p) => self.on_player(p),
            Frame::Idle => {
                self.tick += 1;
                Escalation::self_play(&self.state)
            }
        }
    }

    /// After a successful join the world is ready: start playing.
    pub fn world_ready(&mut self) {
        if matches!(self.state, SessionState::Joining { .. }) {
            self.state = SessionState::InWorld;
        }
    }

    fn on_player(&mut self, p: PlayerState) -> Escalation {
        match &self.state {
            SessionState::Respawning => {
                // Respawn: a player with health again is alive and playing.
                if !p.dead && p.health > 0.0 {
                    self.state = SessionState::InWorld;
                    self.events.push(SessionEvent::Respawned);
                    Escalation::Play
                } else {
                    Escalation::Hold
                }
            }
            SessionState::Joining { .. } => {
                self.world_ready();
                Escalation::Play
            }
            _ => Escalation::self_play(&self.state),
        }
    }

    /// The agent's own situation check fired. Ask a human, but not endlessly.
    ///
    /// Returns the chat line to send, if it is time to send one.
    pub fn escalate(&mut self, situation: Situation, now: Instant) -> Option<String> {
        if !situation.needs_help() {
            if matches!(self.state, SessionState::AskingHuman { .. }) {
                self.state = SessionState::InWorld;
            }
            return None;
        }
        let asks = self.asks;
        if asks >= self.config.max_asks {
            self.state = SessionState::Ended(format!("no help after {asks} requests: {situation}"));
            self.events
                .push(SessionEvent::GaveUp(situation.to_string()));
            return None;
        }
        // Rate-limit: ask, then wait.
        if let Some(last) = self.last_ask {
            if now.duration_since(last) < self.config.ask_repeat {
                // Still waiting; hold position but do not repeat.
                self.state = SessionState::AskingHuman { situation, asks };
                return None;
            }
        }
        let message = situation.request().unwrap_or("I need help").to_string();
        let attempt = asks + 1;
        self.asks = attempt;
        self.state = SessionState::AskingHuman {
            situation,
            asks: attempt,
        };
        self.last_ask = Some(now);
        self.events.push(SessionEvent::AskedForHelp {
            message: message.clone(),
            attempt,
        });
        Some(message)
    }

    fn on_drop(&mut self, why: String) {
        self.drops += 1;
        self.events.push(SessionEvent::Disconnected(why.clone()));
        if self.drops > self.config.max_reconnects {
            self.state = SessionState::Ended(format!("dropped {why}"));
            self.events.push(SessionEvent::GaveUp(why));
            return;
        }
        // Exponential backoff, capped.
        let mut after = self.config.backoff_base;
        for _ in 1..self.drops {
            after = (after * 2).min(self.config.backoff_cap);
        }
        let wait = after.min(self.config.backoff_cap);
        self.state = SessionState::Backoff {
            attempt: self.drops,
            until: Instant::now() + wait,
        };
        self.events.push(SessionEvent::Reconnecting {
            attempt: self.drops,
            after: wait,
        });
    }

    /// Should the driver reconnect now?
    pub fn should_reconnect(&self, now: Instant) -> bool {
        matches!(self.state, SessionState::Backoff { until, .. } if now >= until)
    }

    /// How long the current backoff still has to run.
    pub fn backoff_remaining(&self, now: Instant) -> Option<Duration> {
        match self.state {
            SessionState::Backoff { until, .. } => Some(until.saturating_duration_since(now)),
            _ => None,
        }
    }

    /// Turn a would-be message into a chat input, if one should be sent.
    pub fn chat_input(
        session: &mut Session,
        situation: Situation,
        now: Instant,
    ) -> Option<ClientInput> {
        session.escalate(situation, now).map(|message| ClientInput {
            chat: Some(message),
            ..Default::default()
        })
    }

    pub fn events_since(&self, n: usize) -> &[SessionEvent] {
        &self.events[n.min(self.events.len())..]
    }
}

impl Escalation {
    fn self_play(state: &SessionState) -> Escalation {
        if state.is_playing() {
            Escalation::Play
        } else if state.is_over() {
            Escalation::Stop
        } else {
            Escalation::Hold
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{FakeTransport, JoinInfo};

    fn session() -> Session {
        Session::new(SessionConfig {
            address: "mc.example.net:25565".into(),
            ..Default::default()
        })
    }

    fn transport() -> FakeTransport {
        let mut t = FakeTransport::new(JoinInfo::accepted("mc.example.net:25565", "world"));
        t.fill(-3, 3, 63, "stone");
        t
    }

    #[test]
    fn a_successful_join_starts_playing() {
        let mut s = session();
        let mut t = transport();
        let info = s.connect(&mut t);
        assert!(info.accepted);
        assert_eq!(s.state().name(), "joining");
        // The world becomes ready.
        assert_eq!(
            s.on_frame(Frame::Player(PlayerState::default())),
            Escalation::Play
        );
        assert!(s.state().is_playing());
    }

    #[test]
    fn a_rejected_join_ends_the_session() {
        let mut s = session();
        let mut t = FakeTransport::new(JoinInfo::rejected("mc.example.net:25565", "whitelist"));
        s.connect(&mut t);
        assert!(s.state().is_over());
        assert!(matches!(s.events.last(), Some(SessionEvent::GaveUp(_))));
    }

    #[test]
    fn a_drop_backs_off_and_then_reconnects() {
        let mut s = session();
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Player(PlayerState::default()));
        assert!(s.state().is_playing());

        assert_eq!(
            s.on_frame(Frame::Disconnected("timeout".into())),
            Escalation::Hold
        );
        assert_eq!(s.state().name(), "backoff");
        // First backoff is the base interval.
        let now = Instant::now();
        let remaining = s.backoff_remaining(now).unwrap();
        assert!(remaining <= Duration::from_secs(1));

        // Not yet at the deadline.
        assert!(!s.should_reconnect(now));
        // After it.
        assert!(s.should_reconnect(now + Duration::from_secs(2)));
    }

    #[test]
    fn backoff_doubles_and_is_capped() {
        let mut s = session();
        let mut t = transport();
        s.connect(&mut t);
        let mut waits = Vec::new();
        for _ in 0..4 {
            s.on_frame(Frame::Disconnected("x".into()));
            waits.push(match s.state() {
                SessionState::Backoff { until, .. } => {
                    until.saturating_duration_since(Instant::now())
                }
                _ => panic!("not backing off"),
            });
        }
        // 1s, 2s, 4s, 8s — and never above the cap.
        assert!(waits[0] < waits[1] && waits[1] < waits[2], "{waits:?}");
        assert!(*waits.iter().max().unwrap() <= s.config().backoff_cap);
    }

    #[test]
    fn too_many_drops_ends_the_session() {
        let mut s = Session::new(SessionConfig {
            max_reconnects: 2,
            ..Default::default()
        });
        let mut t = transport();
        s.connect(&mut t);
        for _ in 0..3 {
            s.on_frame(Frame::Disconnected("x".into()));
        }
        assert!(s.state().is_over());
        assert!(matches!(s.events.last(), Some(SessionEvent::GaveUp(_))));
    }

    #[test]
    fn death_stops_play_and_respawn_resumes_it() {
        let mut s = session();
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Player(PlayerState::default()));
        assert_eq!(s.on_frame(Frame::Died), Escalation::Hold);
        assert_eq!(s.state().name(), "respawning");

        let mut dead = PlayerState::default();
        dead.dead = true;
        dead.health = 0.0;
        assert_eq!(s.on_frame(Frame::Player(dead)), Escalation::Hold);

        let alive = PlayerState {
            health: 20.0,
            dead: false,
            ..PlayerState::default()
        };
        assert_eq!(s.on_frame(Frame::Player(alive)), Escalation::Play);
        assert!(s.state().is_playing());
        assert!(s.events.contains(&SessionEvent::Respawned));
    }

    #[test]
    fn a_lobby_makes_the_session_ask_exactly_once_then_wait() {
        let mut s = session();
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Player(PlayerState::default()));

        let now = Instant::now();
        let msg = s.escalate(Situation::ArtificialTerrain, now);
        assert!(msg.is_some());
        assert!(msg.unwrap().contains("lobby"));
        assert_eq!(s.state().name(), "asking_human");

        // Immediately again: no repeat.
        assert_eq!(
            s.escalate(Situation::ArtificialTerrain, now + Duration::from_secs(1)),
            None
        );

        // After the repeat interval: ask again.
        let later = now + s.config().ask_repeat + Duration::from_secs(1);
        assert!(s.escalate(Situation::ArtificialTerrain, later).is_some());
    }

    #[test]
    fn a_human_reply_resumes_play() {
        let mut s = session();
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Player(PlayerState::default()));
        s.escalate(Situation::ArtificialTerrain, Instant::now());
        assert_eq!(s.state().name(), "asking_human");

        let e = s.on_frame(Frame::Chat {
            from: "helper".into(),
            message: "use /survival".into(),
        });
        assert_eq!(e, Escalation::Play);
        assert!(s.state().is_playing());
        assert!(s
            .events
            .iter()
            .any(|ev| matches!(ev, SessionEvent::HumanReplied { .. })));
    }

    #[test]
    fn asking_too_many_times_gives_up_rather_than_spamming() {
        let mut s = Session::new(SessionConfig {
            max_asks: 2,
            ask_repeat: Duration::from_millis(1),
            ..Default::default()
        });
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Player(PlayerState::default()));

        let mut now = Instant::now();
        let mut asked = 0;
        for _ in 0..5 {
            if s.escalate(Situation::ArtificialTerrain, now).is_some() {
                asked += 1;
            }
            now += Duration::from_millis(10);
        }
        assert_eq!(asked, 2, "asked {asked} times, expected exactly max_asks");
        assert!(s.state().is_over(), "should have given up");
    }

    #[test]
    fn the_situation_clearing_resumes_play_without_a_reply() {
        // If the agent can play again, it does not need the human.
        let mut s = session();
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Player(PlayerState::default()));
        s.escalate(Situation::Stalled, Instant::now());
        assert_eq!(s.state().name(), "asking_human");
        assert_eq!(s.escalate(Situation::Normal, Instant::now()), None);
        assert!(s.state().is_playing());
    }

    #[test]
    fn a_teleport_does_not_stop_play() {
        // Warps are normal; only the brain's repeated-warp watcher reacts to them.
        let mut s = session();
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Player(PlayerState::default()));
        let e = s.on_frame(Frame::Teleported(mc_types::Vec3::new(100.0, 64.0, 100.0)));
        assert_eq!(e, Escalation::Play);
    }

    #[test]
    fn chat_input_is_a_default_input_carrying_the_message() {
        let mut s = session();
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Player(PlayerState::default()));
        let input =
            Session::chat_input(&mut s, Situation::NoBuildPermission, Instant::now()).unwrap();
        assert!(input.chat.unwrap().contains("adventure"));
        assert!(!input.forward && !input.use_item, "chat must not also act");
    }

    #[test]
    fn an_ended_session_stops_the_loop() {
        let mut s = Session::new(SessionConfig {
            max_reconnects: 0,
            ..Default::default()
        });
        let mut t = transport();
        s.connect(&mut t);
        s.on_frame(Frame::Disconnected("x".into()));
        assert_eq!(s.on_frame(Frame::Idle), Escalation::Stop);
    }
}
