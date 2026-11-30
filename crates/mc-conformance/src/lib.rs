//! Hard rules: what the agent is *allowed* to do, checked before a packet would
//! ever be emitted.
//!
//! This crate is the mechanical form of the second invariant ("it obeys vanilla
//! and passes anticheat") and of the self-imposed roleplay rules in
//! `docs/CONFORMANCE.md` sections A and C. Every check here is a pure function of
//! a [`Belief`]: conformance never looks at the world, because it must be able to
//! judge the *agent's* knowledge rather than the truth.
//!
//! # Two kinds of rule live here
//!
//! * **Vanilla/anticheat rules** the server itself enforces — reach (A1, A16),
//!   placement support and occupancy (A11–A13), breakability (A4/A5) and the
//!   rotation rate cap (B4). Violating one of these costs a rubber-band, a flag,
//!   or a ban.
//! * **Stricter, self-imposed rules** — never dig a block that was not observed
//!   (C2) and never dig one with no known-open face (C1). Vanilla *permits*
//!   tunnelling through walls and so does Grim; we forbid it because a person
//!   mines what they can see. `C1`/`C2` are enforced by the same reach check that
//!   satisfies `A1`, so "no cheating" and "no flags" pull in the same direction
//!   instead of conflicting. They can be turned off independently via
//!   [`Rules::vanilla_only`] — which is exactly what the tests do to prove they
//!   are separable.
//!
//! # The check order is part of the contract
//!
//! `mc-body` reports the first refusal to `mc-brain`, which replans. If two rules
//! disagree about which one fires, the brain gets a different reason string and
//! can loop. The order is therefore pinned by tests, not left to chance:
//!
//! * [`Conformance::check_dig`]: reach → observed → breakable → own structure →
//!   open face.
//! * [`Conformance::check_place`]: reach → occupied → inside self → support.
//!
//! # Dependencies
//!
//! `mc-belief` for the agent's knowledge and `mc-knowledge` for the vanilla block
//! table (breakability and support are registry facts, not opinions). Neither can
//! see the world, so this crate cannot leak omniscience into the decision layer.
//! Rotation *quantisation* belongs to `mc-types::MouseLattice`; this crate only
//! audits the result (see [`tellcheck`]).

pub mod tellcheck;

use std::collections::BTreeSet;
use std::fmt;

use mc_belief::{Belief, BlockPos, Provenance};
use mc_knowledge::{block_props, break_ticks, tool_props, BlockProps, MiningConditions};
use mc_types::Vec3;

pub use tellcheck::{analyse, OnlineStats, Stat, TellReport};

/// Survival reach, eye to block centre, in blocks. Vanilla's is 4.5 for blocks.
pub const REACH_SURVIVAL: f64 = 4.5;

/// Attack/interact reach for entities, in blocks.
pub const REACH_ENTITY: f64 = 3.0;

/// Player collision box width (vanilla `Player.WIDTH`).
pub const PLAYER_WIDTH: f64 = 0.6;

/// Player collision box height (vanilla `Player.HEIGHT`).
pub const PLAYER_HEIGHT: f64 = 1.8;

/// Self-imposed rotation cap in degrees per tick. Vanilla allows far more; a
/// human wrist does not. See `docs/CONFORMANCE.md` section D.
pub const MAX_TURN_PER_TICK: f32 = 110.0;

/// Why an intended action was refused.
///
/// The variants are the documented API (`docs/REBUILD.md`); the `Display` text is
/// what lands in [`ActionLog::violations`]. Those strings matter operationally: a
/// single message repeated hundreds of times is the signature of a
/// decide/refuse/replan livelock (FINDINGS #4), which is what
/// [`ActionLog::worst_repeat`] looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Violation {
    /// Target further than the reach rule allows.
    OutOfReach { distance_cm: u32 },
    /// Digging a position the agent never observed (C2: no x-ray, no blind digs).
    DigUnobserved { pos: BlockPos },
    /// Digging a block with no known-open face (C1: no tunnelling through walls).
    DigThroughWall { pos: BlockPos },
    /// Placement with no known solid neighbour to attach to (A11).
    PlaceNoSupport { pos: BlockPos },
    /// Placement intersecting the player's own AABB (A13).
    PlaceInsideSelf { pos: BlockPos },
    /// Placement into a cell that is not known to be free (A12).
    PlaceOccupied { pos: BlockPos },
    /// Mining the agent's own construction without demolition intent (C3).
    DigOwnStructure { pos: BlockPos },
    /// Target cannot be broken at all: bedrock-class, fluid, or already air
    /// (A4/A5). Air and "unbreakable" share a variant because the refusal is the
    /// same — there is no block to remove.
    DigUnbreakable { pos: BlockPos },
    /// A single tick's rotation exceeded the human cap (B4).
    RotationTooFast { deg_per_tick_x10: u32 },
}

impl Violation {
    /// Short stable code, for telemetry and for grouping repeats.
    pub fn code(&self) -> &'static str {
        match self {
            Violation::OutOfReach { .. } => "out_of_reach",
            Violation::DigUnobserved { .. } => "dig_unobserved",
            Violation::DigThroughWall { .. } => "dig_through_wall",
            Violation::PlaceNoSupport { .. } => "place_no_support",
            Violation::PlaceInsideSelf { .. } => "place_inside_self",
            Violation::PlaceOccupied { .. } => "place_occupied",
            Violation::DigOwnStructure { .. } => "dig_own_structure",
            Violation::DigUnbreakable { .. } => "dig_unbreakable",
            Violation::RotationTooFast { .. } => "rotation_too_fast",
        }
    }
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Violation::OutOfReach { distance_cm } => {
                write!(
                    f,
                    "out of reach ({}.{:02} blocks)",
                    distance_cm / 100,
                    distance_cm % 100
                )
            }
            Violation::DigUnobserved { pos } => write!(f, "digging {pos} which was never observed"),
            Violation::DigThroughWall { pos } => {
                write!(f, "digging {pos} through a wall (no open face)")
            }
            Violation::PlaceNoSupport { pos } => {
                write!(f, "placing at {pos} with no known solid support")
            }
            Violation::PlaceInsideSelf { pos } => {
                write!(f, "placing at {pos} inside the player's own body")
            }
            Violation::PlaceOccupied { pos } => {
                write!(f, "placing at {pos} which is not known to be free")
            }
            Violation::DigOwnStructure { pos } => {
                write!(
                    f,
                    "digging {pos} which is part of the agent's own structure"
                )
            }
            Violation::DigUnbreakable { pos } => write!(f, "digging {pos} which cannot be broken"),
            Violation::RotationTooFast { deg_per_tick_x10 } => write!(
                f,
                "turning {}.{:01} deg in a single tick (human cap {} deg)",
                deg_per_tick_x10 / 10,
                deg_per_tick_x10 % 10,
                MAX_TURN_PER_TICK
            ),
        }
    }
}

