# Architecture and invariants

## Goal

A Minecraft agent that, with no human input, survives, progresses to full iron
armour, then builds out a base and keeps collecting indefinitely — while being
indistinguishable from a person to both the vanilla server and a server-side
anticheat.

## The three invariants

Everything else follows from these, and each is enforced by code plus a test.

### 1. Blindness

The decision layer receives a `Belief` and nothing else.

`Belief` has no bulk world access, no chunk scan, no "where is the nearest ore".
Terrain knowledge can arrive only through:

* **line-of-sight raycasts** — first surface hit plus every empty cell crossed;
* **excavation** — the six faces exposed by breaking a block;
* **self-authored blocks** — what the agent itself placed.

Enforcement is structural: `mc-brain`'s dependency list is `mc-types`,
`mc-knowledge`, `mc-belief`. It cannot name `WorldView`, the Azalea client, or the
network. An omniscient planner is a compile error, not a review miss.

Verified by the **twin-world test**: two worlds identical in every visible way,
one with ore buried deep out of sight. Beliefs and dig counts must be identical.

### 2. Conformance

Hard rules, checked before a packet would be emitted:

| Rule | Value / behaviour |
|---|---|
| Reach | 4.5 blocks, eye to block centre (survival) |
| Entity reach | 3.0 blocks |
| Placement | must attach to a known solid neighbour |
| Placement | must not intersect the player's own AABB |
| Dig target | must be something the agent actually observed |
| Dig target | must have at least one known-open face (no tunnelling) |
| Own structure | not mined without explicit demolition intent |
| Rotation | on the mouse lattice, and under a per-tick cap (~110°) |
| Break time | exact vanilla computation, never faster |

The "known-open face" rule is the mechanical version of "don't mine through
walls". Note that vanilla *permits* wall mining and anticheat *permits* it — this
is a self-imposed roleplay rule, enforced by the same check that keeps the agent
looking where it mines.

### 3. Humanity

Deliberate, parameterised imperfection. All values in **milliseconds**:

* **Reaction time** — log-normal, median ~250 ms, sigma ~0.28, floor 120 ms.
  Right-skewed with a long tail, like real simple visual reaction times.
  Threat reactions are ~0.72x faster (adrenaline).
* **Aim** — proportional controller with error-scaled tremor, occasional
  overshoot, and mid-movement pauses. Never a snap, never a spline.
* **Walking** — waypoint slack (cuts corners), look-ahead steering (head leads
  body), lateral wobble, occasional jumps and look-around pauses.
* **Idling** — humans are idle a measurable fraction of ticks; a bot loop is ~0%.

`tellcheck` measures these distributions from the action log so "looks human" is a
test result: on-lattice ratio, sub-pixel ratio, turn-size coefficient of
variation, max turn per tick, idle ratio, action-interval variance. The nine bands
are pinned by test, not tuned to make a run pass, and a single failing band fails
the run.

## Crate graph

```
mc-types        no deps            math, angles, ids, mouse lattice
   |
mc-belief       -> mc-types        Belief, Perception, Inventory, BaseState
   |
mc-knowledge    -> mc-types        registry, break times, recipes, versions
   |
mc-perception   -> belief          WorldView -> Belief updates    [sees the world]
   |
mc-conformance  -> belief, knowledge   hard rules + tellcheck
   |
mc-body         -> belief, brain, conformance   MotorOutput          [emits input]
   |
mc-brain        -> belief, knowledge   decide(&Belief) -> Decision [blind]
   |
apps/sim        -> all of the above    headless loop + physics
apps/bot        -> all + azalea        live client (nested workspace)
                                       session FSM + transport adapter
```

Note the two arrows that matter: `mc-perception` is the only crate that reads the
true world, and `mc-brain` does not depend on it. That is the blindness boundary.

## Data flow per tick

```
1. sync      adapter -> Belief.me  (position, health, inventory)
2. perceive  world -> Perceiver -> Belief.world, Belief.entities
3. decide    Belief -> Brain::decide -> Decision{Intent, reason, goal}
4. actuate   Intent -> Body::tick -> MotorOutput{keys, angle, break, place}
5. physics   MotorOutput -> world (and drops -> inventory)
6. audit     ActionLog -> conformance + tellcheck (must be clean)
```

Steps 3–5 are identical in the simulator and live; only the `WorldView`
implementation and the physics driver differ. That is what makes simulator
results meaningful.

## Key types

