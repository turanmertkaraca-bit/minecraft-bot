//! A whole session, driven through the public API the way a real client would run
//! it: connect, poll frames, play, hit a lobby, ask, get help, resume.
//!
//! These use only the fake transport, because the environment this was built in has
//! no network. What they prove is the *session logic* — the part that decides
//! whether the bot is allowed to play and what to say when it is not.

use mc_brain::Situation;
use mcbot_client::adapter::to_input;
use mcbot_client::session::{Escalation, Session, SessionConfig, SessionEvent, SessionState};
use mcbot_client::transport::{ClientInput, FakeTransport, Frame, JoinInfo, PlayerState};
use std::time::{Duration, Instant};

fn fake() -> FakeTransport {
    let mut t = FakeTransport::new(JoinInfo::accepted("hub.example.net:25565", "lobby"));
    t.fill(-4, 4, 63, "smooth_quartz");
    t
}

#[test]
fn a_full_session_join_play_lobby_ask_reply_resume() {
    let mut cfg = SessionConfig::default();
    cfg.address = "hub.example.net:25565".into();
    cfg.ask_repeat = Duration::from_secs(5);
    let mut s = Session::new(cfg);
    let mut t = fake();

    // Join.
    let info = s.connect(&mut t);
    assert!(info.accepted);
    assert_eq!(
        s.on_frame(Frame::Player(PlayerState::default())),
        Escalation::Play
    );
    assert!(s.state().is_playing());

    // Somebody says hello; we keep playing.
    assert_eq!(
        s.on_frame(Frame::Chat {
            from: "x".into(),
            message: "yo".into()
        }),
        Escalation::Play
    );

    // The brain's situation watcher reports a lobby.
    let now = Instant::now();
    let chat = Session::chat_input(&mut s, Situation::ArtificialTerrain, now).unwrap();
    assert!(chat.chat.as_deref().unwrap().contains("lobby"));
    assert_eq!(s.state().name(), "asking_human");

    // While asking, the loop is told to hold, not play.
    assert_eq!(s.on_frame(Frame::Idle), Escalation::Hold);

    // A human replies with directions.
    let e = s.on_frame(Frame::Chat {
        from: "helper".into(),
        message: "do /survival to leave the hub".into(),
    });
    assert_eq!(e, Escalation::Play);
    assert!(s.state().is_playing());

    // And the session logged the whole arc.
    assert!(s
        .events
        .iter()
        .any(|e| matches!(e, SessionEvent::Joined(_))));
    assert!(s
        .events
        .iter()
        .any(|e| matches!(e, SessionEvent::AskedForHelp { .. })));
    assert!(s
        .events
        .iter()
        .any(|e| matches!(e, SessionEvent::HumanReplied { .. })));
}

#[test]
fn a_dropped_connection_is_retried_with_backoff_not_a_hot_loop() {
    let mut s = Session::new(SessionConfig::default());
    let mut t = fake();
    s.connect(&mut t);
    s.on_frame(Frame::Player(PlayerState::default()));

    s.on_frame(Frame::Disconnected("connection reset".into()));
    assert_eq!(s.state().name(), "backoff");
    let now = Instant::now();
    assert!(!s.should_reconnect(now), "must not reconnect instantly");
    assert!(s.should_reconnect(now + Duration::from_secs(2)));
    assert!(matches!(
        s.events.last(),
        Some(SessionEvent::Reconnecting { attempt: 1, .. })
    ));
}

#[test]
fn a_motor_output_becomes_a_network_input() {
    use mc_body::{Input, Key, MotorOutput};
    use mc_types::Angle;
    let out = MotorOutput {
        input: Input {
            keys: vec![Key::Forward, Key::Jump],
            use_item: false,
            attack: false,
        },
        angle: Angle::new(90.0, -5.0),
        break_target: None,
        place_target: None,
        place_item: None,
        tick: 3,
    };
    let input = to_input(&out);
    // The angle the body produced is the angle we send — same lattice, no rework.
    assert_eq!(input.yaw, 90.0);
    assert!(input.forward && input.jump);
}

#[test]
fn asking_for_help_never_spams_chat() {
    // A bot that repeats its request every tick is the behaviour you notice.
    let mut cfg = SessionConfig::default();
    cfg.ask_repeat = Duration::from_secs(30);
    cfg.max_asks = 3;
    let mut s = Session::new(cfg);
    let mut t = fake();
    s.connect(&mut t);
    s.on_frame(Frame::Player(PlayerState::default()));

    let base = Instant::now();
    let mut sent = 0;
    for i in 0..2000 {
        // Two thousand ticks of being stuck in a lobby.
        let now = base + Duration::from_millis(i * 50);
        if s.escalate(Situation::ArtificialTerrain, now).is_some() {
            sent += 1;
        }
    }
    assert!(sent <= 3, "sent {sent} chat lines");
    assert!(
        matches!(s.state(), SessionState::Ended(_)),
        "should have given up"
    );
}

#[test]
fn death_and_respawn_is_handled_without_losing_the_session() {
    let mut s = Session::new(SessionConfig::default());
    let mut t = fake();
    s.connect(&mut t);
    s.on_frame(Frame::Player(PlayerState::default()));

    assert_eq!(s.on_frame(Frame::Died), Escalation::Hold);
    assert_eq!(
        s.on_frame(Frame::Player(PlayerState {
            dead: true,
            health: 0.0,
            ..PlayerState::default()
        })),
        Escalation::Hold
    );
    assert_eq!(
        s.on_frame(Frame::Player(PlayerState {
            health: 20.0,
            dead: false,
            ..PlayerState::default()
        })),
        Escalation::Play
    );
    assert!(s.state().is_playing());
}

#[test]
fn chat_input_carries_nothing_but_chat() {
    // The help request must not also swing or move: a chat line that walks is a bug.
    let c: ClientInput = mcbot_client::adapter::chat_input("help");
    assert!(mcbot_client::adapter::is_chat_only(&c));
    assert!(!c.forward && !c.attack && !c.use_item);
}