/// The rule set. Every field is public so the simulator can model a *stricter*
/// server than we assume, and so tests can prove the self-imposed rules are
/// separable from the vanilla ones.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rules {
    /// Which Minecraft release we are playing on. Reach has been 4.5 for every
    /// version we support, but the *drops* and *attack cooldown* differ, and the
    /// checker must not accept last-version's behaviour on this one.
    pub version: mc_knowledge::Version,
    /// Block reach in blocks (A1). 4.5 in survival.
    pub reach: f64,
    /// Rotation cap per tick in degrees (B4).
    pub max_turn_per_tick: f32,
    /// C1: refuse digs with no known-open face.
    pub require_open_face: bool,
    /// C3: refuse mining the agent's own construction without demolition intent.
    pub protect_own_structure: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            version: mc_knowledge::Version::Latest,
            reach: REACH_SURVIVAL,
            max_turn_per_tick: MAX_TURN_PER_TICK,
            require_open_face: true,
            protect_own_structure: true,
        }
    }
}

impl Rules {
    /// The rules this project plays by: vanilla plus the roleplay rules.
    pub fn strict() -> Self {
        Self::default()
    }

    /// The rules for a specific release. Reach and break times are unchanged across
    /// the versions we support, but the version is carried so checks that *do* vary
    /// (drops, attack cooldown) can consult it rather than assume.
    pub fn for_version(v: mc_knowledge::Version) -> Self {
        Rules {
            version: v,
            ..Self::default()
        }
    }

    /// Only what the server enforces. C1/C2-style self-restrictions off, so a
    /// test can show they are ours and not vanilla's. C2 (never dig an unobserved
    /// block) is *not* switchable: it falls out of `Belief` having no other
    /// source of positions, which is the point of the blindness invariant.
    pub fn vanilla_only() -> Self {
        Rules {
            require_open_face: false,
            protect_own_structure: false,
            ..Self::default()
        }
    }
}

/// The rule checker. Cheap to construct and immutable per check, so `mc-body` can
/// hold one and re-validate every tick (reach changes as the player drifts).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Conformance {
    rules: Rules,
    /// Explicit demolition intent (C3). Off by default; `mc-brain` sets it only
    /// when it has decided to take its own structure apart.
    demolition: bool,
}

impl Default for Conformance {
    fn default() -> Self {
        Conformance {
            rules: Rules::default(),
            demolition: false,
        }
    }
}

impl Conformance {
    pub fn new(rules: Rules) -> Self {
        Conformance {
            rules,
            demolition: false,
        }
    }

