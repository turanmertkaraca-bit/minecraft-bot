//! Walking that anticipates corners.
//!
//! Three details here are load-bearing, and all three were bugs in the first build:
//!
//! 1. **The look target is computed on the horizontal plane, then raised to eye
//!    height.** (FINDINGS #7.) Aiming at a point on the path at *foot* level means
//!    aiming ~45°–70° downward, because the eye is 1.62 blocks up. The agent then
//!    walks staring at the floor, and with a downward look vector "forward" drives
//!    it into terrain.
//! 2. **Stuck detection works from the very first tick.** (FINDINGS #8.) The
//!    original only counted stalls once `waypoint > 0`, so an agent blocked before
//!    its first waypoint — the commonest freeze — never reported stuck.
//! 3. **Waypoints are advanced with slack.** A player cuts corners; a bot that
//!    walks exactly through every waypoint traces suspiciously straight lines
//!    (tellcheck B9).
//!
//! The walker does not know about the world: it follows the path it is given and
//! reports "stuck" so the caller can replan. That keeps it testable and keeps the
//! terrain knowledge where it belongs.

use mc_types::Vec3;

use crate::profile::WalkProfile;
use crate::rng::Rng;

/// Vanilla player eye height above the feet.
pub const EYE_HEIGHT: f64 = 1.62;

/// A control input for one tick.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Input {
    pub keys: Vec<Key>,
    pub use_item: bool,
    pub attack: bool,
}

impl Input {
    pub fn is_idle(&self) -> bool {
        self.keys.is_empty() && !self.use_item && !self.attack
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Forward,
    Back,
    Left,
    Right,
    Jump,
    Sneak,
    Sprint,
}

/// The walker's output for one tick.
#[derive(Debug, Clone, PartialEq)]
pub struct WalkOutput {
    pub input: Input,
    /// Where the head should point. Always near eye height, always ahead.
    pub look_at: Vec3,
    /// Reached the end of the path.
    pub arrived: bool,
    /// Has not moved for long enough to be a problem.
    pub stuck: bool,
}

/// Follows a path of waypoints with human-ish slack, wobble and pauses.
#[derive(Debug, Clone)]
pub struct Walker {
    profile: WalkProfile,
    /// Index of the waypoint being approached.
    waypoint: usize,
    /// Ticks to stand still for (look-around pause).
    pause_ticks: u32,
    /// Current lateral offset, a decaying random walk.
    wobble: Vec3,
    /// Consecutive ticks without meaningful movement.
    stuck_ticks: u32,
    /// Position at the previous tick. `None` on the first tick, so the first tick
    /// can never count as a stall (FINDINGS #8).
    last_pos: Option<Vec3>,
    /// Whether we have decided to sprint on this stretch.
    sprinting: bool,
}

impl Default for Walker {
    fn default() -> Self {
        Walker::new(WalkProfile::default())
    }
}

impl Walker {
    pub fn new(profile: WalkProfile) -> Self {
        Walker {
            profile,
            waypoint: 0,
            pause_ticks: 0,
            wobble: Vec3::ZERO,
            stuck_ticks: 0,
            last_pos: None,
            sprinting: false,
        }
    }

    pub fn waypoint(&self) -> usize {
        self.waypoint
    }

    pub fn reset(&mut self) {
        *self = Walker::new(self.profile);
    }

    /// How long a position must not change before we call it stuck: 2 seconds.
    fn stuck_threshold(&self, tick_rate: u32) -> u32 {
        2 * tick_rate.max(1)
    }

