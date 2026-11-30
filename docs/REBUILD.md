# Rebuild guide

Concrete, code-level notes for recreating the crates that were lost. Written so a
future session (or a different engineer) can reproduce them without rediscovering
the bugs in `FINDINGS.md`.

Read `SPEC.md` first for the invariants, then this for the shape of the code.

---

## `mc-conformance` (rebuilt — 90 unit + 8 integration tests)

**Status: done**, at commit `mc-conformance: hard vanilla rules and the tellcheck
auditor`. The API below is what was specified, and is what was built — with four
deliberate additions, each marked ▶ and each explained further down.

Two modules: `lib.rs` (hard rules) and `tellcheck.rs` (distribution auditing), plus
`tests/api.rs` which exercises the documented surface from outside the crate the way
`mc-body` will.

```rust
// lib.rs
pub const REACH_SURVIVAL: f64 = 4.5;
pub const REACH_ENTITY: f64 = 3.0;

pub enum Violation {
    OutOfReach { distance_cm: u32 },
    DigUnobserved { pos: BlockPos },
    DigThroughWall { pos: BlockPos },
    PlaceNoSupport { pos: BlockPos },
    PlaceInsideSelf { pos: BlockPos },
    PlaceOccupied { pos: BlockPos },
    DigOwnStructure { pos: BlockPos },
    DigUnbreakable { pos: BlockPos },
    RotationTooFast { deg_per_tick_x10: u32 },
}

pub struct Rules {
    pub reach: f64,                    // 4.5
    pub max_turn_per_tick: f32,        // 110.0
    pub require_open_face: bool,       // true
    pub protect_own_structure: bool,   // true
}

pub struct Conformance { rules: Rules }
impl Conformance {
    pub fn check_dig(&self, b: &Belief, target: BlockPos) -> Result<(), Violation>;
    pub fn check_place(&self, b: &Belief, target: BlockPos) -> Result<(), Violation>;
    pub fn check_turn(&self, from_yaw: f32, to_yaw: f32, from_pitch: f32, to_pitch: f32) -> Result<(), Violation>;
    pub fn open_faces(&self, b: &Belief, pos: &BlockPos) -> usize;
    pub fn audit(&self, b: &Belief, digs: &[BlockPos], places: &[BlockPos]) -> Vec<Violation>;
    // ▶ A16 needs a home, and CONFORMANCE.md assigns it to this crate.
    pub fn check_entity_reach(&self, b: &Belief, pos: Vec3) -> Result<(), Violation>;
    // ▶ mc-body must hold the button for exactly the vanilla duration (A2).
    pub fn expected_break_ticks(&self, b: &Belief, target: &BlockPos) -> Option<u32>;
    // ▶ mc-body re-validates every tick; C3 needs a togglable intent.
    pub fn with_demolition(self, allow: bool) -> Self;
    pub fn set_demolition(&mut self, allow: bool);
}

pub struct ActionLog {
    pub digs: Vec<BlockPos>,
    pub places: Vec<BlockPos>,
    pub turns: Vec<(f32, f32, f32, f32)>,   // from_yaw, to_yaw, from_pitch, to_pitch
    pub idle_ticks: BTreeSet<u64>,
    pub total_ticks: u64,
    pub violations: Vec<String>,            // must be EMPTY in a passing run
}
impl ActionLog {
    pub fn idle_ratio(&self) -> f64;
    // ▶ FINDINGS #4: a repeated refusal is a livelock, so name it.
    pub fn worst_repeat(&self) -> Option<(&str, usize)>;
    // ▶ "Forever" needs every store bounded; violations are never trimmed.
    pub fn trim_to(&mut self, max_events: usize);
}
```

Check order inside `check_dig` matters for the tests: **reach → known-at-all →
not-open → own-structure → open-face**.

`check_place` order: reach → occupied → inside-self → has-support.

`tellcheck.rs`:

```rust
pub struct Stat { pub name: &'static str, pub value: f64, pub min: f64, pub max: f64 }
impl Stat { pub fn passes(&self) -> bool; }

pub struct TellReport { pub stats: Vec<Stat> }
impl TellReport { pub fn is_clean(&self) -> bool; pub fn failures(&self) -> Vec<&Stat>; pub fn render(&self) -> String; }

pub struct OnlineStats { /* Welford: n, mean, m2 */ }
impl OnlineStats { pub fn push(&mut self, x: f64); pub fn mean(&self) -> f64; pub fn std_dev(&self) -> f64; }

pub fn analyse(log: &ActionLog, lattice: &MouseLattice) -> TellReport;
pub fn interval_variance_is_human(intervals_ticks: &[f64]) -> Stat;
// ▶ lattice auditing needs a magnitude-aware tolerance (FINDINGS #1a) and pitch
//   needs a clamp allowance (FINDINGS #1b); these are the primitives for both.
pub fn lattice_tolerance(from_deg: f32, to_deg: f32) -> f64;
pub fn yaw_on_lattice(l: &MouseLattice, from_yaw: f32, to_yaw: f32) -> bool;
pub fn pitch_on_lattice(l: &MouseLattice, from_pitch: f32, to_pitch: f32) -> bool;
```

Bands used (from `CONFORMANCE.md` B1–B9):

| stat | min | max |
|---|---|---|
| `off_lattice_rotation_ratio` | 0 | 1e-6 |
| `sub_pixel_rotation_ratio` | 0 | 1e-6 |
| `mean_abs_turn_deg` | 0.5 | 45 |
| `turn_std_dev_deg` | 0.05 | 200 |
| `turn_coefficient_of_variation` | 0.05 | 10 |
| `max_turn_deg_per_tick` | 0 | 110 |
| `idle_tick_ratio` | 0.02 | 0.95 |
| `digs_per_100_ticks` | 0 | 40 |
| `action_interval_coefficient_of_variation` | 0.02 | 10 |

Use Welford's algorithm, not a Vec of samples: a 24-hour run must not grow memory.

### What the rebuild learned (carry these forward)

* **The lattice audit must not use `MouseLattice::is_on_lattice` directly.** It has
  a fixed `1e-5` tolerance and a delta recovered from two absolute `f32` angles can
  be off by 2.3e-5, so 0.94% of *legal* turns are rejected. Use
  `tellcheck::lattice_tolerance`. Full story: FINDINGS #1a.
* **Pitch needs a clamp allowance, yaw must never get one.** FINDINGS #1b.
* **Turn statistics must exclude non-movements.** Averaging 0° idle ticks into
  `mean_abs_turn_deg` makes calmer agents fail B3. FINDINGS #13.
* **Cadence comes from idle-tick gaps** because the documented `ActionLog` has no
  per-action timestamps. `mc-body` will have them and should call
  `interval_variance_is_human` directly.
* **`is_diggable` is a whitelist, not `break_ticks().is_some()`.** The formula says
  water is breakable (hardness 100); there is no dig action for it.
* **Rules are separable from audits.** `Rules::vanilla_only()` exists so a test can
  prove C1/C3 are ours and not vanilla's; do not fold them into one flag.
* **`ActionLog` cannot derive `Eq`** — it contains `f32` turns. `PartialEq` only.

---

## `mc-body` (rebuilt — 58 tests, 3 bug fixes carried)

Modules: `rng.rs`, `profile.rs`, `aim.rs`, `walk.rs`, `exec.rs`.

### `rng.rs`

xoshiro256** seeded through SplitMix64. API: `from_seed`, `next_u64`, `next_f64`,
`range_f64`, `range_i32`, `next_normal` (Box-Muller), `normal_clamped`, `chance`.
All randomness in the agent goes through this so replays are bit-exact.

### `profile.rs`

```rust
pub struct ReactionModel { pub median_ms: f64 /*250*/, pub sigma: f64 /*0.28*/, pub min_ms: f64 /*120*/ }
impl ReactionModel {
    pub fn sample_ms(&self, rng: &mut Rng) -> f64      // log-normal: median * exp(sigma*z)
    pub fn sample_alert_ms(&self, rng: &mut Rng) -> f64 // *0.72
}

pub struct AimProfile {
    pub gain: f64,               // 0.35
    pub overshoot_fraction: f64, // 0.14
    pub overshoot_chance: f64,   // 0.25
    pub tremor_deg: f64,         // 0.12
    pub pause_chance: f64,       // 0.18
    pub pause_ms: (f64, f64),    // (40, 130)
}

pub struct InputProfile {
    pub click_interval_ms: (f64, f64), // (90, 220)
    pub mistake_chance: f64,           // 0.02
    pub gui_read_ms: (f64, f64),       // (180, 520)
    pub idle_chance_per_sec: f64,      // 0.06
    pub idle_ms: (f64, f64),           // (600, 2600)
}

pub struct WalkProfile {
    pub waypoint_slack: f64,      // 0.35
    pub wobble: f64,              // 0.11
    pub look_around_chance: f64,  // 0.10
    pub jump_chance: f64,         // 0.04
    pub sprint_chance: f64,       // 0.35
}

pub struct HumanProfile { reaction, aim, input, walk }
impl HumanProfile { pub fn cautious() -> Self }  // slower + more variable
```