    /// Vanilla-plus-roleplay defaults.
    pub fn strict() -> Self {
        Self::default()
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// Builder form: allow (or forbid) demolishing own structure.
    pub fn with_demolition(mut self, allow: bool) -> Self {
        self.demolition = allow;
        self
    }

    /// Toggle demolition intent in place, for an executor that holds one checker.
    pub fn set_demolition(&mut self, allow: bool) {
        self.demolition = allow;
    }

    pub fn demolition_allowed(&self) -> bool {
        self.demolition
    }

    /// Distance from the player's eyes to a block centre — the metric vanilla
    /// uses for reach (A1).
    pub fn reach_distance(&self, b: &Belief, target: &BlockPos) -> f64 {
        b.me.eye_pos().distance_to(target.center())
    }

    /// Is `target` within block reach?
    pub fn within_reach(&self, b: &Belief, target: &BlockPos) -> bool {
        self.reach_distance(b, target) <= self.rules.reach
    }

    fn out_of_reach(&self, distance: f64) -> Violation {
        Violation::OutOfReach {
            distance_cm: (distance * 100.0).round().max(0.0) as u32,
        }
    }

    /// How many of the six faces of `pos` the agent knows to be open.
    ///
    /// This is the number that makes C1 work, and the reason `mc-perception`
    /// records **empty cells** and not just solid hits: with no known-open cells
    /// anywhere, every dig target fails this test and the agent livelocks
    /// (FINDINGS #3, the most damaging bug in the first build).
    pub fn open_faces(&self, b: &Belief, pos: &BlockPos) -> usize {
        pos.neighbours6()
            .iter()
            .filter(|n| b.world.is_open(n))
            .count()
    }

    /// Does `pos` have a known solid neighbour that can support a placement?
    ///
    /// Water and torches are known but cannot support anything, so the registry's
    /// `support` flag decides rather than mere solidity of knowledge (A11).
    pub fn has_support(&self, b: &Belief, pos: &BlockPos) -> bool {
        self.support_neighbour(b, pos).is_some()
    }

    /// The first neighbour able to support a block placed at `pos`.
    pub fn support_neighbour(&self, b: &Belief, pos: &BlockPos) -> Option<BlockPos> {
        pos.neighbours6()
            .into_iter()
            .find(|n| self.is_support(b, n))
    }

    fn is_support(&self, b: &Belief, n: &BlockPos) -> bool {
        match b.world.get(n) {
            Some(k) if !b.world.is_open(n) => block_props(&k.id).support,
            _ => false,
        }
    }

    /// Would a block at `pos` intersect the player's own collision box (A13)?
    ///
    /// Touching is not intersecting: the cell a player stands *on* shares a face
    /// with their feet and must stay placeable-into for every other agent, and the
    /// cell beside them must remain legal to fill.
    pub fn intersects_player(&self, b: &Belief, pos: &BlockPos) -> bool {
        aabb_overlap(
            Vec3::new(pos.x as f64, pos.y as f64, pos.z as f64),
            Vec3::new(pos.x as f64 + 1.0, pos.y as f64 + 1.0, pos.z as f64 + 1.0),
            player_min(&b.me.pos),
            player_max(&b.me.pos),
        )
    }

    /// Is `pos` part of what the agent itself built (C3)?
    ///
    /// Two independent sources count: the base ledger and perception provenance.
    /// The ledger survives a `Perception::forget_stale` eviction, and provenance
    /// survives a lost anchor, so a wall is protected if *either* remembers it.
    pub fn is_own_structure(&self, b: &Belief, pos: &BlockPos) -> bool {
        b.base.is_own_block(pos)
            || matches!(
                b.world.get(pos).map(|k| k.provenance),
                Some(Provenance::Placed)
            )
    }

    /// Would mining this block ever be possible at all (A4/A5)?
    ///
    /// Air and bedrock-class blocks are out, and so are fluids: `water` has a
    /// hardness of 100 and is technically "breakable" by the formula, but there is
    /// no dig action for a fluid and the server would ignore the packet.
    pub fn is_diggable(&self, props: &BlockProps) -> bool {
        if props.is_air() {
            return false;
        }
        // Zero-hardness attachments (torch, plants) break on the first tick.
        if !props.solid && props.hardness > 0.0 {
            return false;
        }
        props.hardness >= 0.0 && !props.unbreakable
    }

    /// Ticks vanilla would need for this dig, using the held tool and whether the
    /// player is grounded. `None` means unbreakable (A4).
    ///
    /// Exposed so `mc-body` cannot drift from the checker: the body must hold the
    /// button for exactly this long, never less (A2).
    pub fn expected_break_ticks(&self, b: &Belief, target: &BlockPos) -> Option<u32> {
        let known = b.world.get(target)?;
        let props = block_props(&known.id);
        if !self.is_diggable(&props) {
            return None;
        }
        let tool = b
            .inventory
            .selected_item()
            .and_then(|s| tool_props(&s.item));
        let cond = MiningConditions {
            on_ground: b.me.on_ground,
            ..Default::default()
        };
        break_ticks(&props, tool.as_ref(), &cond)
    }

    /// May the agent start/continue digging `target`?
    ///
    /// Order: **reach → observed → breakable → own structure → open face**.
    pub fn check_dig(&self, b: &Belief, target: BlockPos) -> Result<(), Violation> {
        // A1: reach, eye to block centre.
        let distance = self.reach_distance(b, &target);
        if distance > self.rules.reach {
            return Err(self.out_of_reach(distance));
        }

        // C2: the agent may only dig what it has actually observed. There is no
        // other source of positions in `Belief`, so this is also the check that
        // makes x-ray digging impossible rather than merely impolite.
        let Some(known) = b.world.get(&target) else {
            return Err(Violation::DigUnobserved { pos: target });
        };

        // A4/A5: a known-open cell has nothing to remove, and bedrock-class blocks
        // never break.
        if b.world.is_open(&target) || !self.is_diggable(&block_props(&known.id)) {
            return Err(Violation::DigUnbreakable { pos: target });
        }

        // C3: don't eat your own house.
        if self.rules.protect_own_structure && !self.demolition && self.is_own_structure(b, &target)
        {
            return Err(Violation::DigOwnStructure { pos: target });
        }

        // C1: at least one face must be known-open, i.e. the agent can see the
        // block it is mining rather than reaching through a wall.
        if self.rules.require_open_face && self.open_faces(b, &target) == 0 {
            return Err(Violation::DigThroughWall { pos: target });
        }

        Ok(())
    }

    /// May the agent place a block at `target`?
    ///
    /// Order: **reach → occupied → inside self → support**.
    pub fn check_place(&self, b: &Belief, target: BlockPos) -> Result<(), Violation> {
        // A1.
        let distance = self.reach_distance(b, &target);
        if distance > self.rules.reach {
            return Err(self.out_of_reach(distance));
        }

        // A12: the cell must be known to be free. "Known" is deliberate — placing
        // into unobserved space is how a bot builds into terrain it never looked
        // at, and the agent has no business believing a cell is empty because it
        // happens to be.
        if !b.world.is_open(&target) {
            return Err(Violation::PlaceOccupied { pos: target });
        }

        // A13.
        if self.intersects_player(b, &target) {
            return Err(Violation::PlaceInsideSelf { pos: target });
        }

        // A11.
        if !self.has_support(b, &target) {
            return Err(Violation::PlaceNoSupport { pos: target });
        }

        Ok(())
    }

    /// May the agent interact with / attack an entity at `pos` (A16)?
    pub fn check_entity_reach(&self, b: &Belief, pos: Vec3) -> Result<(), Violation> {
        let distance = b.me.eye_pos().distance_to(pos);
        if distance > REACH_ENTITY {
            return Err(self.out_of_reach(distance));
        }
        Ok(())
    }

    /// Is one tick's rotation humanly possible (B4)?
    ///
    /// The metric is the same angular distance `mc-types::Angle` uses, so the cap
    /// here and the aim controller's tolerance cannot disagree. Yaw is compared on
    /// the shortest path: crossing ±180 is a 10° turn, not a 350° one.
    pub fn check_turn(
        &self,
        from_yaw: f32,
        to_yaw: f32,
        from_pitch: f32,
        to_pitch: f32,
    ) -> Result<(), Violation> {
        let turn = turn_degrees(from_yaw, to_yaw, from_pitch, to_pitch);
        if turn > self.rules.max_turn_per_tick {
            return Err(Violation::RotationTooFast {
                deg_per_tick_x10: (turn * 10.0).round() as u32,
            });
        }
        Ok(())
    }

    /// Re-check a whole plan at once. Used as a pre-flight by `mc-body::begin` and
    /// as an invariant assertion by the simulator: a passing run has an empty
    /// result, not a small one (FINDINGS #13).
    pub fn audit(&self, b: &Belief, digs: &[BlockPos], places: &[BlockPos]) -> Vec<Violation> {
        let mut out = Vec::new();
        for d in digs {
            if let Err(v) = self.check_dig(b, *d) {
                out.push(v);
            }
        }
        for p in places {
            if let Err(v) = self.check_place(b, *p) {
                out.push(v);
            }
        }
        out
    }
}

/// Turn size in degrees between two absolute orientations.
pub fn turn_degrees(from_yaw: f32, to_yaw: f32, from_pitch: f32, to_pitch: f32) -> f32 {
    mc_types::Angle::new(from_yaw, from_pitch)
        .angular_distance_to(&mc_types::Angle::new(to_yaw, to_pitch))
}

fn player_min(feet: &Vec3) -> Vec3 {
    let h = PLAYER_WIDTH / 2.0;
    Vec3::new(feet.x - h, feet.y, feet.z - h)
}

fn player_max(feet: &Vec3) -> Vec3 {
    let h = PLAYER_WIDTH / 2.0;
    Vec3::new(feet.x + h, feet.y + PLAYER_HEIGHT, feet.z + h)
}

/// Strict AABB overlap: sharing a face is *not* an overlap.
fn aabb_overlap(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> bool {
    a_min.x < b_max.x
        && a_max.x > b_min.x
        && a_min.y < b_max.y
        && a_max.y > b_min.y
        && a_min.z < b_max.z
        && a_max.z > b_min.z
}

/// Everything `tellcheck` needs: what the agent did, and when it did nothing.
///
/// `violations` must be **empty** in a passing run. A repeated identical string in
/// it is a livelock, not noise — see [`ActionLog::worst_repeat`] and FINDINGS #4.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActionLog {
    pub digs: Vec<BlockPos>,
    pub places: Vec<BlockPos>,
    /// `(from_yaw, to_yaw, from_pitch, to_pitch)` per recorded tick.
    pub turns: Vec<(f32, f32, f32, f32)>,
    pub idle_ticks: BTreeSet<u64>,
    pub total_ticks: u64,
    pub violations: Vec<String>,
    /// Ticks at which the agent attacked, so attack cadence can be audited. A bot
    /// that swings exactly on cooldown has zero variance in its interval and is
    /// trivially detectable; a player is always a little early or late.
    pub attacks: Vec<u64>,
    /// Ticks at which the agent switched hotbar slot, for switch-latency auditing.
    pub hotbar_switches: Vec<u64>,
}

impl ActionLog {
    pub fn new() -> Self {
        ActionLog::default()
    }

