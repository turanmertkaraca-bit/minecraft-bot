//! The executor: turn an [`Intent`] into [`MotorOutput`] one tick at a time.
//!
//! # Why `begin` can say no
//!
//! `begin` runs the conformance pre-flight. If the intent is illegal it returns
//! `false` and the caller **must** report failure to the brain so it replans —
//! otherwise the agent retries the same impossible action forever, which is
//! exactly the FINDINGS #4 livelock (300+ identical "out of reach" violations).
//!
//! # Re-validation every tick
//!
//! Reach changes as the player drifts, so a dig that was legal when it started can
//! become illegal mid-swing. `tick` therefore re-runs `check_dig` continuously and
//! aborts if it fails, rather than trusting the initial decision.
//!
//! # Reaction delay
//!
//! `begin` samples a reaction delay and the body idles until it expires. This is
//! what makes "zero reaction time" (tellcheck B8) impossible: no intent can produce
//! an action in the same tick it was decided.

use mc_belief::{Belief, BlockPos};
use mc_brain::Intent;
use mc_conformance::{Conformance, Violation};
use mc_types::{Angle, ItemId, MouseLattice, Vec3};

use crate::aim::AimController;
use crate::profile::HumanProfile;
use crate::rng::Rng;
use crate::walk::{Input, Key, WalkOutput, Walker, EYE_HEIGHT};

/// What the executor is doing right now.
#[derive(Debug, Clone, PartialEq)]
pub enum Activity {
    Idle,
    Walking,
    Aiming,
    Digging { progress_ticks: u32, needed: u32 },
    Placing,
    Crafting { ticks_left: u32 },
    Smelting { ticks_left: u32 },
    Eating { ticks_left: u32 },
    Attacking,
    Done,
    Failed(String),
}

impl Activity {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Activity::Done | Activity::Failed(_))
    }
}

/// The executor's report for one tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub activity: Activity,
    pub finished: bool,
    pub failed: bool,
    pub note: String,
}

impl Status {
    fn running(activity: Activity, note: impl Into<String>) -> Self {
        Status {
            activity,
            finished: false,
            failed: false,
            note: note.into(),
        }
    }
    /// The intent could not proceed, but nothing illegal happened. A stall is a
    /// planning failure, not a rule breach, and conflating the two makes
    /// "zero conformance violations" meaningless.
    fn stalled(note: impl Into<String>) -> Self {
        Status {
            activity: Activity::Done,
            finished: true,
            failed: false,
            note: note.into(),
        }
    }
    fn done(note: impl Into<String>) -> Self {
        Status {
            activity: Activity::Done,
            finished: true,
            failed: false,
            note: note.into(),
        }
    }
    fn failed(v: &Violation) -> Self {
        Status {
            activity: Activity::Failed(v.to_string()),
            finished: false,
            failed: true,
            note: v.to_string(),
        }
    }
}

/// Exactly what the physical player is told to do this tick.
#[derive(Debug, Clone, PartialEq)]
pub struct MotorOutput {
    pub input: Input,
    /// Absolute look angle. On the mouse lattice, always.
    pub angle: Angle,
    pub break_target: Option<BlockPos>,
    pub place_target: Option<BlockPos>,
    pub place_item: Option<ItemId>,
    /// The tick this output belongs to.
    pub tick: u64,
}

impl MotorOutput {
    pub fn idle(angle: Angle, tick: u64) -> Self {
        MotorOutput {
            input: Input::default(),
            angle,
            break_target: None,
            place_target: None,
            place_item: None,
            tick,
        }
    }

    pub fn is_idle(&self) -> bool {
        self.input.is_idle() && self.break_target.is_none() && self.place_target.is_none()
    }
}

