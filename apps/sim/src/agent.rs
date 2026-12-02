//! The composed loop: sync → perceive → decide → actuate → physics → audit.
//!
//! # The ordering matters, and one line of it was a bug
//!
//! FINDINGS #9: the first build broke blocks correctly but its inventory stayed
//! empty forever, so progression could never advance. The cause was ordering —
//! `apply()` ran the physics step (which removes the block) and *then* looked up
//! the block id to decide which items to credit. By then it was air.
//!
//! The fix is to read the block **before** `player.step()`. Ordering bugs like this
//! are invisible in unit tests of either half and only appear in the composed loop,
//! which is why the end-to-end test here asserts on the *inventory*, not on the
//! block disappearing.
//!
//! # Why the loop is shared with the live client
//!
//! Steps 3–5 are identical in the simulator and on a server; only the `WorldView`
//! implementation and the physics driver differ. That is what makes simulator
//! results meaningful rather than a separate toy.

use mc_belief::{Belief, BlockPos, SelfState};
use mc_body::{Activity, Body, HumanProfile, MotorOutput, Rng};
use mc_brain::{Brain, Intent, Milestone};
use mc_conformance::{analyse, ActionLog, Conformance, TellReport};

use mc_perception::{Perceiver, ViewCone, WorldView};
use mc_types::{ItemId, MouseLattice, MouseSensitivity, Vec3};

use crate::player::PlayerSim;
use crate::world::World;

/// What happened in one tick, for tracing and assertions.
#[derive(Debug, Clone, PartialEq)]
pub struct TickRecord {
    pub tick: u64,
    pub milestone: Milestone,
    pub intent: Intent,
    pub reason: String,
    pub activity: Activity,
    pub motor_idle: bool,
    /// Blocks broken this tick, credited to the inventory.
    pub broke: Vec<(BlockPos, ItemId)>,
}

/// A full headless run.
pub struct AgentLoop {
    pub world: World,
    pub player: PlayerSim,
    pub perceiver: Perceiver,
    pub brain: Brain,
    pub body: Body,
    pub rng: Rng,
    pub log: ActionLog,
    pub tick: u64,
    pub tick_rate: u32,
    /// The agent's inventory belief, updated as it digs and places.
    pub inventory: mc_belief::Inventory,
    /// The agent's base belief (built ledger, containers, anchor).
    pub base: mc_belief::BaseState,
    /// Entities visible last tick.
    pub entities: Vec<mc_belief::SeenEntity>,
    /// Full entity memory (visible + remembered).
    pub entities_memory: mc_belief::EntityMemory,
    /// Running trace, bounded by `trace_cap`.
    pub trace: Vec<TickRecord>,
    pub trace_cap: usize,
    /// Conformance violations: an illegal action that was allowed through.
    pub violations: Vec<String>,
    /// Stalls and refusals: evidence of a stuck agent, which is a *bug to fix*, not
    /// a rule breach. Kept separate so "zero violations" stays a meaningful claim.
    pub stall_notes: Vec<String>,
    /// Adapter-supplied notes (e.g. `can_dig`, `time_of_day`). On a live server these
    /// come from the client; in the simulator tests set them directly.
    pub notes: std::collections::BTreeMap<String, String>,
    /// The ground level the agent started on.
    pub surface_y: i32,
    /// Highest milestone seen, and last inventory signature, for progress tracking.
    last_milestone_seen: mc_brain::Milestone,
    last_inv_sig: u64,
    /// Total blocks broken this run, and the value at the last progress note.
    pub blocks_broken: u64,
    last_blocks_broken: u64,
    last_learned: usize,
    /// The depth at which iron was first found, so the brain can sweep that level
    /// instead of sinking past it.
    pub ore_level: Option<i32>,
    /// The first depth at which stone was observed, so the agent can level off
    /// there instead of sinking to bedrock.
    pub stone_level: Option<i32>,
    /// The dig target in flight. The body clears its intent on the tick it finishes,
    /// so the loop tracks it separately in order to credit drops (FINDINGS #9).
    pending_dig: Option<BlockPos>,
    /// The intent in flight, so the loop can perform the world transaction when the
    /// body reports done. Without this, `Craft` is only an animation that counts
    /// ticks and never changes the inventory — progression stalls forever.
    pending_intent: Option<Intent>,
    /// Cached path for the current movement intent, and the intent it belongs to.
    pub path_for: Option<Intent>,
    pub cached_path: Vec<Vec3>,
    /// Recipe planner, for executing crafts and smelts.
    planner: mc_knowledge::Planner,
    /// The server's Minecraft release. Drops, attack cooldown and the ore band all
    /// differ across it, so it is carried rather than assumed (see
    /// `mc_knowledge::version`).
    pub version: mc_knowledge::Version,
    /// Best distance achieved toward the current GoTo target, and the tick it was
    /// last improved. A `GoTo` that stops getting closer is abandoned, so the agent
    /// cannot oscillate against an obstacle forever (FINDINGS #4, other layer).
    approach_best: Option<(Intent, f64, u64)>,
}