    pub fn record_dig(&mut self, pos: BlockPos) {
        self.digs.push(pos);
    }

    pub fn record_place(&mut self, pos: BlockPos) {
        self.places.push(pos);
    }

    pub fn record_turn(&mut self, from_yaw: f32, to_yaw: f32, from_pitch: f32, to_pitch: f32) {
        self.turns.push((from_yaw, to_yaw, from_pitch, to_pitch));
    }

    /// Mark `tick` as one in which the agent emitted no input at all. Humans idle
    /// a measurable fraction of ticks; a bot loop idles ~0% (B5).
    pub fn mark_idle(&mut self, tick: u64) {
        self.idle_ticks.insert(tick);
    }

    /// Record that the loop ran through `tick` (inclusive), so ratios have a
    /// denominator. Called once per tick by the simulator/adapter.
    pub fn advance_to(&mut self, tick: u64) {
        self.total_ticks = self.total_ticks.max(tick + 1);
    }

    pub fn record_attack(&mut self, tick: u64) {
        self.attacks.push(tick);
    }

    pub fn record_hotbar_switch(&mut self, tick: u64) {
        self.hotbar_switches.push(tick);
    }

    pub fn record_violation(&mut self, v: &Violation) {
        self.violations.push(v.to_string());
    }

    pub fn record_violation_str(&mut self, s: impl Into<String>) {
        self.violations.push(s.into());
    }

    /// Fraction of ticks with no input. `0.0` for a log that never ran, so an
    /// empty run is never mistaken for a perfectly busy one.
    pub fn idle_ratio(&self) -> f64 {
        if self.total_ticks == 0 {
            return 0.0;
        }
        self.idle_ticks.len() as f64 / self.total_ticks as f64
    }

    /// No refusals recorded.
    pub fn is_clean(&self) -> bool {
        self.violations.is_empty()
    }

    pub fn event_count(&self) -> usize {
        self.digs.len() + self.places.len() + self.turns.len()
    }

    /// The most repeated violation string and how many times it occurred.
    ///
    /// FINDINGS #4: 300+ copies of one "out of reach" message was the signature of
    /// a brain that re-chose the same unreachable block forever. A stall guard
    /// should read this, not the raw count.
    pub fn worst_repeat(&self) -> Option<(&str, usize)> {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for v in &self.violations {
            match counts.iter_mut().find(|(s, _)| *s == v.as_str()) {
                Some(entry) => entry.1 += 1,
                None => counts.push((v.as_str(), 1)),
            }
        }
        counts.into_iter().max_by_key(|(_, n)| *n)
    }