    /// Advance one tick along `path`.
    pub fn tick(&mut self, pos: Vec3, path: &[Vec3], rng: &mut Rng, tick_rate: u32) -> WalkOutput {
        // --- Stuck detection, from the very first tick (FINDINGS #8). ---
        let moved = match self.last_pos {
            Some(prev) => pos.distance_to(prev),
            // First tick: no baseline yet, so it cannot be a stall.
            None => f64::INFINITY,
        };
        self.last_pos = Some(pos);
        if moved < 0.005 {
            self.stuck_ticks += 1;
        } else {
            self.stuck_ticks = 0;
        }
        let stuck = self.stuck_ticks >= self.stuck_threshold(tick_rate);

        if path.is_empty() || self.waypoint >= path.len() {
            return WalkOutput {
                input: Input::default(),
                look_at: eye_ahead(pos, pos),
                arrived: true,
                stuck,
            };
        }

        // --- Waypoint advance with slack: cut corners like a person. ---
        let horiz_slack = self.profile.waypoint_slack.max(0.25);
        let goal = path[self.waypoint];
        let flat_dist = Vec3::new(pos.x, 0.0, pos.z).distance_to(Vec3::new(goal.x, 0.0, goal.z));
        if flat_dist <= horiz_slack && (pos.y - goal.y).abs() <= 1.2 {
            self.waypoint += 1;
            self.wobble = Vec3::ZERO;
            // Maybe stop to look around at the corner.
            if rng.chance(self.profile.look_around_chance) {
                self.pause_ticks =
                    (mc_types::ms_to_ticks(rng.range_f64(400.0, 1200.0), tick_rate.max(1)).round()
                        as u32)
                        .max(1);
            }
        }

        if self.waypoint >= path.len() {
            return WalkOutput {
                input: Input::default(),
                look_at: eye_ahead(pos, pos),
                arrived: true,
                stuck,
            };
        }

        let goal = path[self.waypoint];

        // Pausing to look around.
        if self.pause_ticks > 0 {
            self.pause_ticks -= 1;
            return WalkOutput {
                input: Input::default(),
                look_at: eye_ahead(pos, goal),
                arrived: false,
                stuck,
            };
        }

        // --- Wobble: a decaying random walk, clamped to the profile amplitude. ---
        self.wobble = Vec3::new(
            (self.wobble.x * 0.9 + rng.range_f64(-1.0, 1.0) * 0.02).clamp(-1.0, 1.0),
            0.0,
            (self.wobble.z * 0.9 + rng.range_f64(-1.0, 1.0) * 0.02).clamp(-1.0, 1.0),
        );
        let offset = self.wobble.scale(self.profile.wobble);

        // --- Choose keys to close the horizontal gap. ---
        let mut keys = Vec::new();
        // Vanilla: yaw 0 faces +Z. Convert the desired direction into a yaw and
        // compare with the *look* direction, which the body sets separately; here
        // we only need "which way is the target relative to +Z".
        let dir_yaw = yaw_to_point(pos, goal);

        // Simplify: the body always faces the look target, so "forward" is the
        // look direction. We express the movement as forward/back plus strafe by
        // decomposing in a frame where forward = +Z. In the simulator the player
        // moves along its yaw, so this decomposition is exact.
        let (fwd, side) = decompose(pos, goal, dir_yaw);
        let deadzone = 0.15;
        if fwd > deadzone {
            keys.push(Key::Forward);
        } else if fwd < -deadzone {
            keys.push(Key::Back);
        }
        if side > deadzone {
            keys.push(Key::Left);
        } else if side < -deadzone {
            keys.push(Key::Right);
        }

        // Sprint decision, once per stretch.
        if self.waypoint == 0 || rng.chance(0.02) {
            self.sprinting = rng.chance(self.profile.sprint_chance);
        }
        if self.sprinting && fwd > 0.5 {
            keys.push(Key::Sprint);
        }
        // Occasional hop.
        if rng.chance(self.profile.jump_chance) {
            keys.push(Key::Jump);
        }

        // --- Look target: horizontal, then raised to eye height (FINDINGS #7).
        // The wobble is applied laterally here, so it survives waypoint spacing. ---
        let look_at = eye_ahead_wobbled(pos, goal, offset.x + offset.z * 0.5);

        WalkOutput {
            input: Input {
                keys,
                use_item: false,
                attack: false,
            },
            look_at,
            arrived: false,
            stuck,
        }
    }
}

/// Yaw that faces from `from` to `to`, ignoring pitch.
fn yaw_to_point(from: Vec3, to: Vec3) -> f32 {
    mc_types::yaw_to(from, to)
}

/// Decompose the target direction into "forward along the facing direction" and
/// "lateral" components, in blocks.
fn decompose(from: Vec3, to: Vec3, facing_yaw: f32) -> (f64, f64) {
    let d = Vec3::new(to.x - from.x, 0.0, to.z - from.z);
    let yaw = (facing_yaw as f64).to_radians();
    // Vanilla forward for yaw θ is (-sin θ, 0, cos θ); right is (cos θ, 0, sin θ).
    let forward = Vec3::new(-yaw.sin(), 0.0, yaw.cos());
    let right = Vec3::new(yaw.cos(), 0.0, yaw.sin());
    (d.dot(forward), d.dot(right))
}

/// The point to look at: ahead along the direction of travel, at eye height, plus
/// a lateral wobble.
///
/// This is FINDINGS #7 as a function. It never returns a point below eye level
/// unless the goal itself is below eye level, so walking never becomes a floor
/// stare.
///
/// **Why the look-ahead distance is fixed and the wobble is applied here.** An
/// earlier version normalised toward the goal and clamped the offset to the
/// *remaining* distance. With waypoints one block apart, every look target was
/// closer than the 1.5-block look-ahead, so the wobble term cancelled exactly:
/// the look direction had *zero* variance and the agent walked a perfectly
/// straight line — precisely the tell (B9) that wobble exists to avoid. Applying
/// the wobble laterally, at a fixed look-ahead, keeps it observable at any
/// waypoint spacing.
fn eye_ahead_wobbled(from: Vec3, toward: Vec3, lateral: f64) -> Vec3 {
    const LOOK_AHEAD: f64 = 2.0;
    let d = Vec3::new(toward.x - from.x, 0.0, toward.z - from.z);
    let len = d.horizontal_length();
    let eye_y = from.y + EYE_HEIGHT;
    let dir = if len < 1e-6 {
        // No direction to speak of: look ahead in +Z, still at eye height.
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        d.normalized()
    };
    // Left-hand perpendicular of the horizontal direction.
    let side = Vec3::new(-dir.z, 0.0, dir.x);
    let p = from + dir.scale(LOOK_AHEAD) + side.scale(lateral);
    Vec3::new(p.x, eye_y, p.z)
}

/// Compatibility helper: look ahead with no lateral wobble.
fn eye_ahead(from: Vec3, toward: Vec3) -> Vec3 {
    eye_ahead_wobbled(from, toward, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_types::Angle;

    fn straight_path(n: usize) -> Vec<Vec3> {
        (1..=n)
            .map(|i| Vec3::new(0.5, 64.0, 0.5 + i as f64))
            .collect()
    }

    /// A toy mover: advance along the look yaw by `speed` per tick, if forward.
    fn step_player(pos: Vec3, look: Vec3, input: &Input, speed: f64) -> Vec3 {
        let mut p = pos;
        let to = Vec3::new(look.x - pos.x, 0.0, look.z - pos.z).normalized();
        if input.keys.contains(&Key::Forward) {
            p = p + to.scale(speed);
        }
        if input.keys.contains(&Key::Back) {
            p = p - to.scale(speed);
        }
        p
    }

    #[test]
    fn reaches_the_end_of_a_straight_path() {
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(1);
        let path = straight_path(10);
        let mut pos = Vec3::new(0.5, 64.0, 0.5);
        let mut arrived = false;
        for _ in 0..400 {
            let out = w.tick(pos, &path, &mut rng, 20);
            if out.arrived {
                arrived = true;
                break;
            }
            pos = step_player(pos, out.look_at, &out.input, 0.2158);
        }
        assert!(arrived, "never arrived; at {pos:?}");
        assert!(pos.z > 10.0);
    }

    #[test]
    fn idle_ratio_is_low_while_walking() {
        // Not choppy: the agent should be pressing a movement key most ticks.
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(2);
        let path = straight_path(30);
        let mut pos = Vec3::new(0.5, 64.0, 0.5);
        let mut idle = 0;
        let mut total = 0;
        for _ in 0..300 {
            let out = w.tick(pos, &path, &mut rng, 20);
            if out.arrived {
                break;
            }
            total += 1;
            if out.input.is_idle() {
                idle += 1;
            }
            pos = step_player(pos, out.look_at, &out.input, 0.2158);
        }
        let ratio = idle as f64 / total as f64;
        assert!(ratio < 0.35, "idle ratio {ratio} — walking looks choppy");
    }

    #[test]
    fn no_single_idle_run_is_a_freeze() {
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(3);
        let path = straight_path(40);
        let mut pos = Vec3::new(0.5, 64.0, 0.5);
        let mut run = 0;
        let mut max_run = 0;
        for _ in 0..600 {
            let out = w.tick(pos, &path, &mut rng, 20);
            if out.arrived {
                break;
            }
            if out.input.is_idle() {
                run += 1;
                max_run = max_run.max(run);
            } else {
                run = 0;
            }
            pos = step_player(pos, out.look_at, &out.input, 0.2158);
        }
        // A look-around pause is 400–1200 ms = 8–24 ticks; allow headroom, but not
        // a 90-tick freeze.
        assert!(max_run <= 90, "idle for {max_run} consecutive ticks");
    }

    #[test]
    fn look_target_is_ahead_and_near_eye_height() {
        // FINDINGS #7, asserted directly.
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(4);
        let path = straight_path(20);
        let mut pos = Vec3::new(0.5, 64.0, 0.5);
        for _ in 0..200 {
            let out = w.tick(pos, &path, &mut rng, 20);
            if out.arrived {
                break;
            }
            let eye_y = pos.y + EYE_HEIGHT;
            let dy = (out.look_at.y - eye_y).abs();
            assert!(dy < 1.0, "look target {dy} blocks off eye height: {out:?}");
            let horizontal = Vec3::new(out.look_at.x - pos.x, 0.0, out.look_at.z - pos.z);
            assert!(
                horizontal.horizontal_length() > 0.01,
                "look target at own feet"
            );
            // And in the direction of travel (positive z here).
            assert!(horizontal.z > 0.0, "look target is behind: {out:?}");
            pos = step_player(pos, out.look_at, &out.input, 0.2158);
        }
    }

    #[test]
    fn walking_pitch_stays_shallow() {
        // The actual symptom of FINDINGS #7 was a steep downward pitch.
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(5);
        let path = straight_path(20);
        let mut pos = Vec3::new(0.5, 64.0, 0.5);
        for _ in 0..200 {
            let out = w.tick(pos, &path, &mut rng, 20);
            if out.arrived {
                break;
            }
            let a = Angle::looking_at(pos + Vec3::new(0.0, EYE_HEIGHT, 0.0), out.look_at);
            assert!(
                a.pitch().abs() < 15.0,
                "walking pitch {} is a floor-stare",
                a.pitch()
            );
            pos = step_player(pos, out.look_at, &out.input, 0.2158);
        }
    }

    #[test]
    fn stuck_is_reported_when_the_position_never_changes() {
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(6);
        let path = straight_path(5);
        let pos = Vec3::new(0.5, 64.0, 0.5);
        let mut stuck_at = None;
        for i in 0..100 {
            let out = w.tick(pos, &path, &mut rng, 20); // never move
            if out.stuck {
                stuck_at = Some(i);
                break;
            }
        }
        let at = stuck_at.expect("never reported stuck");
        assert!(
            (38..=45).contains(&at),
            "stuck after {at} ticks, expected ~40"
        );
    }

    #[test]
    fn stuck_detection_works_before_the_first_waypoint() {
        // FINDINGS #8: this is the case the original missed.
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(7);
        let path = straight_path(5);
        let pos = Vec3::new(0.5, 64.0, 0.5);
        let mut stuck = false;
        for _ in 0..60 {
            if w.tick(pos, &path, &mut rng, 20).stuck {
                stuck = true;
                break;
            }
        }
        assert!(stuck);
        assert_eq!(w.waypoint(), 0, "the stall happened before any waypoint");
    }

    #[test]
    fn first_tick_never_counts_as_a_stall() {
        // last_pos is None on the first tick, so a fresh walker cannot be stuck.
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(8);
        let path = straight_path(5);
        let out = w.tick(Vec3::new(0.5, 64.0, 0.5), &path, &mut rng, 20);
        assert!(!out.stuck);
    }

    #[test]
    fn stuck_threshold_is_two_seconds() {
        let w = Walker::default();
        assert_eq!(w.stuck_threshold(20), 40);
        assert_eq!(w.stuck_threshold(80), 160);
        // ...which is the same wall-clock duration at any tick rate.
        assert_eq!(
            w.stuck_threshold(20) as f64 / 20.0,
            w.stuck_threshold(80) as f64 / 80.0
        );
    }

    #[test]
    fn empty_path_arrives_immediately() {
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(9);
        let out = w.tick(Vec3::new(0.5, 64.0, 0.5), &[], &mut rng, 20);
        assert!(out.arrived);
        assert!(out.input.is_idle());
    }

    #[test]
    fn waypoint_slack_cuts_the_corner() {
        // Arriving within slack counts, so the agent does not have to stand on the
        // exact point.
        let mut w = Walker::new(WalkProfile {
            waypoint_slack: 0.35,
            ..Default::default()
        });
        let mut rng = Rng::from_seed(10);
        let path = vec![Vec3::new(0.5, 64.0, 1.0), Vec3::new(0.5, 64.0, 5.0)];
        // Stand 0.3 blocks short of the first waypoint.
        let out = w.tick(Vec3::new(0.5, 64.0, 0.7), &path, &mut rng, 20);
        assert_eq!(w.waypoint(), 1, "should have accepted the near-miss");
        assert!(out.input.keys.contains(&Key::Forward));
    }

    #[test]
    fn wobble_is_present_but_bounded() {
        // B9: perfectly straight paths are a tell.
        let mut w = Walker::default();
        let mut rng = Rng::from_seed(11);
        let path = straight_path(50);
        let mut pos = Vec3::new(0.5, 64.0, 0.5);
        let mut xs = Vec::new();
        for _ in 0..300 {
            let out = w.tick(pos, &path, &mut rng, 20);
            if out.arrived {
                break;
            }
            xs.push(out.look_at.x);
            pos = step_player(pos, out.look_at, &out.input, 0.2158);
        }
        let mean = xs.iter().sum::<f64>() / xs.len() as f64;
        let var = xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / xs.len() as f64;
        assert!(
            var > 1e-9,
            "heading has zero variance — suspiciously straight"
        );
        assert!(
            xs.iter().all(|x| (x - 0.5).abs() < 1.0),
            "wobble escaped its bound"
        );
    }

    #[test]
    fn deterministic_for_a_given_seed() {
        let run = |seed| {
            let mut w = Walker::default();
            let mut rng = Rng::from_seed(seed);
            let path = straight_path(10);
            let mut pos = Vec3::new(0.5, 64.0, 0.5);
            let mut trace = Vec::new();
            for _ in 0..100 {
                let out = w.tick(pos, &path, &mut rng, 20);
                trace.push(out.clone());
                if out.arrived {
                    break;
                }
                pos = step_player(pos, out.look_at, &out.input, 0.2158);
            }
            trace
        };
        assert_eq!(run(3), run(3));
    }
}