impl AgentLoop {
    pub fn new(world: World, spawn: Vec3, seed: u64) -> Self {
        let lattice = MouseLattice::new(MouseSensitivity::DEFAULT);
        let profile = HumanProfile::default();
        AgentLoop {
            world,
            player: PlayerSim::spawn(spawn),
            perceiver: Perceiver::new(ViewCone::default()),
            brain: Brain::new(),
            body: Body::new(lattice, profile),
            rng: Rng::from_seed(seed),
            log: ActionLog::new(),
            tick: 0,
            tick_rate: 20,
            inventory: mc_belief::Inventory::new(),
            base: mc_belief::BaseState::new(),
            entities: Vec::new(),
            entities_memory: mc_belief::EntityMemory::new(),
            trace: Vec::new(),
            trace_cap: 2000,
            violations: Vec::new(),
            stall_notes: Vec::new(),
            notes: std::collections::BTreeMap::new(),
            surface_y: spawn.y.floor() as i32,
            last_milestone_seen: mc_brain::Milestone::GetWood,
            last_inv_sig: 0,
            blocks_broken: 0,
            last_blocks_broken: 0,
            last_learned: 0,
            ore_level: None,
            stone_level: None,
            pending_dig: None,
            pending_intent: None,
            path_for: None,
            cached_path: Vec::new(),
            planner: mc_knowledge::Planner::default(),
            version: mc_knowledge::Version::Latest,
            approach_best: None,
        }
    }

    /// Play as a specific Minecraft release.
    pub fn with_version(mut self, version: mc_knowledge::Version) -> Self {
        self.version = version;
        self.brain = self.brain.clone().with_version(version);
        // Rebuild the body with the version so attack cooldown matches the server.
        let lattice = mc_types::MouseLattice::new(mc_types::MouseSensitivity::DEFAULT);
        self.body = mc_body::Body::new(lattice, *self.body.profile()).with_version(version);
        self
    }

    pub fn with_profile(mut self, profile: HumanProfile) -> Self {
        self.body.set_profile(profile);
        self
    }

    /// The belief as it stands right now — the only thing the brain ever sees.
    pub fn belief(&self) -> Belief {
        let mut b = Belief::new(self.tick_rate);
        b.tick = self.tick;
        b.me = SelfState {
            pos: self.player.pos,
            velocity: self.player.velocity,
            yaw: self.player.yaw,
            pitch: self.player.pitch,
            on_ground: self.player.on_ground,
            health: self.player.health,
            food: self.player.food,
            feet: self.player.feet_block(),
        };
        b.world = self.perceiver.belief_perception.clone();
        b.inventory = self.inventory.clone();
        b.base = self.base.clone();
        b.entities = self.entities_memory.clone();
        b.goals = vec![self.last_milestone().name().to_string()];
        for (k, v) in &self.notes {
            b.notes.insert(k.clone(), v.clone());
        }
        if self.player.in_water {
            b.notes.insert("in_water".into(), "true".into());
            b.notes.insert("air".into(), self.player.air.to_string());
            // Feel, not sight: you know you are submerged without looking down.
            b.notes.insert("submerged".into(), "true".into());
        }
        // Time of day advances with the tick, so the Nightfall reflex can fire.
        b.notes
            .insert("time_of_day".into(), (self.tick % 24_000).to_string());
        // Contact feels: a player standing in lava does not need to *look* at it to
        // know. Without this the EscapeLava reflex can never fire, because the
        // perception fan starts at eye height and never sees the floor cell.
        if self.player.in_lava(&self.world) {
            b.notes.insert("in_lava".into(), "true".into());
        }
        // The spawn surface is the reference for "how deep am I" — the brain needs
        // it to stop digging a vertical shaft into the void.
        b.notes
            .insert("surface_y".into(), self.surface_y.to_string());
        if let Some(l) = self.ore_level {
            b.notes.insert("ore_level".into(), l.to_string());
        }
        if let Some(s) = self.stone_level {
            b.notes.insert("stone_y".into(), s.to_string());
        }
        b
    }