/// Per-intent execution state.
#[derive(Debug, Clone)]
enum Exec {
    Idle {
        left: u32,
    },
    Walk {
        path: Vec<Vec3>,
    },
    Dig {
        target: BlockPos,
        progress: u32,
        needed: u32,
        aimed: bool,
    },
    Place {
        target: BlockPos,
        item: ItemId,
    },
    Timed {
        kind: TimedKind,
        left: u32,
        note: String,
    },
    Attack {
        entity_id: u32,
        /// Ticks left before the next swing is allowed (version cooldown + human
        /// lateness).
        cooldown_left: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimedKind {
    Craft,
    Smelt,
    Eat,
}

/// The motor layer.
pub struct Body {
    /// Which Minecraft release we are on: it decides the attack cooldown.
    version: mc_knowledge::Version,
    conformance: Conformance,
    profile: HumanProfile,
    aim: AimController,
    walker: Walker,
    /// The current intent and its state, if any.
    current: Option<(Intent, Exec)>,
    /// Reaction delay, in ticks, consumed before any action.
    reaction_left: u32,
}

impl Body {
    pub fn new(lattice: MouseLattice, profile: HumanProfile) -> Self {
        Body {
            version: mc_knowledge::Version::Latest,
            conformance: Conformance::strict(),
            profile,
            aim: AimController::new(Angle::default(), lattice, profile.aim),
            walker: Walker::new(profile.walk),
            current: None,
            reaction_left: 0,
        }
    }

    pub fn with_version(mut self, version: mc_knowledge::Version) -> Self {
        self.version = version;
        self
    }

    pub fn version(&self) -> mc_knowledge::Version {
        self.version
    }

    pub fn conformance(&self) -> &Conformance {
        &self.conformance
    }

    pub fn conformance_mut(&mut self) -> &mut Conformance {
        &mut self.conformance
    }

    pub fn profile(&self) -> &HumanProfile {
        &self.profile
    }

    pub fn set_profile(&mut self, profile: HumanProfile) {
        self.profile = profile;
        self.walker = Walker::new(profile.walk);
    }

    pub fn aim(&self) -> &AimController {
        &self.aim
    }

    pub fn activity(&self) -> Activity {
        match &self.current {
            None => Activity::Idle,
            Some((_, Exec::Idle { .. })) => Activity::Idle,
            Some((_, Exec::Walk { .. })) => Activity::Walking,
            Some((
                _,
                Exec::Dig {
                    progress,
                    needed,
                    aimed,
                    ..
                },
            )) => {
                if *aimed {
                    Activity::Digging {
                        progress_ticks: *progress,
                        needed: *needed,
                    }
                } else {
                    Activity::Aiming
                }
            }
            Some((_, Exec::Place { .. })) => Activity::Placing,
            Some((_, Exec::Timed { kind, left, .. })) => match kind {
                TimedKind::Craft => Activity::Crafting { ticks_left: *left },
                TimedKind::Smelt => Activity::Smelting { ticks_left: *left },
                TimedKind::Eat => Activity::Eating { ticks_left: *left },
            },
            Some((_, Exec::Attack { .. })) => Activity::Attacking,
        }
    }

    pub fn current_intent(&self) -> Option<&Intent> {
        self.current.as_ref().map(|(i, _)| i)
    }

    /// Start an intent. Returns `false` if the pre-flight refuses it.
    ///
    /// A `false` return is *not* an error to swallow: the caller must call
    /// `Brain::on_intent_failed` so the brain chooses something else.
    pub fn begin(&mut self, intent: Intent, b: &Belief, rng: &mut Rng, tick_rate: u32) -> bool {
        // Conformance pre-flight for the intents that touch the world.
        match &intent {
            Intent::Dig { target } => {
                if self.conformance.check_dig(b, *target).is_err() {
                    return false;
                }
            }
            Intent::Place { target, .. } => {
                if self.conformance.check_place(b, *target).is_err() {
                    return false;
                }
            }
            Intent::Attack { entity_id } => {
                let Some(e) = b.entities.visible.iter().find(|e| e.id == *entity_id) else {
                    return false;
                };
                if self.conformance.check_entity_reach(b, e.pos).is_err() {
                    return false;
                }
            }
            _ => {}
        }

        // Sample the reaction delay. No intent acts on the tick it was decided.
        self.reaction_left = self.profile.reaction.tick_delay(rng, tick_rate);

        let exec = match &intent {
            Intent::Idle { ticks } => Exec::Idle { left: *ticks },
            Intent::GoTo { target } => Exec::Walk {
                path: self.path_to(b, *target),
            },
            Intent::Explore => {
                let target = self.explore_target(b);
                Exec::Walk {
                    path: self.path_to(b, target),
                }
            }
            Intent::Flee { from } => {
                let away = self.flee_target(b, *from);
                Exec::Walk {
                    path: self.path_to(b, away),
                }
            }
            Intent::Retreat => {
                let target = self.retreat_target(b);
                Exec::Walk {
                    path: self.path_to(b, target),
                }
            }
            Intent::Dig { target } => {
                let needed = self
                    .conformance
                    .expected_break_ticks(b, target)
                    .unwrap_or(1);
                Exec::Dig {
                    target: *target,
                    progress: 0,
                    needed: needed.max(1),
                    aimed: false,
                }
            }
            Intent::Place { target, item } => Exec::Place {
                target: *target,
                item: item.clone(),
            },
            Intent::Craft { times, .. } => {
                let ms = rng.range_f64(
                    self.profile.input.gui_read_ms.0,
                    self.profile.input.gui_read_ms.1,
                );
                let ticks = mc_types::ms_to_ticks(ms, tick_rate.max(1)).round() as u32 + 10 * times;
                Exec::Timed {
                    kind: TimedKind::Craft,
                    left: ticks.max(1),
                    note: format!("craft x{times}"),
                }
            }
            Intent::Smelt { count, .. } => {
                let ticks = 20 + 12 * count;
                Exec::Timed {
                    kind: TimedKind::Smelt,
                    left: ticks,
                    note: format!("smelt x{count}"),
                }
            }
            Intent::Eat => Exec::Timed {
                kind: TimedKind::Eat,
                left: 32,
                note: "eat".into(),
            },
            Intent::Attack { entity_id } => {
                // Attack cooldown is version-dependent: none in 1.8, ~13 ticks for a
                // sword from 1.9. Swinging faster than the server allows does no
                // damage on modern versions; swinging slower looks hesitant.
                let held = b
                    .inventory
                    .selected_item()
                    .map(|s| s.item.path().to_string())
                    .unwrap_or_default();
                let cd = self.version.attack_cooldown_ticks(&held);
                // A player is a little late, not perfectly on the tick.
                let late = rng.range_f64(
                    self.profile.timing.attack_late_ms.0,
                    self.profile.timing.attack_late_ms.1,
                );
                let late_ticks = mc_types::ms_to_ticks(late, tick_rate.max(1)).round() as u32;
                Exec::Attack {
                    entity_id: *entity_id,
                    cooldown_left: cd + late_ticks,
                }
            }
            // Waiting for a human: hold still and report why. The intent is re-issued
            // every tick by the brain, so a short timer here simply keeps the body
            // quiet without ending the wait.
            Intent::AwaitHuman { reason } => Exec::Timed {
                kind: TimedKind::Craft,
                left: 20,
                note: format!("awaiting human: {reason}"),
            },
            Intent::Store | Intent::OpenContainer { .. } => Exec::Timed {
                kind: TimedKind::Craft,
                left: 20,
                note: "container".into(),
            },
            Intent::Equip { item } => {
                // An equip is instantaneous once the hotbar slot is selected.
                Exec::Timed {
                    kind: TimedKind::Craft,
                    left: 3,
                    note: format!("equip {}", item.path()),
                }
            }
        };
        self.current = Some((intent, exec));
        true
    }

    /// Run one tick of the current intent.
    pub fn tick(
        &mut self,
        b: &Belief,
        path: Option<&[Vec3]>,
        rng: &mut Rng,
        tick_rate: u32,
    ) -> (MotorOutput, Status) {
        let Some((intent, exec)) = self.current.clone() else {
            return (
                MotorOutput::idle(self.aim.current(), b.tick),
                Status::running(Activity::Idle, "no intent"),
            );
        };

        // Reaction delay first: nothing happens until the human would have reacted.
        if self.reaction_left > 0 {
            self.reaction_left -= 1;
            return (
                MotorOutput::idle(self.aim.current(), b.tick),
                Status::running(Activity::Idle, "reacting"),
            );
        }

        match exec {
            Exec::Idle { left } => {
                if left <= 1 {
                    self.current = None;
                    return (
                        MotorOutput::idle(self.aim.current(), b.tick),
                        Status::done("idled"),
                    );
                }
                self.current = Some((intent, Exec::Idle { left: left - 1 }));
                (
                    MotorOutput::idle(self.aim.current(), b.tick),
                    Status::running(Activity::Idle, "idle"),
                )
            }

            Exec::Walk { path: stored } => {
                let route = path.unwrap_or(&stored);
                let out: WalkOutput = self.walker.tick(b.me.pos, route, rng, tick_rate);
                if out.stuck {
                    self.current = None;
                    self.walker.reset();
                    return (
                        MotorOutput::idle(self.aim.current(), b.tick),
                        Status::stalled("stuck while walking"),
                    );
                }
                let step = self.aim.step_at(
                    b.me.eye_pos(),
                    out.look_at,
                    self.conformance.rules().max_turn_per_tick,
                    tick_rate,
                    rng,
                );
                let mut motor = MotorOutput {
                    input: out.input,
                    angle: step.new_angle,
                    break_target: None,
                    place_target: None,
                    place_item: None,
                    tick: b.tick,
                };
                if out.arrived {
                    self.current = None;
                    self.walker.reset();
                    return (
                        MotorOutput::idle(step.new_angle, b.tick),
                        Status::done("arrived"),
                    );
                }
                if motor.input.keys.contains(&Key::Sprint) {
                    // Sprint is a stance, not a discrete key in vanilla; keep it.
                }
                motor.input.keys.retain(|k| *k != Key::Jump);
                (motor, Status::running(Activity::Walking, "walking"))
            }

            Exec::Dig {
                target,
                progress,
                needed,
                aimed,
            } => {
                let _ = aimed; // carried through the rebuild; read via activity()
                               // Re-validate every tick: reach changes as the player drifts.
                if let Err(v) = self.conformance.check_dig(b, target) {
                    self.current = None;
                    return (
                        MotorOutput::idle(self.aim.current(), b.tick),
                        Status::failed(&v),
                    );
                }
                let step = self.aim.step_at(
                    b.me.eye_pos(),
                    target.center(),
                    self.conformance.rules().max_turn_per_tick,
                    tick_rate,
                    rng,
                );
                if !step.converged {
                    self.current = Some((
                        intent,
                        Exec::Dig {
                            target,
                            progress,
                            needed,
                            aimed: false,
                        },
                    ));
                    return (
                        MotorOutput {
                            angle: step.new_angle,
                            ..MotorOutput::idle(step.new_angle, b.tick)
                        },
                        Status::running(Activity::Aiming, "aiming at block"),
                    );
                }
                let progress = progress + 1;
                let mut motor = MotorOutput::idle(step.new_angle, b.tick);
                motor.input.use_item = true;
                if progress >= needed {
                    self.current = None;
                    return (motor, Status::done("block broken"));
                }
                self.current = Some((
                    intent,
                    Exec::Dig {
                        target,
                        progress,
                        needed,
                        aimed: true,
                    },
                ));
                (
                    motor,
                    Status::running(
                        Activity::Digging {
                            progress_ticks: progress,
                            needed,
                        },
                        "digging",
                    ),
                )
            }

            Exec::Place { target, item } => {
                if let Err(v) = self.conformance.check_place(b, target) {
                    self.current = None;
                    return (
                        MotorOutput::idle(self.aim.current(), b.tick),
                        Status::failed(&v),
                    );
                }
                // Aim at the face we are attaching to, not the block centre, or the
                // placement lands inside the existing block.
                let look = self.attach_point(b, target);
                let step = self.aim.step_at(
                    b.me.eye_pos(),
                    look,
                    self.conformance.rules().max_turn_per_tick,
                    tick_rate,
                    rng,
                );
                if !step.converged {
                    self.current = Some((intent, Exec::Place { target, item }));
                    return (
                        MotorOutput {
                            angle: step.new_angle,
                            ..MotorOutput::idle(step.new_angle, b.tick)
                        },
                        Status::running(Activity::Aiming, "aiming at support"),
                    );
                }
                self.current = None;
                let mut motor = MotorOutput::idle(step.new_angle, b.tick);
                motor.input.use_item = true;
                motor.place_target = Some(target);
                motor.place_item = Some(item);
                (motor, Status::done("placed"))
            }

            Exec::Timed { kind, left, note } => {
                let mut motor = MotorOutput::idle(self.aim.current(), b.tick);
                if kind == TimedKind::Eat {
                    motor.input.use_item = true;
                }
                if left <= 1 {
                    self.current = None;
                    return (motor, Status::done(note));
                }
                self.current = Some((
                    intent,
                    Exec::Timed {
                        kind,
                        left: left - 1,
                        note: note.clone(),
                    },
                ));
                (
                    motor,
                    Status::running(
                        match kind {
                            TimedKind::Craft => Activity::Crafting { ticks_left: left },
                            TimedKind::Smelt => Activity::Smelting { ticks_left: left },
                            TimedKind::Eat => Activity::Eating { ticks_left: left },
                        },
                        note,
                    ),
                )
            }

            Exec::Attack {
                entity_id,
                cooldown_left,
            } => {
                // Wait out the cooldown before swinging again.
                if cooldown_left > 0 {
                    self.current = Some((
                        intent,
                        Exec::Attack {
                            entity_id,
                            cooldown_left: cooldown_left - 1,
                        },
                    ));
                    return (
                        MotorOutput::idle(self.aim.current(), b.tick),
                        Status::running(Activity::Attacking, "waiting for the swing"),
                    );
                }
                let Some(e) = b.entities.visible.iter().find(|e| e.id == entity_id) else {
                    self.current = None;
                    return (
                        MotorOutput::idle(self.aim.current(), b.tick),
                        Status::running(Activity::Idle, "target gone"),
                    );
                };
                // Aim at chest height, not the entity origin.
                let chest = Vec3::new(e.pos.x, e.pos.y + 1.2, e.pos.z);
                let step = self.aim.step_at(
                    b.me.eye_pos(),
                    chest,
                    self.conformance.rules().max_turn_per_tick,
                    tick_rate,
                    rng,
                );
                if !step.converged {
                    return (
                        MotorOutput {
                            angle: step.new_angle,
                            ..MotorOutput::idle(step.new_angle, b.tick)
                        },
                        Status::running(Activity::Aiming, "aiming at entity"),
                    );
                }
                self.current = None;
                let mut motor = MotorOutput::idle(step.new_angle, b.tick);
                motor.input.attack = true;
                (motor, Status::done("attacked"))
            }
        }
    }

    /// The point on the support face to look at when placing.
    fn attach_point(&self, b: &Belief, target: BlockPos) -> Vec3 {
        match self.conformance.support_neighbour(b, &target) {
            Some(n) => {
                // Midpoint between the new block's centre and the support's centre
                // is exactly the shared face.
                (target.center() + n.center()).scale(0.5)
            }
            None => target.center(),
        }
    }

    /// A straight-line path of standable cells toward `target`.
    ///
    /// Deliberately simple: the simulator's physics resolve per axis, so a coarse
    /// staircase works. A real pathfinder belongs in `apps/bot`.
    fn path_to(&self, b: &Belief, target: BlockPos) -> Vec<Vec3> {
        let mut path = Vec::new();
        let start = b.me.feet;
        let mut cur = start;
        let mut guard = 0;
        while cur != target && guard < 64 {
            guard += 1;
            let dx = (target.x - cur.x).signum();
            let dz = (target.z - cur.z).signum();
            // Prefer to close the larger horizontal gap first, so the path looks
            // deliberate rather than diagonal.
            let next_x = if (target.x - cur.x).abs() >= (target.z - cur.z).abs() {
                cur.offset(dx, 0, 0)
            } else {
                cur.offset(0, 0, dz)
            };
            cur = self.make_standable(b, next_x);
            path.push(cur.center());
        }
        path
    }

    /// Nudge a cell to somewhere a player could stand: solid below, open here.
    fn make_standable(&self, b: &Belief, p: BlockPos) -> BlockPos {
        let solid_below = |q: &BlockPos| {
            b.world
                .get(&q.below())
                .map(|k| mc_knowledge::block_props(&k.id).solid)
                .unwrap_or(false)
        };
        if b.world.is_open(&p) && solid_below(&p) {
            return p;
        }
        // Try up to two blocks up and three down.
        for dy in [1, 2, -1, -2, -3] {
            let q = p.offset(0, dy, 0);
            if b.world.is_open(&q) && solid_below(&q) {
                return q;
            }
        }
        p
    }

    fn explore_target(&self, b: &Belief) -> BlockPos {
        // Head for the nearest frontier cell: the edge of known space.
        let from = b.me.feet;
        b.world
            .frontier()
            .into_iter()
            .filter(|p| !self.conformance.intersects_player(b, p))
            .min_by_key(|p| p.manhattan(&from))
            .unwrap_or_else(|| from.offset(3, 0, 0))
    }

    fn flee_target(&self, b: &Belief, threat: BlockPos) -> BlockPos {
        let from = b.me.feet;
        let away = Vec3::new((from.x - threat.x) as f64, 0.0, (from.z - threat.z) as f64)
            .normalized()
            .scale(6.0);
        let want = BlockPos::new(
            from.x + away.x.round() as i32,
            from.y,
            from.z + away.z.round() as i32,
        );
        self.make_standable(b, want)
    }

    fn retreat_target(&self, b: &Belief) -> BlockPos {
        // Get under cover: the nearest known open cell with a solid roof.
        let from = b.me.feet;
        b.world
            .open_positions()
            .filter(|p| {
                b.world
                    .get(&p.offset(0, 2, 0))
                    .map(|k| mc_knowledge::block_props(&k.id).solid)
                    .unwrap_or(false)
            })
            .min_by_key(|p| p.manhattan(&from))
            .copied()
            .unwrap_or_else(|| self.explore_target(b))
    }
}

/// Vanilla eye height, re-exported so callers need only one import.
pub const BODY_EYE_HEIGHT: f64 = EYE_HEIGHT;