```rust
// mc-types
pub struct MouseLattice { /* sensitivity */ }
impl MouseLattice { pub fn quantize(&self, desired_deg: f32) -> f32; }

// mc-belief — the whole vocabulary the brain gets
pub struct Belief {
    pub tick: u64, pub tick_rate: u32,
    pub me: SelfState,
    pub inventory: Inventory,
    pub world: Perception,       // known blocks + known empty cells
    pub entities: EntityMemory,  // visible + decaying memories
    pub base: BaseState,         // anchor, rooms, containers, own ledger
    pub goals: Vec<String>,
    pub notes: BTreeMap<String, String>,
}

// mc-brain
pub enum Intent {
    Idle { ticks: u32 }, GoTo { target: BlockPos }, Dig { target: BlockPos },
    Place { target: BlockPos, item: ItemId }, Craft { recipe: String, times: u32 },
    Smelt { recipe: String, count: u32 }, Equip { item: ItemId }, Eat,
    Attack { entity_id: u32 }, Flee { from: BlockPos }, Explore, Store, Retreat,
}

// mc-conformance — the gate every action passes before a packet exists
pub struct Conformance { /* rules, demolition intent */ }
impl Conformance {
    pub fn check_dig(&self, b: &Belief, target: BlockPos) -> Result<(), Violation>;
    pub fn check_place(&self, b: &Belief, target: BlockPos) -> Result<(), Violation>;
    pub fn check_turn(&self, y0: f32, y1: f32, p0: f32, p1: f32) -> Result<(), Violation>;
    pub fn audit(&self, b: &Belief, digs: &[BlockPos], places: &[BlockPos]) -> Vec<Violation>;
}
// tellcheck: ActionLog -> TellReport { is_clean(), failures(), render() }

// mc-body
pub struct MotorOutput {
    pub input: Input,            // held keys, use/attack flags
    pub angle: Angle,            // on-lattice
    pub break_target: Option<BlockPos>,
    pub place_target: Option<BlockPos>,
    pub place_item: Option<ItemId>,
}
```

## Progression model

A state machine over *believed holdings* — it never looks at the world:

```
GetWood -> BasicCrafting -> WoodenPickaxe -> GetStone -> StoneTools
        -> Furnace -> RawIron -> IronIngots -> IronPickaxe -> IronArmor -> Endless
```

* Armour costs, in ingots: boots 4, helmet 5, leggings 7, chestplate 8 = **24**.
  Craft cheapest-first so partial protection arrives early.
* Full-suit requirements from empty: **24 raw iron**, plus cobblestone for the
  stone pickaxe and furnace, plus wood for sticks and smelting fuel.
* `Endless` keeps a surplus of essentials, deposits overflow, survives the night
  indoors, and expands the claimed base area.

Reflex priority (each pre-empts work, first match wins):
lava underfoot/in contact → creeper in blast range → drowning → low health with a
hostile → hostile in melee (fight if armed, else flee) → ranged attacker at
medium range → starvation.

## Noticing you cannot play

Before any of that, the brain checks whether it is somewhere it can play at all. A
lobby, adventure mode, the void, or a minute without progress produces
`Intent::AwaitHuman`, which pre-empts reflexes and progression. The check
(`mc-brain::situation`) is a pure function of `Belief` plus the brain's own history,
so it obeys the same blindness rules as everything else — the agent does not need to
understand a server plugin to know it should stop and ask.

`apps/bot` is the layer that turns "I need help" into a chat line, rate-limited like a
person: ask, wait, ask again with more context, then give up rather than spam.

## Persistence

* `Belief.base.built` is a ledger of everything the agent placed, which serves two
  purposes: "don't mine your own walls", and re-deriving the base anchor as the
  median of built positions if coordinates are lost.
* `Perception::forget_stale` and `cap_size` bound memory so an unbounded run stays
  flat. Player-placed blocks are never evicted.
* Containers remember contents from the last time they were opened.

## Testing strategy

| Tier | What | Speed |
|---|---|---|
| Unit | vanilla tables, lattice maths, planner expansion | ms |
| Invariant | twin-world blindness, conformance zero-violations, determinism | ms |
| Sim end-to-end | full loop: does it collect wood, advance milestones | seconds |
| Live (planned) | vanilla 26.1 + Grim, 1x, zero flags | minutes |
| Soak (planned) | 8h unattended: deaths, RSS slope, stalls | hours |

Fast-clock (4x/8x) is for economy and blueprint soak only. Movement fidelity and
anticheat are always validated at 1x / 20 TPS.