    /// Bound the log so an unbounded ("forever") run stays flat in memory.
    ///
    /// Keeps the most recent events. `violations` is kept whole on purpose: it must
    /// be empty anyway, and if it is not, truncating it would hide the evidence.
    /// For streaming audits over very long runs, feed [`tellcheck::OnlineStats`]
    /// instead of growing this log.
    pub fn trim_to(&mut self, max_events: usize) {
        fn keep<T>(v: &mut Vec<T>, max: usize) {
            if v.len() > max {
                let drop = v.len() - max;
                v.drain(0..drop);
            }
        }
        keep(&mut self.digs, max_events);
        keep(&mut self.places, max_events);
        keep(&mut self.turns, max_events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_belief::SelfState;
    use mc_types::{BlockId, ItemId};

    /// A belief with the agent standing on the ground at (0.5, 64, 0.5) and a
    /// small observed patch of world: floor at y=63, air at y=64/65.
    fn belief() -> Belief {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        b.me.feet = BlockPos::new(0, 64, 0);
        b.me.on_ground = true;
        for x in -6..=6 {
            for z in -6..=6 {
                b.world.see_block(
                    BlockPos::new(x, 63, z),
                    BlockId::new("grass_block"),
                    0,
                    false,
                );
                b.world
                    .see_block(BlockPos::new(x, 64, z), BlockId::new("air"), 0, true);
                b.world
                    .see_block(BlockPos::new(x, 65, z), BlockId::new("air"), 0, true);
            }
        }
        b
    }

    /// Observe a solid block at `pos` with the six faces around it open.
    fn observed_solid(b: &mut Belief, pos: BlockPos, id: &str) {
        for n in pos.neighbours6() {
            if !b.world.is_known(&n) || b.world.is_open(&n) {
                b.world.see_block(n, BlockId::new("air"), 0, true);
            }
        }
        b.world.see_block(pos, BlockId::new(id), 0, false);
    }

    fn conf() -> Conformance {
        Conformance::strict()
    }

    // ---- A1: reach ----

    #[test]
    fn rules_carry_a_version_and_reach_never_drifts() {
        use mc_knowledge::Version;
        for v in Version::ALL {
            let r = Rules::for_version(v);
            assert_eq!(r.version, v);
            // The published reach for every supported version is 4.5.
            assert_eq!(r.reach, v.block_reach());
            assert_eq!(r.reach, REACH_SURVIVAL);
        }
        assert_eq!(Rules::default().version, Version::Latest);
    }

    #[test]
    fn reach_is_four_and_a_half_blocks_eye_to_centre() {
        assert_eq!(Rules::default().reach, REACH_SURVIVAL);
        assert!((REACH_SURVIVAL - 4.5).abs() < 1e-12);
        assert!((REACH_ENTITY - 3.0).abs() < 1e-12);
        // Eye is 1.62 above the feet, so the metric is not foot-to-centre.
        let b = belief();
        let d = conf().reach_distance(&b, &BlockPos::new(0, 64, 0));
        let expect = Vec3::new(0.5, 65.62, 0.5).distance_to(Vec3::new(0.5, 64.5, 0.5));
        assert!((d - expect).abs() < 1e-9, "{d} vs {expect}");
    }

    #[test]
    fn exactly_at_reach_is_allowed() {
        let mut b = belief();
        let target = BlockPos::new(2, 65, 0);
        observed_solid(&mut b, target, "oak_log");
        // Put the eye exactly 4.5 blocks from the target centre (2.5, 65.5, 0.5).
        b.me.pos = Vec3::new(-2.0, 65.5 - SelfState::EYE_HEIGHT, 0.5);
        let d = conf().reach_distance(&b, &target);
        assert!((d - 4.5).abs() < 1e-12, "expected exactly 4.5, got {d}");
        assert!(conf().within_reach(&b, &target));
        assert!(conf().check_dig(&b, target).is_ok());

        // One thousandth of a block further is a refusal, not a rounding artefact.
        b.me.pos = Vec3::new(-2.001, 65.5 - SelfState::EYE_HEIGHT, 0.5);
        assert!(!conf().within_reach(&b, &target));
        assert!(matches!(
            conf().check_dig(&b, target),
            Err(Violation::OutOfReach { .. })
        ));
    }

    #[test]
    fn just_past_reach_is_refused_with_distance_in_cm() {
        let mut b = belief();
        let target = BlockPos::new(6, 64, 0);
        observed_solid(&mut b, target, "oak_log");
        let d = conf().reach_distance(&b, &target);
        assert!(d > 4.5, "test needs an out-of-reach block, got {d}");
        let err = conf().check_dig(&b, target).unwrap_err();
        match err {
            Violation::OutOfReach { distance_cm } => {
                assert!(
                    (distance_cm as f64 / 100.0 - d).abs() < 0.01,
                    "{distance_cm} vs {d}"
                );
                assert!(distance_cm > 450, "{distance_cm}");
            }
            other => panic!("expected OutOfReach, got {other}"),
        }
    }

    #[test]
    fn reach_can_be_tightened_by_the_rules() {
        let mut b = belief();
        let target = BlockPos::new(4, 65, 0);
        observed_solid(&mut b, target, "oak_log");
        let tight = Conformance::new(Rules {
            reach: 2.0,
            ..Rules::default()
        });
        assert!(matches!(
            tight.check_dig(&b, target),
            Err(Violation::OutOfReach { .. })
        ));
    }

    // ---- C2: never dig what was not observed ----

    #[test]
    fn digging_an_unobserved_block_is_refused() {
        let b = belief();
        // In range, but the cell itself was never seen: the fixture observes
        // y=63..65, so y=66 is outside the agent's knowledge.
        let target = BlockPos::new(2, 66, 0);
        let err = conf().check_dig(&b, target).unwrap_err();
        assert_eq!(err, Violation::DigUnobserved { pos: target });
    }

    #[test]
    fn buried_ore_within_reach_is_still_unobserved() {
        let mut b = belief();
        // Observed floor, and a block *below* it that the agent has no sight of.
        let hidden = BlockPos::new(1, 62, 0);
        assert!(!b.world.is_known(&hidden));
        let err = conf().check_dig(&b, hidden).unwrap_err();
        assert_eq!(err, Violation::DigUnobserved { pos: hidden });
        // Observing it legitimately (as a dig reveal would) makes it legal to
        // consider, though it then fails C1 for want of an open face.
        b.world
            .see_block(hidden, BlockId::new("iron_ore"), 1, false);
        assert_eq!(
            conf().check_dig(&b, hidden).unwrap_err(),
            Violation::DigThroughWall { pos: hidden }
        );
    }

    // ---- A4/A5: breakability ----

    #[test]
    fn bedrock_cannot_be_dug() {
        let mut b = belief();
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "bedrock");
        assert_eq!(
            conf().check_dig(&b, target).unwrap_err(),
            Violation::DigUnbreakable { pos: target }
        );
    }

    #[test]
    fn water_cannot_be_dug() {
        let mut b = belief();
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "water");
        assert_eq!(
            conf().check_dig(&b, target).unwrap_err(),
            Violation::DigUnbreakable { pos: target }
        );
    }

    #[test]
    fn torch_is_diggable_even_though_it_breaks_instantly() {
        let mut b = belief();
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "torch");
        assert!(conf().check_dig(&b, target).is_ok());
        assert_eq!(conf().expected_break_ticks(&b, &target), Some(1));
    }

    #[test]
    fn air_is_not_a_dig_target() {
        let b = belief();
        let target = BlockPos::new(2, 64, 0);
        assert!(b.world.is_open(&target));
        assert_eq!(
            conf().check_dig(&b, target).unwrap_err(),
            Violation::DigUnbreakable { pos: target }
        );
    }