    fn last_milestone(&self) -> Milestone {
        self.trace
            .last()
            .map(|t| t.milestone)
            .unwrap_or(Milestone::GetWood)
    }

    /// Cap on remembered cells. Large enough to hold the local area the agent
    /// reasons about, small enough that scans stay cheap.
    pub fn memory_cap(&self) -> usize {
        4096
    }

    /// How long a non-placed memory survives, in ticks.
    pub fn memory_max_age(&self) -> u64 {
        self.tick_rate as u64 * 60
    }

    /// Advance one tick. Returns the record.
    pub fn step(&mut self) -> TickRecord {
        // 1. Sync self-state.
        let mut belief = self.belief();

        // Record genuine progress so the situation watcher's stall clock means
        // something. Cheap signals: a new milestone, or any change in the inventory.
        let milestone_now = mc_brain::current_milestone(&mc_brain::Holdings::read(&belief));
        // A *hash* of the inventory, not a sum: +1 plank and -1 log must not cancel.
        // And blocks broken counts on its own, because mining is progress even while
        // the drops are still being carried.
        let mut inv_sig: u64 = 0xcbf2_9ce4_8422_2325;
        for (name, n) in self.inventory.summary() {
            for b in name.bytes().chain(n.to_le_bytes()) {
                inv_sig = (inv_sig ^ b as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
        // Progress means *any* of: a new milestone, an inventory change, a block
        // broken, or new terrain learned. That last one matters: a long run of
        // branch mining learning new cells is progress even if nothing has dropped
        // yet, and without it the stall watcher fires mid-expedition and the agent
        // asks a human for help while it is productively mining.
        let learned = self.perceiver.belief_perception.len();
        if milestone_now > self.last_milestone_seen
            || inv_sig != self.last_inv_sig
            || self.blocks_broken != self.last_blocks_broken
            || learned != self.last_learned
        {
            self.brain.note_progress(self.tick);
            self.last_milestone_seen = milestone_now;
            self.last_inv_sig = inv_sig;
            self.last_blocks_broken = self.blocks_broken;
            self.last_learned = learned;
        }

        // A dig in flight must not have its target forgotten underneath it. Memory is
        // capped for the unbounded run, and eviction mid-dig turns a legal action into
        // an "unobserved" violation on re-validation.
        if let Some(target) = self.pending_dig {
            if let Some(id) = self.world.block(&target) {
                self.perceiver
                    .belief_perception
                    .see_block(target, id, self.tick, false);
            }
            // ...and the face the agent is mining *through*. C1 needs at least one
            // known-open neighbour; evicting them mid-dig fails a dig that was legal
            // when it began.
            for n in target.neighbours6() {
                if self
                    .world
                    .block(&n)
                    .map(|id| mc_perception::los::is_air_like(&id))
                    .unwrap_or(false)
                {
                    self.perceiver.belief_perception.see_block(
                        n,
                        mc_types::BlockId::new("air"),
                        self.tick,
                        true,
                    );
                }
            }
        }

        // 2. Perceive (immutable borrow of the world).
        let world = &self.world as &dyn WorldView;
        self.perceiver.update(world, &belief.me, self.tick);
        // Bound knowledge so an unbounded run stays flat (SPEC "Persistence"): stale
        // non-placed cells are dropped and the total is capped. Without this the
        // `BTreeMap` grows without limit and `frontier()` — which scans it — turns
        // the loop quadratic.
        self.perceiver
            .belief_perception
            .forget_stale(self.tick, self.memory_max_age());
        self.perceiver.belief_perception.cap_size(self.memory_cap());
        self.entities = self.perceiver.take_entities();
        self.entities_memory.visible = self.entities.clone();
        belief = self.belief();

        // 3. Decide.
        let decision = self.brain.decide(&belief);
        self.pending_intent = Some(decision.intent.clone());
        if let Intent::Dig { target } = &decision.intent {
            self.pending_dig = Some(*target);
        }

        // Abandon a movement intent that has stopped making progress. Without this a
        // `GoTo` whose path is blocked is re-chosen forever: the walker stalls, the
        // body reports a stall, the brain re-decides, picks the same target, and the
        // agent oscillates in place.
        if let Intent::GoTo { target } = &decision.intent {
            let d = self.player.pos.distance_to(target.center());
            let stale = match &self.approach_best {
                Some((i, best, since)) if i == &decision.intent => {
                    if d < *best - 0.25 {
                        self.approach_best = Some((decision.intent.clone(), d, self.tick));
                        false
                    } else {
                        self.tick.saturating_sub(*since) > self.tick_rate as u64 * 4
                    }
                }
                _ => {
                    self.approach_best = Some((decision.intent.clone(), d, self.tick));
                    false
                }
            };
            if stale {
                self.brain.on_intent_failed();
                self.body_abort();
                self.approach_best = None;
                self.stall_notes
                    .push(format!("gave up walking to {}", decision.intent.kind()));
                let rec = self.record(&decision, Activity::Failed("blocked".into()), true, vec![]);
                self.tick += 1;
                return rec;
            }
        } else {
            self.approach_best = None;
        }

        // 4. Begin the body if the intent changed; a refusal must reach the brain.
        let changed = self.body.current_intent() != Some(&decision.intent);
        if changed {
            self.body.conformance_mut().set_demolition(false);
            if !self.body.begin(
                decision.intent.clone(),
                &belief,
                &mut self.rng,
                self.tick_rate,
            ) {
                self.brain.on_intent_failed();
                self.stall_notes
                    .push(format!("refused: {}", decision.intent.kind()));
                let rec = self.record(&decision, Activity::Failed("refused".into()), true, vec![]);
                self.tick += 1;
                return rec;
            }
        }

        // 5. Build a path for movement intents, **once per intent** rather than once
        // per tick. Rebuilding it every tick also reset the walker's waypoint index,
        // so the agent re-walked from the start forever and never arrived.
        let path = if decision.intent.is_movement() {
            if self.path_for.as_ref() != Some(&decision.intent) {
                self.cached_path = self.body_path(&belief, &decision.intent);
                self.path_for = Some(decision.intent.clone());
            }
            Some(self.cached_path.clone())
        } else {
            self.path_for = None;
            self.cached_path.clear();
            None
        };

        // 6. Body tick -> motor output.
        let (motor, status) =
            self.body
                .tick(&belief, path.as_deref(), &mut self.rng, self.tick_rate);

        // 7. Apply. **Capture the block before physics mutates the world.**
        let broke = self.apply(&motor, &status);

        // 8. Tell the brain how it went. A stall counts as "done" so the brain
        // re-decides rather than retrying; it is not a rule breach.
        if status.finished {
            if status.note.starts_with("stuck") || status.note.starts_with("refused") {
                self.stall_notes.push(status.note.clone());
            }
            self.brain.on_intent_done();
        } else if status.failed {
            self.brain.on_intent_failed();
            if std::env::var("MCBOT_DEBUG_VIOLATIONS").is_ok() {
                eprintln!(
                    "VIOLATION tick={} milestone={:?} intent={:?} reason={} note={}",
                    self.tick, decision.milestone, decision.intent, decision.reason, status.note
                );
            }
            self.violations.push(status.note.clone());
            self.log.record_violation_str(status.note.clone());
        }

        // 9. Trace + audit bookkeeping.
        self.log.advance_to(self.tick);
        if motor.is_idle() {
            self.log.mark_idle(self.tick);
        }
        if motor.input.attack {
            self.log.record_attack(self.tick);
        }
        self.log.record_turn(
            self.player.yaw,
            motor.angle.yaw(),
            self.player.pitch,
            motor.angle.pitch(),
        );
        let rec = self.record(&decision, status.activity.clone(), motor.is_idle(), broke);
        self.tick += 1;
        rec
    }

    /// Apply motor output to the world and inventory, in the right order.
    fn apply(&mut self, motor: &MotorOutput, status: &mc_body::Status) -> Vec<(BlockPos, ItemId)> {
        let mut broke = Vec::new();

        // A dig breaks the block on the tick the body reports Done. The block id is
        // read **here, before `player.step()` below mutates anything** — that is
        // FINDINGS #9. Reading it after physics finds air and the inventory stays
        // empty forever.
        if status.finished {
            if let Some(target) = self.pending_dig.take() {
                if let Some(id) = self.world.block(&target) {
                    if !mc_perception::los::is_air_like(&id) {
                        // Version-aware: iron ore drops the ore block before 1.17
                        // and raw iron from 1.17 on. Reading `BlockProps::drops`
                        // directly would get this wrong on an old server.
                        for name in mc_knowledge::drops_for(self.version, id.path()) {
                            broke.push((target, ItemId::new(name)));
                        }
                        // Remove after capturing drops, never before.
                        self.world.remove(&target);
                        self.perceiver
                            .on_dug(target, self.tick, &self.world as &dyn WorldView);
                    }
                }
            }
        }

        // Remember the first depth stone appears: that is the band to sweep.
        if self.stone_level.is_none() {
            if let Some(p) = self
                .perceiver
                .belief_perception
                .find_known(&mc_types::BlockId::new("stone"))
                .into_iter()
                .min_by_key(|p| p.y)
            {
                self.stone_level = Some(p.y);
            }
        }

        // Credit drops to the inventory.
        if !broke.is_empty() {
            self.blocks_broken += 1;
        }
        for (_, item) in &broke {
            self.inventory.add(item.clone(), 1);
            if item.path() == "raw_iron" && self.ore_level.is_none() {
                self.ore_level = Some(self.player.pos.y.floor() as i32);
            }
        }

        // Perform the world transaction for a finished non-physical intent. The body
        // only animates these; without this step a craft is a no-op and progression
        // cannot advance.
        if status.finished {
            if let Some(intent) = self.pending_intent.clone() {
                self.complete_intent(&intent);
                self.pending_intent = None;
            }
        }
        if status.failed {
            self.pending_intent = None;
            self.pending_dig = None;
        }

        // Placement.
        if let Some(target) = motor.place_target {
            if let Some(item) = &motor.place_item {
                if self
                    .world
                    .block(&target)
                    .map(|b| mc_perception::los::is_air_like(&b))
                    .unwrap_or(true)
                {
                    let id = mc_types::BlockId::new(item.path());
                    self.world.set(target, id.path());
                    self.inventory.remove(item, 1);
                    self.perceiver
                        .belief_perception
                        .remember_placed(target, id.clone(), self.tick);
                    self.base.record_built(target, id);
                }
            }
        }

        // Physics, carrying the look angle the body produced.
        let angle = (motor.angle.yaw(), motor.angle.pitch());
        self.player.step(&self.world, &motor.input, angle);
        broke
    }

    /// Apply the effect of a finished intent to the inventory / base.
    fn complete_intent(&mut self, intent: &Intent) {
        match intent {
            Intent::Craft { recipe, times } => {
                self.apply_recipe_transaction(recipe, *times, false);
            }
            Intent::Smelt { recipe, count } => {
                self.apply_recipe_transaction(recipe, *count, true);
            }
            Intent::Eat => {
                // Eating was a no-op: the body animated 32 ticks of use_item and the
                // world never credited it, so a hungry agent chewed forever without
                // gaining food. Consume one food item and restore hunger.
                const FOODS: &[(&str, f32)] = &[
                    ("bread", 5.0),
                    ("cooked_beef", 8.0),
                    ("cooked_porkchop", 8.0),
                    ("cooked_chicken", 6.0),
                    ("apple", 4.0),
                    ("carrot", 3.0),
                ];
                for (name, points) in FOODS {
                    let item = ItemId::new(*name);
                    if self.inventory.count(&item) > 0 {
                        self.inventory.remove(&item, 1);
                        self.player.food = (self.player.food + points).min(20.0);
                        break;
                    }
                }
            }
            Intent::Equip { item } => {
                if let Some(slot) = self.inventory.slot_of(item) {
                    if slot < 9 {
                        self.inventory.selected = slot as u8;
                    }
                }
            }
            _ => {}
        }
    }

    /// Consume a recipe's inputs and add its output. A no-op if unaffordable.
    fn apply_recipe_transaction(&mut self, recipe: &str, times: u32, _smelt: bool) {
        let Some(r) = self.planner.recipe(recipe) else {
            return;
        };
        let n = times.max(1);
        // Check affordability first, so a partial consume cannot happen.
        let affordable = r.inputs.iter().all(|ing| {
            ing.options()
                .iter()
                .any(|o| self.inventory.count(&ItemId::new(*o)) >= ing.count() * n)
        });
        if !affordable {
            return;
        }
        for ing in &r.inputs {
            let need = ing.count() * n;
            if let Some(opt) = ing
                .options()
                .into_iter()
                .find(|o| self.inventory.count(&ItemId::new(*o)) >= need)
            {
                self.inventory.remove(&ItemId::new(opt), need);
            }
        }
        let per = r.output.count.max(1);
        self.inventory.add(ItemId::new(r.output.item), per * n);
    }

    fn record(
        &mut self,
        decision: &mc_brain::Decision,
        activity: Activity,
        motor_idle: bool,
        broke: Vec<(BlockPos, ItemId)>,
    ) -> TickRecord {
        let rec = TickRecord {
            tick: self.tick,
            milestone: decision.milestone,
            intent: decision.intent.clone(),
            reason: decision.reason.clone(),
            activity,
            motor_idle,
            broke,
        };
        if self.trace.len() >= self.trace_cap {
            self.trace.remove(0);
        }
        self.trace.push(rec.clone());
        rec
    }

    /// Run until `max_ticks`, a milestone is reached, or a predicate fires.
    pub fn run_until<F>(&mut self, max_ticks: u64, mut stop: F) -> Option<TickRecord>
    where
        F: FnMut(&TickRecord) -> bool,
    {
        for _ in 0..max_ticks {
            let rec = self.step();
            if stop(&rec) {
                return Some(rec);
            }
        }
        None
    }

    /// Run for a fixed number of ticks.
    pub fn run(&mut self, ticks: u64) {
        for _ in 0..ticks {
            self.step();
        }
    }

    /// Audit the whole run. A passing run has zero failures and zero violations.
    pub fn tell_report(&self) -> TellReport {
        analyse(&self.log, self.body.aim().lattice())
    }

    pub fn conformance(&self) -> Conformance {
        Conformance::strict()
    }

    /// Drop the body's current intent and any cached path.
    fn body_abort(&mut self) {
        self.path_for = None;
        self.cached_path.clear();
        self.pending_intent = None;
        self.pending_dig = None;
    }

    pub fn inventory_count(&self, item: &str) -> u32 {
        self.inventory.count(&ItemId::new(item))
    }

    fn body_path(&self, b: &Belief, intent: &Intent) -> Vec<Vec3> {
        let target = match intent {
            Intent::GoTo { target } => *target,
            Intent::Explore => {
                // Far edge of known space, in one pass. Filtering the frontier with
                // an iterator chain here cost seconds per decision once the agent
                // had explored for a while.
                let from = b.me.feet;
                let mut best: Option<(i32, BlockPos)> = None;
                let mut any: Option<BlockPos> = None;
                for p in b.world.frontier() {
                    if !self.reachable(b, &p) {
                        continue;
                    }
                    let d = p.manhattan(&from);
                    if d >= 6 && best.map(|(bd, _)| d > bd).unwrap_or(true) {
                        best = Some((d, p));
                    }
                    if any.is_none() {
                        any = Some(p);
                    }
                }
                best.map(|(_, p)| p)
                    .or(any)
                    .unwrap_or_else(|| from.offset(8, 0, 0))
            }
            Intent::Flee { from } => {
                let away = Vec3::new(
                    (b.me.feet.x - from.x) as f64,
                    0.0,
                    (b.me.feet.z - from.z) as f64,
                )
                .normalized()
                .scale(6.0);
                self.world.clamp(&BlockPos::new(
                    b.me.feet.x + away.x.round() as i32,
                    b.me.feet.y,
                    b.me.feet.z + away.z.round() as i32,
                ))
            }
            Intent::Retreat => b.me.feet,
            _ => b.me.feet,
        };

        // Explore/frontier targets come back at eye level; walk to the same level
        // the agent's feet are on, or every step looks like a climb. Stay in bounds.
        // GoTo keeps its own y (it may be a climb step); everything else walks at
        // the feet's level so frontier/explore targets do not look like climbs.
        let target = match intent {
            Intent::GoTo { target: t } => self.world.clamp(t),
            _ => self
                .world
                .clamp(&BlockPos::new(target.x, b.me.feet.y, target.z)),
        };

        // A target above or below the feet is a single vertical hop, not a horizontal
        // path. Emit it directly so the body aims at it and the sim jumps.
        if target.y != b.me.feet.y && target.manhattan(&b.me.feet) <= 2 {
            return vec![target.center()];
        }

        let mut path = Vec::new();
        let mut cur = b.me.feet;
        let mut guard = 0;
        while cur != target && guard < 64 {
            guard += 1;
            let next = self.step_toward(b, cur, target);
            if next == cur {
                break; // boxed in; the walker will report stuck and the brain replans
            }
            cur = next;
            // Only emit cells that are a real step away from where the agent is
            // *now*. A waypoint inside the arrival slack makes the walker jitter in
            // place forever: the look target flips sides every tick.
            if cur.manhattan(&b.me.feet) >= 1 {
                path.push(cur.center());
            }
        }
        path
    }

    /// One step from `cur` toward `goal`, stepping around obstacles.
    fn step_toward(&self, b: &Belief, cur: BlockPos, goal: BlockPos) -> BlockPos {
        let dx = (goal.x - cur.x).signum();
        let dz = (goal.z - cur.z).signum();
        let y = cur.y;
        let candidates = [
            BlockPos::new(cur.x + dx, y, cur.z),
            BlockPos::new(cur.x, y, cur.z + dz),
            BlockPos::new(cur.x + dx, y, cur.z + dz),
            BlockPos::new(cur.x + dz, y, cur.z + dx),
            BlockPos::new(cur.x - dz, y, cur.z - dx),
            BlockPos::new(cur.x - dx, y, cur.z - dz),
        ];
        // Keep the step monotone in distance to the goal, never further away.
        let here = cur.manhattan(&goal);
        for c in candidates {
            if c == cur {
                continue;
            }
            if c.manhattan(&goal) > here {
                continue;
            }
            if self.reachable(b, &c) {
                return c;
            }
        }
        cur
    }

    /// Is this a cell the agent has seen to be clear enough to walk into?
    ///
    /// The test is deliberately *optimistic about the floor*: a cell the agent can
    /// see is air, with air above it, is somewhere a player walks — humans step onto
    /// ground they can see is clear and let gravity sort out the rest. Requiring the
    /// block *below* to be known-solid looked safer but froze the agent completely,
    /// because the perception fan learns eye-level cells and not every floor cell
    /// beneath them, so no cell ever qualified. Under-informing the walker is as
    /// fatal as over-informing the brain (FINDINGS #3 has the mirror-image bug).
    fn reachable(&self, b: &Belief, p: &BlockPos) -> bool {
        self.world.in_bounds(p) && b.world.is_open(p) && b.world.is_open(&p.above())
    }
}