Test that matters: sample 20 000 reaction times and assert **mean > median**
(right-skewed) and coefficient of variation > 0.2.

### `aim.rs`

```rust
pub struct AimController { current: Angle, profile: AimProfile, lattice: MouseLattice,
                           pause_remaining: u32, tremor_phase: f64, overshot: bool }
pub struct AimStep { new_angle: Angle, yaw_delta: f32, pitch_delta: f32,
                     paused: bool, error_deg: f32, converged: bool }

impl AimController {
    pub fn step(&mut self, target: Angle, max_turn_deg: f32, tick_rate: u32, rng: &mut Rng) -> AimStep;
    pub fn step_at(&mut self, eye: Vec3, target: Vec3, max_turn_deg: f32, tick_rate: u32, rng: &mut Rng) -> AimStep;
    pub fn tolerance_deg(&self) -> f32; // 1.2
}
```

**Non-negotiable details:**

1. Every emitted delta goes through `lattice.quantize(...)`. Never emit a raw float.
2. Tremor is **scaled by error**: `let scale = (err / 8.0).min(1.0);` — otherwise it
   is an integrator and the aim random-walks away (FINDINGS #6).
3. Apply the rate limit before quantising, and reproject the vector if it exceeds
   `max_turn_deg`.

Tests: reach a target within tolerance in >3 ticks; every delta on-lattice; never
exceed the cap; delta magnitudes have variation (CoV > 0.05); pauses occur; same
seed ⇒ identical trace.

### `walk.rs`

```rust
pub const EYE_HEIGHT: f64 = 1.62;

pub enum Key { Forward, Back, Left, Right, Jump, Sneak, Sprint }
pub struct Input { pub keys: Vec<Key>, pub use_item: bool, pub attack: bool }

pub struct Walker { profile, waypoint, pause_ticks, wobble_offset, stuck_ticks, last_pos: Option<Vec3> }
pub struct WalkOutput { pub input: Input, pub look_at: Vec3, pub arrived: bool, pub stuck: bool }

impl Walker { pub fn tick(&mut self, pos: Vec3, path: &[Vec3], rng: &mut Rng, tick_rate: u32) -> WalkOutput; }
```

**Non-negotiable details:**

1. `look_at` is computed on the **horizontal plane then raised to eye height**.
   Pointing at foot-level targets makes the agent pitch ~45–70° down and walk into
   the ground (FINDINGS #7).
2. Stuck detection uses **position delta from the first tick onwards**:
   `last_pos: Option<Vec3>`, incremented when `pos.distance_to(prev) < 0.005`,
   threshold `2 * tick_rate` ticks. Do not gate it on `waypoint > 0`
   (FINDINGS #8).
3. Advance waypoints with slack (`waypoint_slack.max(0.25)` horizontally, ≤1.2
   vertically) so corners are cut like a person's.
4. Wobble: decaying random walk clamped to ±`profile.wobble`.

Tests: reaches the end of a straight path; idle ratio < 0.35 (not choppy); no
single idle run > 90 ticks (no freeze); look target is ahead *and* near eye height;
stuck reported when the position never changes.

### `exec.rs`

```rust
pub enum Activity { Idle, Walking, Aiming, Digging{progress_ticks,needed}, Placing,
                    Crafting{ticks_left}, Smelting{ticks_left}, Eating{ticks_left},
                    Attacking, Done, Failed(String) }
pub struct Status { pub activity: Activity, pub finished: bool, pub failed: bool, pub note: String }
pub struct MotorOutput { pub input: Input, pub angle: Angle, pub break_target: Option<BlockPos>,
                         pub place_target: Option<BlockPos>, pub place_item: Option<ItemId> }

pub struct Body { conformance, log, profile, lattice, aim, walker, current: Option<(Intent, ExecState)> }

impl Body {
    pub fn begin(&mut self, intent: Intent, b: &Belief, rng: &mut Rng, tick_rate: u32) -> bool;
    pub fn tick(&mut self, b: &Belief, path: Option<&[Vec3]>, rng: &mut Rng, tick_rate: u32) -> (MotorOutput, Status);
}
```

`begin` runs the conformance pre-flight and returns `false` if the intent is
illegal — the caller must then report failure to the brain so it replans, or the
agent livelocks.

`tick`, per intent type:

* **Dig** — aim at the block centre until `converged`; then re-validate
  conformance *every tick* (reach can change as the player drifts); count dig
  ticks against `break_ticks(block_props, held_tool, MiningConditions::grounded())`
  from `mc-knowledge`; emit `use_item: true` while digging; finish on the exact
  tick count.
* **Place** — aim at the target, re-validate, emit `use_item: true` with
  `place_target`.
* **Walk/Explore/Flee** — drive the `Walker`, aim at `look_at`.
* **Attack** — aim at chest height (`pos.y + 1.2`), not the entity origin.
* **Eat** — hold use for 32 ticks.
* **Craft/Smelt** — countdown derived from `InputProfile` timings.
* **Idle** — finish after `ticks`.

Reaction delay: sample at `begin`, and emit an idle tick until it expires. This is
what makes "zero reaction time" impossible.

---

## `mc-brain` (rebuilt — 55 tests, `approach_or_dig` present)

Modules: `intent.rs`, `progression.rs`, `reflex.rs`, `lib.rs`.

### `intent.rs`

The `Intent` enum as in `SPEC.md`, plus `estimated_ticks()` (a rough lower bound,
used to expire in-flight intents so a stuck action is reconsidered).

### `progression.rs`

`Milestone` enum in order; `Holdings::read(&Belief)` normalised across log species;
`current_milestone(&Holdings)` as a pure decision tree; `Needs` budget
(24 logs, 48 cobble, 32 raw iron…).

Careful: a crafting table counts as available if it is **in the inventory or in
`base.built` or in a known container** — once placed it leaves the inventory, and
forgetting that makes the bot craft endless tables.

### `reflex.rs`

`evaluate(&Belief) -> Reflex` with the fixed priority list from `SPEC.md`, and
`is_night(&Belief)` reading `notes["time_of_day"]` (night is `t % 24000 >= 13000`).

Test ordering explicitly: lava underfoot **and** a visible log ⇒ must flee, not
chop.

### `lib.rs`

```rust
impl Brain {
    pub fn decide(&mut self, b: &Belief) -> Decision;
    pub fn on_intent_done(&mut self);
    pub fn on_intent_failed(&mut self);
    pub fn current_intent(&self) -> Option<&Intent>;
}
```

Order inside `decide`: reflexes → in-flight (if not expired) → progression.
`decide` must be a **pure function of `Belief`** apart from the in-flight record;
that is what the determinism and blindness tests rely on.

**`approach_or_dig` is not optional.** Without it the brain issues digs at
unreachable blocks, every one is refused, and it retries the same block forever —
300+ identical violations in one run (FINDINGS #4).

```rust
fn approach_or_dig(&self, b: &Belief, id: &BlockId, verb: &str) -> Option<Decision> {
    let known = b.world.find_known(id);
    if known.is_empty() { return None; }
    let eye = b.me.eye_pos();
    // nearest within REACH -> Dig
    // otherwise GoTo a position adjacent to the nearest
}
```

Also: `find_place_spot` must check reach, openness, not-inside-self, **and** a
known solid neighbour.

---

## `apps/sim` (rebuilt — 26 tests, progression proven)

`world.rs` (voxel map + `WorldView`), `player.rs` (physics), `agent.rs` (loop).

`World`: `superflat(size, ground_y, trees)` and `mining_world(...)` seeded with
deterministic ore; `is_standable`, `surface_y`, `count`.

`PlayerSim`: vanilla-ish constants (`WALK_SPEED 0.2158`, `SPRINT_MULTIPLIER 1.3`,
`GRAVITY 0.08`, `EYE_HEIGHT 1.62`, `WIDTH 0.6`, `HEIGHT 1.8`). Resolve movement
**per axis** so the player slides along walls instead of stopping dead, and apply a
severe air-control penalty so bunny-hopping is not a free speed boost. Enforce
reach on break and support on place — the simulator must be able to *reject*
illegal actions, otherwise it cannot catch violations.

`AgentLoop::step` order (this exact order matters):

```
1. sync self-state from the player
2. perceive  (immutable borrow of world)
3. decide
4. begin body if the intent changed; if refused -> brain.on_intent_failed(), return
5. build path for movement intents
6. body.tick
7. apply: capture block id BEFORE physics; player.step(); then credit drops
8. brain.on_intent_done/failed
9. trace + tick++
```

**Capture drops before `player.step()`** or the inventory stays empty forever
(FINDINGS #9).

---

## `apps/bot` (written — session layer tested, live transport never run)

Nested workspace. Only crate allowed to depend on `azalea`, and only behind an
off-by-default `live` feature. **Read `docs/STATUS.md` first**: azalea 0.16 needs a
**nightly** toolchain (simdnbt uses `#![feature]`), pulls 891 crates, and nothing here
has ever been compiled against it or run against a server.

The crate is split so the untestable part is as small as possible:

* `session.rs` — join, lobby, ask-a-human, backoff, death/respawn. Pure logic over
  `Transport` frames. **Tested** (25 unit + 6 integration).
* `transport.rs` — the one trait that touches the network, plus a full in-memory
  fake so tests never need a socket.
* `adapter.rs` — `WorldView` over a transport, and `MotorOutput` → network input.
  It does **not** re-quantise the angle: `mc-body` already put it on the mouse
  lattice, and a second quantiser is a second place for that rule to rot.
* `live.rs` — the azalea shell, `cfg(feature = "live")`, never executed.

```rust
struct AzaleaWorld<'a> { /* client handle */ }
impl WorldView for AzaleaWorld<'_> {
    fn block(&self, pos: &BlockPos) -> Option<BlockId>;   // None if chunk unloaded
    fn entities_near(&self, center: Vec3, radius: f64) -> Vec<(u32, EntityKind, Vec3)>;
}
```

Input mapping: `MotorOutput.input.keys` → azalea's movement state; `angle` →
look rotation (already on-lattice); `use_item`/`attack` → swing; `break_target` →
start/stop digging. Feed the real `Belief.me` (position, health, inventory) in each
tick.

Open question to spike first: **can azalea's tick loop be driven externally?**
Accelerated (4x/8x) testing depends on it, and it may need a vendored patch.

### What a live run actually needs

1. Outbound TCP 25565 and DNS (this environment has neither).
2. A nightly toolchain: `cargo build --features live`.
3. A vanilla 26.1 server + Grim v2.3.74 (see `harness/setup-server.sh`).
4. Watch the first join. The session logs `Joined`; if it lands in a lobby it chats
   rather than mining, which is the behaviour to check first.

---

## Order of work

1. ~~`mc-conformance`~~ — **done.** 104 tests; see `CONFORMANCE.md`.
2. ~~`mc-body`~~ — **done.** 62 tests; all three fixes carried and pinned.
3. ~~`mc-brain`~~ — **done.** 71 tests; `approach_or_dig`, a working refusal guard,
   and `situation` for lobbies.
4. ~~`apps/sim`~~ — **done.** 39 tests; drop-ordering fix carried.
5. ~~**Prove progression in the sim**~~ — **done**, to **full iron armour**
   (`apps/sim/tests/armour.rs`) and on every supported version
   (`apps/sim/tests/versions.rs`).
6. `apps/bot` — **session layer done and tested (31); live transport written but
   never run.** The remaining work is a live join, which needs network access this
   environment does not have (see `STATUS.md`), then Grim, then a soak.

### Notes for whoever picks up the live join

* `AgentLoop` is the reference composition. The live client replaces `World` with an
  Azalea `WorldView`, `PlayerSim` with the real player, and keeps steps 3–6 identical.
* Every rotation must still go through `Body` — it is the only producer of
  `MotorOutput.angle`, and therefore the only thing keeping output on-lattice.
* The known weak spot is **ore search** (`mc-brain`'s branch-mine strategy), not the
  decision layer or the conformance gate. Fix it with a test that asserts 24 raw
  iron from a seeded world.