    #[test]
    fn diggability_follows_the_vanilla_break_time() {
        let mut b = belief();
        let stone = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, stone, "stone");
        // By hand: 150 ticks (published table, pinned in mc-knowledge).
        assert_eq!(conf().expected_break_ticks(&b, &stone), Some(150));
        b.inventory.add(ItemId::new("wooden_pickaxe"), 1);
        b.inventory.selected = 0;
        // With a wooden pickaxe: 23 ticks, not 75 (FINDINGS #5).
        assert_eq!(conf().expected_break_ticks(&b, &stone), Some(23));
    }

    #[test]
    fn airborne_mining_is_five_times_slower() {
        let mut b = belief();
        let dirt = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, dirt, "dirt");
        assert_eq!(conf().expected_break_ticks(&b, &dirt), Some(15));
        b.me.on_ground = false;
        assert_eq!(conf().expected_break_ticks(&b, &dirt), Some(75));
    }

    // ---- C1: known-open face ----

    #[test]
    fn open_faces_counts_only_known_open_neighbours() {
        let mut b = belief();
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "oak_log");
        // Five, not six: the cell below it is the observed grass floor.
        assert_eq!(conf().open_faces(&b, &target), 5);
        assert!(!b.world.is_open(&BlockPos::new(2, 63, 0)));

        // Bury it: replace every neighbour with solid stone.
        for n in target.neighbours6() {
            b.world.see_block(n, BlockId::new("stone"), 1, false);
        }
        assert_eq!(conf().open_faces(&b, &target), 0);

        // Unknown neighbours do not count either — only known-open ones. Build a
        // fresh belief so the block is surrounded by cells nobody has observed.
        let mut bare = Belief::new(20);
        let buried = BlockPos::new(-2, 64, 0);
        bare.world
            .see_block(buried, BlockId::new("stone"), 1, false);
        assert_eq!(conf().open_faces(&bare, &buried), 0);
        assert!(matches!(
            conf().check_dig(&bare, buried),
            Err(Violation::DigThroughWall { .. })
        ));
    }

    #[test]
    fn dig_without_an_open_face_is_refused() {
        let mut b = belief();
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "oak_log");
        for n in target.neighbours6() {
            b.world.see_block(n, BlockId::new("stone"), 1, false);
        }
        let err = conf().check_dig(&b, target).unwrap_err();
        assert_eq!(err, Violation::DigThroughWall { pos: target });
        assert!(err.to_string().contains("through a wall"), "{err}");
    }

    #[test]
    fn one_known_open_face_is_enough() {
        let mut b = belief();
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "oak_log");
        for n in target.neighbours6() {
            b.world.see_block(n, BlockId::new("stone"), 1, false);
        }
        assert!(matches!(
            conf().check_dig(&b, target),
            Err(Violation::DigThroughWall { .. })
        ));
        // A single exposed face — as a tunnel front or a dig reveal gives — is
        // enough, because that is the face the agent is looking at.
        b.world
            .see_block(target.offset(0, 0, -1), BlockId::new("air"), 2, true);
        assert!(conf().check_dig(&b, target).is_ok());
    }

    #[test]
    fn open_face_rule_is_ours_and_can_be_lifted() {
        let mut b = belief();
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "oak_log");
        for n in target.neighbours6() {
            b.world.see_block(n, BlockId::new("stone"), 1, false);
        }
        // Vanilla and Grim both allow wall mining; only our rule forbids it.
        let vanilla = Conformance::new(Rules::vanilla_only());
        assert!(vanilla.check_dig(&b, target).is_ok());
        assert!(matches!(
            conf().check_dig(&b, target),
            Err(Violation::DigThroughWall { .. })
        ));
    }

    #[test]
    fn perception_recording_empty_space_is_what_makes_digging_legal() {
        // Regression for FINDINGS #3: a perception layer that stored only solid
        // hits made *every* dig fail C1, and the agent livelocked.
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        let log = BlockPos::new(2, 64, 0);
        // Solid-only perception: the log is known, nothing around it is.
        b.world.see_block(log, BlockId::new("oak_log"), 0, false);
        assert_eq!(conf().open_faces(&b, &log), 0);
        assert!(matches!(
            conf().check_dig(&b, log),
            Err(Violation::DigThroughWall { .. })
        ));
        // Now record the air the same ray traversed.
        b.world
            .see_block(BlockPos::new(1, 64, 0), BlockId::new("air"), 0, true);
        assert_eq!(conf().open_faces(&b, &log), 1);
        assert!(conf().check_dig(&b, log).is_ok());
    }

    // ---- C3: own structure ----

    #[test]
    fn own_structure_is_protected() {
        let mut b = belief();
        let wall = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, wall, "oak_planks");
        b.base.record_built(wall, BlockId::new("oak_planks"));
        assert!(conf().is_own_structure(&b, &wall));
        assert_eq!(
            conf().check_dig(&b, wall).unwrap_err(),
            Violation::DigOwnStructure { pos: wall }
        );
    }

    #[test]
    fn placed_provenance_alone_protects_a_block() {
        let mut b = belief();
        let wall = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, wall, "oak_planks");
        // Anchor lost, ledger empty, but perception remembers who placed it.
        b.world.remember_placed(wall, BlockId::new("oak_planks"), 1);
        assert!(conf().is_own_structure(&b, &wall));
        assert!(matches!(
            conf().check_dig(&b, wall),
            Err(Violation::DigOwnStructure { .. })
        ));
    }

    #[test]
    fn demolition_intent_allows_own_structure() {
        let mut b = belief();
        let wall = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, wall, "oak_planks");
        b.base.record_built(wall, BlockId::new("oak_planks"));
        assert!(conf().with_demolition(true).check_dig(&b, wall).is_ok());

        let mut c = conf();
        c.set_demolition(true);
        assert!(c.demolition_allowed());
        assert!(c.check_dig(&b, wall).is_ok());
        c.set_demolition(false);
        assert!(matches!(
            c.check_dig(&b, wall),
            Err(Violation::DigOwnStructure { .. })
        ));
    }

    #[test]
    fn protection_can_be_disabled_by_rule() {
        let mut b = belief();
        let wall = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, wall, "oak_planks");
        b.base.record_built(wall, BlockId::new("oak_planks"));
        let lax = Conformance::new(Rules {
            protect_own_structure: false,
            ..Rules::default()
        });
        assert!(lax.check_dig(&b, wall).is_ok());
    }

    // ---- check_dig order ----

    #[test]
    fn dig_check_order_reach_first() {
        let b = belief();
        // Far away, never observed, and (if it were) unbreakable: reach wins.
        let target = BlockPos::new(50, 64, 0);
        assert!(matches!(
            conf().check_dig(&b, target),
            Err(Violation::OutOfReach { .. })
        ));
    }

    #[test]
    fn dig_check_order_unobserved_before_wall() {
        let mut b = belief();
        // Unobserved *and* fully enclosed by known stone: C2 fires before C1.
        let target = BlockPos::new(2, 66, 0);
        for n in target.neighbours6() {
            b.world.see_block(n, BlockId::new("stone"), 1, false);
        }
        assert_eq!(
            conf().check_dig(&b, target).unwrap_err(),
            Violation::DigUnobserved { pos: target }
        );
    }

    #[test]
    fn dig_check_order_unbreakable_before_wall() {
        let mut b = belief();
        // Enclosed bedrock: breakability fires before C1.
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "bedrock");
        for n in target.neighbours6() {
            b.world.see_block(n, BlockId::new("stone"), 1, false);
        }
        assert_eq!(
            conf().check_dig(&b, target).unwrap_err(),
            Violation::DigUnbreakable { pos: target }
        );
    }

    #[test]
    fn dig_check_order_own_before_wall() {
        let mut b = belief();
        // Own wall, fully enclosed: C3 fires before C1.
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "oak_planks");
        b.base.record_built(target, BlockId::new("oak_planks"));
        for n in target.neighbours6() {
            b.world.see_block(n, BlockId::new("stone"), 1, false);
        }
        assert_eq!(
            conf().check_dig(&b, target).unwrap_err(),
            Violation::DigOwnStructure { pos: target }
        );
    }

    // ---- A11/A12/A13: placement ----

    #[test]
    fn placement_needs_a_known_solid_neighbour() {
        let mut b = belief();
        // Floating in observed air with only air around it.
        let target = BlockPos::new(2, 65, 0);
        assert!(b.world.is_open(&target));
        assert!(!conf().has_support(&b, &target));
        assert_eq!(
            conf().check_place(&b, target).unwrap_err(),
            Violation::PlaceNoSupport { pos: target }
        );

        // Give it a floor.
        b.world
            .see_block(BlockPos::new(2, 64, 0), BlockId::new("stone"), 1, false);
        assert!(conf().has_support(&b, &target));
        assert_eq!(
            conf().support_neighbour(&b, &target),
            Some(BlockPos::new(2, 64, 0))
        );
        assert!(conf().check_place(&b, target).is_ok());
    }

    #[test]
    fn unknown_neighbour_is_not_support() {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        let target = BlockPos::new(2, 64, 0);
        b.world.see_block(target, BlockId::new("air"), 0, true);
        // The cell itself is known free, but nothing around it has been observed,
        // so there is no support to attach to.
        assert!(b.world.is_open(&target));
        assert_eq!(conf().open_faces(&b, &target), 0);
        assert!(!conf().has_support(&b, &target));
        assert!(matches!(
            conf().check_place(&b, target),
            Err(Violation::PlaceNoSupport { .. })
        ));
    }

    #[test]
    fn open_neighbour_is_not_support() {
        let b = belief();
        let target = BlockPos::new(2, 65, 0);
        // Everything around it is known air.
        assert!(b.world.is_open(&target));
        assert!(!conf().has_support(&b, &target));
    }

    #[test]
    fn water_does_not_support() {
        let mut b = belief();
        let target = BlockPos::new(2, 65, 0);
        b.world
            .see_block(BlockPos::new(2, 64, 0), BlockId::new("water"), 1, false);
        assert!(b.world.is_known(&BlockPos::new(2, 64, 0)));
        assert!(!conf().has_support(&b, &target));
    }

    #[test]
    fn torch_does_not_support() {
        let mut b = belief();
        let target = BlockPos::new(2, 65, 0);
        b.world
            .see_block(BlockPos::new(2, 64, 0), BlockId::new("torch"), 1, false);
        assert!(!conf().has_support(&b, &target));
    }

    #[test]
    fn cannot_place_into_a_known_block() {
        let mut b = belief();
        let target = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, target, "stone");
        assert_eq!(
            conf().check_place(&b, target).unwrap_err(),
            Violation::PlaceOccupied { pos: target }
        );
    }

    #[test]
    fn cannot_place_into_unobserved_space() {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        let target = BlockPos::new(2, 64, 0);
        // Support exists, but the cell itself was never observed, so the agent
        // cannot claim it is free.
        b.world
            .see_block(BlockPos::new(2, 63, 0), BlockId::new("stone"), 0, false);
        assert!(conf().has_support(&b, &target));
        assert_eq!(
            conf().check_place(&b, target).unwrap_err(),
            Violation::PlaceOccupied { pos: target }
        );
    }

    #[test]
    fn cannot_place_inside_own_body() {
        let b = belief();
        // The agent's feet cell: known air, supported by the ground it stands on.
        let feet = BlockPos::new(0, 64, 0);
        assert!(b.world.is_open(&feet));
        assert!(conf().has_support(&b, &feet));
        assert!(conf().intersects_player(&b, &feet));
        assert_eq!(
            conf().check_place(&b, feet).unwrap_err(),
            Violation::PlaceInsideSelf { pos: feet }
        );
    }

    #[test]
    fn head_height_cell_is_refused() {
        let b = belief();
        // Feet at y=64, eye at 65.62, head top at 65.8: the y=65 cell is inside.
        let head = BlockPos::new(0, 65, 0);
        assert!(conf().intersects_player(&b, &head));
        assert!(matches!(
            conf().check_place(&b, head),
            Err(Violation::PlaceInsideSelf { .. })
        ));
    }

    #[test]
    fn block_above_the_head_is_allowed() {
        let b = belief();
        let above = BlockPos::new(0, 66, 0);
        assert!(!conf().intersects_player(&b, &above));
    }

    #[test]
    fn aabb_touching_but_not_overlapping_is_allowed() {
        let mut b = belief();
        // Player box spans x in [0.2, 0.8]. The x=-1 cell ends exactly at 0.0 and
        // the x=1 cell starts exactly at 1.0: both share nothing.
        assert!(!conf().intersects_player(&b, &BlockPos::new(-1, 64, 0)));
        assert!(!conf().intersects_player(&b, &BlockPos::new(1, 64, 0)));
        // The cell the player stands *on* shares only the y=64 face.
        assert!(!conf().intersects_player(&b, &BlockPos::new(0, 63, 0)));
        // Sanity: the box is the vanilla 0.6 x 1.8.
        assert!((PLAYER_WIDTH - 0.6).abs() < 1e-12);
        assert!((PLAYER_HEIGHT - 1.8).abs() < 1e-12);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        assert!(conf().intersects_player(&b, &BlockPos::new(0, 64, 0)));
    }

    #[test]
    fn place_check_order_reach_first() {
        let mut b = belief();
        let far = BlockPos::new(40, 64, 0);
        b.world.see_block(far, BlockId::new("stone"), 0, false);
        assert!(matches!(
            conf().check_place(&b, far),
            Err(Violation::OutOfReach { .. })
        ));
    }

    #[test]
    fn place_check_order_occupied_before_support() {
        let mut b = belief();
        // Occupied *and* unsupported (surrounded by air): A12 fires first.
        let target = BlockPos::new(2, 65, 0);
        b.world.see_block(target, BlockId::new("stone"), 1, false);
        assert_eq!(
            conf().check_place(&b, target).unwrap_err(),
            Violation::PlaceOccupied { pos: target }
        );
    }

    #[test]
    fn place_check_order_self_before_support() {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        // Known-free cell inside the body with no support at all.
        let feet = BlockPos::new(0, 64, 0);
        b.world.see_block(feet, BlockId::new("air"), 0, true);
        assert!(!conf().has_support(&b, &feet));
        assert_eq!(
            conf().check_place(&b, feet).unwrap_err(),
            Violation::PlaceInsideSelf { pos: feet }
        );
    }

    // ---- A16: entity reach ----

    #[test]
    fn entity_reach_is_three_blocks() {
        let b = belief();
        let eye = b.me.eye_pos();
        let near = eye + Vec3::new(2.9, 0.0, 0.0);
        let far = eye + Vec3::new(3.1, 0.0, 0.0);
        assert!(conf().check_entity_reach(&b, near).is_ok());
        assert!(matches!(
            conf().check_entity_reach(&b, far),
            Err(Violation::OutOfReach { .. })
        ));
        // Entity reach is tighter than block reach: 4.0 blocks is legal to dig but
        // not to hit.
        let mid = eye + Vec3::new(4.0, 0.0, 0.0);
        assert!(conf().check_entity_reach(&b, mid).is_err());
    }

    // ---- B4: rotation cap ----

    #[test]
    fn turn_under_the_cap_is_allowed() {
        assert_eq!(Rules::default().max_turn_per_tick, MAX_TURN_PER_TICK);
        assert!(conf().check_turn(0.0, 45.0, 0.0, -20.0).is_ok());
        // 110 exactly is allowed; the cap is inclusive.
        assert!(conf().check_turn(0.0, 110.0, 0.0, 0.0).is_ok());
    }

    #[test]
    fn turn_over_the_cap_is_refused() {
        let err = conf().check_turn(0.0, 179.0, 0.0, 0.0).unwrap_err();
        match err {
            Violation::RotationTooFast { deg_per_tick_x10 } => {
                assert!((deg_per_tick_x10 as f32 / 10.0 - 179.0).abs() < 0.05);
            }
            other => panic!("expected RotationTooFast, got {other}"),
        }
        // Pitch-only snaps count too.
        assert!(matches!(
            conf().check_turn(0.0, 0.0, -80.0, 80.0),
            Err(Violation::RotationTooFast { .. })
        ));
        // Combined yaw+pitch is measured as one angular distance.
        assert!(matches!(
            conf().check_turn(0.0, 90.0, 0.0, 70.0),
            Err(Violation::RotationTooFast { .. })
        ));
    }

    #[test]
    fn yaw_wrap_is_not_a_fast_turn() {
        // Crossing ±180 is a 20 degree turn, not 340.
        assert!(conf().check_turn(170.0, -170.0, 0.0, 0.0).is_ok());
        assert!((turn_degrees(170.0, -170.0, 0.0, 0.0) - 20.0).abs() < 1e-3);
        assert!((turn_degrees(-179.5, 179.5, 0.0, 0.0) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn turn_cap_matches_the_aim_controllers_metric() {
        // `mc-body` aims with `Angle::angular_distance_to`; the cap must use the
        // same metric or the two disagree about what a "turn" is.
        let from = mc_types::Angle::new(12.0, -30.0);
        let to = mc_types::Angle::new(20.0, -25.0);
        let d = turn_degrees(from.yaw(), to.yaw(), from.pitch(), to.pitch());
        assert!((d - from.angular_distance_to(&to)).abs() < 1e-5);
    }

    // ---- audit ----

    #[test]
    fn audit_of_a_legal_plan_is_empty() {
        let mut b = belief();
        let log = BlockPos::new(2, 64, 0);
        observed_solid(&mut b, log, "oak_log");
        let spot = BlockPos::new(2, 64, 1);
        assert!(b.world.is_open(&spot));
        assert!(conf().audit(&b, &[log], &[spot]).is_empty());
    }

    #[test]
    fn audit_collects_every_violation_in_order() {
        let b = belief();
        let unobserved = BlockPos::new(2, 66, 0);
        let far = BlockPos::new(60, 64, 0);
        let unsupported = BlockPos::new(2, 65, 0);
        let v = conf().audit(&b, &[unobserved, far], &[unsupported]);
        assert_eq!(v.len(), 3);
        // Digs are audited before places, each in the order given.
        assert_eq!(v[0], Violation::DigUnobserved { pos: unobserved });
        assert!(matches!(v[1], Violation::OutOfReach { .. }));
        assert_eq!(v[2], Violation::PlaceNoSupport { pos: unsupported });
    }

    // ---- ActionLog ----

    #[test]
    fn idle_ratio_is_measured_over_total_ticks() {
        let mut log = ActionLog::new();
        assert_eq!(log.total_ticks, 0);
        log.advance_to(99);
        assert_eq!(log.total_ticks, 100);
        for t in 0..25 {
            log.mark_idle(t * 4);
        }
        assert!((log.idle_ratio() - 0.25).abs() < 1e-12);
        // Re-marking the same tick does not double count.
        log.mark_idle(0);
        assert!((log.idle_ratio() - 0.25).abs() < 1e-12);
    }

    #[test]
    fn empty_log_idle_ratio_is_zero() {
        let log = ActionLog::new();
        assert_eq!(log.idle_ratio(), 0.0);
        assert!(log.is_clean());
        assert_eq!(log.worst_repeat(), None);
        assert_eq!(log.event_count(), 0);
    }

    #[test]
    fn clean_log_is_clean() {
        let mut log = ActionLog::new();
        log.record_dig(BlockPos::new(1, 64, 1));
        log.record_place(BlockPos::new(1, 64, 2));
        log.record_turn(0.0, 1.2288, 0.0, 0.0);
        assert!(log.is_clean());
        log.record_violation(&Violation::DigThroughWall {
            pos: BlockPos::new(1, 64, 1),
        });
        assert!(!log.is_clean());
        assert_eq!(log.violations.len(), 1);
        assert!(
            log.violations[0].contains("through a wall"),
            "{}",
            log.violations[0]
        );
    }

    #[test]
    fn repeated_violation_is_detected() {
        // FINDINGS #4: 300+ copies of one message was the livelock signature.
        let mut log = ActionLog::new();
        for _ in 0..300 {
            log.record_violation(&Violation::OutOfReach { distance_cm: 464 });
        }
        log.record_violation(&Violation::DigThroughWall {
            pos: BlockPos::new(0, 64, 0),
        });
        let (msg, n) = log.worst_repeat().unwrap();
        assert_eq!(n, 300);
        assert!(msg.contains("out of reach (4.64 blocks)"), "{msg}");
        assert_eq!(log.violations.len(), 301);
    }

    #[test]
    fn violation_codes_are_stable_and_distinct() {
        let all = [
            Violation::OutOfReach { distance_cm: 1 },
            Violation::DigUnobserved {
                pos: BlockPos::new(0, 0, 0),
            },
            Violation::DigThroughWall {
                pos: BlockPos::new(0, 0, 0),
            },
            Violation::PlaceNoSupport {
                pos: BlockPos::new(0, 0, 0),
            },
            Violation::PlaceInsideSelf {
                pos: BlockPos::new(0, 0, 0),
            },
            Violation::PlaceOccupied {
                pos: BlockPos::new(0, 0, 0),
            },
            Violation::DigOwnStructure {
                pos: BlockPos::new(0, 0, 0),
            },
            Violation::DigUnbreakable {
                pos: BlockPos::new(0, 0, 0),
            },
            Violation::RotationTooFast {
                deg_per_tick_x10: 1,
            },
        ];
        let mut codes: Vec<&str> = all.iter().map(|v| v.code()).collect();
        let before = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), before, "codes must be distinct");
        for v in &all {
            assert!(!v.to_string().is_empty());
        }
    }

    #[test]
    fn trim_bounds_memory_and_keeps_the_evidence() {
        let mut log = ActionLog::new();
        for i in 0..1000 {
            log.record_turn(0.0, i as f32, 0.0, 0.0);
            log.record_dig(BlockPos::new(i, 64, 0));
        }
        log.record_violation_str("boom");
        log.trim_to(10);
        assert_eq!(log.turns.len(), 10);
        assert_eq!(log.digs.len(), 10);
        assert_eq!(log.turns[0].1, 990.0, "keeps the most recent events");
        assert_eq!(log.violations.len(), 1, "violations are never trimmed away");
    }
}
