# Findings: every hard-won lesson, in one place

This is the most valuable document in the repository. It records what we learned
by building the thing once — including eleven real bugs — so that rebuilding does
not repeat the same debugging cycles. Anything here was established empirically,
not assumed.

---

## 1. The anticheat insight: rotation lives on a lattice

**The problem.** Bots are not caught for being fast. They are caught because
their rotation deltas are values a mouse cannot produce.

**Vanilla's maths.** The client turns *integer pixel* mouse deltas into rotation:

```text
f     = sensitivity * 0.6 + 0.2        (slider stored as 0..=200, i.e. /100)
f     = f^3 * 8.0
yaw  += raw_dx * f * 0.15
pitch+= raw_dy * f * 0.15
```

Because `raw_dx` is an integer, every yaw/pitch change a real player ever emits is
an exact integer multiple of `f * 0.15`. At the default sensitivity that is
**0.6144°** per pixel. Real rotation delta distributions are therefore supported
on a regular 1-D lattice with holes of exactly that size between them.

**Consequences — all three matter:**

1. Any float aim value (e.g. `0.3°`) is off-lattice and statistically impossible.
2. Sub-pixel rotation (smaller than one pixel's worth) is physically impossible.
3. A controller that applies a *constant* step has zero variance, which the
   "consistency" style of check catches immediately.

**The cure.** `mc-types::MouseLattice::quantize` is the only legal way to produce
a rotation in this codebase. It converts a desired delta to a pixel count, rounds
to an integer, and converts back — guaranteeing the result equals
`delta_for_pixels(n)` exactly. `tellcheck` then asserts that every recorded turn
is on-lattice and that no sub-pixel rotation was ever emitted.

**Related tells that are *not* lattice problems** and must be modelled separately:
turn-size variance (a servo has none), absence of idle frames, and perfectly
periodic action intervals.

---

## 1a. Auditing the lattice needs an `f32`-aware tolerance

**The problem.** `MouseLattice::is_on_lattice` uses a fixed tolerance of `1e-5`.
That is right for a value that came straight out of `delta_for_pixels(n)`, and wrong
for one **recovered from two absolute angles**, which is all the network — and the
action log — ever carries.

Recovery is `to - from`, and that subtraction rounds. Near ±180° consecutive `f32`s
are `1.5e-5` apart, so a delta of exactly `11 * 0.6144 = 6.7584` comes back as
`6.758377` — an error of **2.3e-5**, more than twice the fixed tolerance. Measured
over 10⁶ random legal yaw pairs, **0.94% of perfect turns failed
`is_on_lattice`**. B1's band is `0 .. 1e-6`, so a completely legal trace could
never pass its own audit.

**The cure.** Compare against a tolerance that scales with the operands:
`4 * f32::EPSILON * (|from| + |to|).max(1.0)` (`tellcheck::lattice_tolerance`).
Over the same 10⁶ pairs that gives **zero** false positives, and a quarter-pixel
forgery (0.1536° — 40 000× the tolerance) is still caught every time. The same
tolerance decides that a delta recovering as `~1e-6` is *zero* rotation, not
sub-pixel rotation, which matters because B2's band is also `0 .. 1e-6`.

**Lesson.** "On the lattice" is a statement about the *originating integer*, not
about a float comparison. Any check that recomputes the delta first must carry the
arithmetic error of that recomputation with it. Pinned by
`f32_recovery_error_exceeds_the_naive_lattice_tolerance`,
`yaw_wrap_does_not_create_a_false_off_lattice_reading` (50 000 turns, zero false
positives) and `half_pixel_offsets_are_detected_but_f32_noise_is_not`.

---

## 1b. Pitch is clamped, so one tick per sweep is genuinely off-lattice

**The problem.** Vanilla applies the mouse delta to pitch and *then* clamps to
`[-90, 90]`. A player already at 89.9° who flicks up emits a tick whose delta is
truncated to 0.1° — which is not a multiple of 0.6144, through no fault of the
client. A naive `pitch_on_lattice` flags it.

**The cure.** Excuse exactly one thing: a delta that *arrives* on ±90° (within
`1e-6`, i.e. it is literally what `clamp` returned) while moving toward that
limit. A turn that overshoots without landing on the limit, or that moves away from
it, is still audited. The residual hole cannot be closed — the truncated pixels
were discarded by the client — but it is bounded by B4, the 110°/tick cap, which
applies to clamped turns too.

**Do not generalise this to yaw.** Yaw wraps rather than clamps, so no information
is lost, and `yaw_is_never_excused_by_the_clamp_allowance` pins that it gets no
allowance at all. In the simulator the pitch hole never opens anyway: `mc-body`
must quantise the delta *before* clamping, so it never emits a truncated step.

---

## 2. Human timings must be in milliseconds, not ticks

**The problem.** The test harness runs the server at 4x or 8x to speed up soak
testing. If a "250 ms reaction" is stored as 5 ticks, then at 80 TPS it becomes
62 ms — instantaneously superhuman. Every human property silently breaks under
acceleration.

**The cure.** All human parameters are stored in wall-clock **milliseconds** and
converted to ticks at the current tick rate via `mc_types::ms_to_ticks`. This is
tested: 250 ms is 5 ticks at 20 TPS and 20 ticks at 80 TPS, and converts back to
250 ms.

**Corollary for testing.** Fast-clock tests (economy, blueprints, long soaks) are
valid; *movement fidelity and anticheat must always be validated at 1x / 20 TPS*,
because Grim's own thresholds are calibrated for 20 TPS.

---

## 3. Perception must record empty space, not just solids

**This was the single most damaging bug.** It produced a total livelock: the agent
stood still forever, every intent was refused, and 800 ticks produced nothing.

**The bug.** The first raycaster stored only the *first solid block* each ray hit.
Nothing else. So the agent's belief contained a ring of trees and a floor, and
**no knowledge that any cell anywhere was empty**.

**Why that is fatal.** The conformance rule "you may not mine a block with no
known-open face" is what prevents tunnelling through walls. With no known open
cells, *every single dig target* failed that rule. The agent could see a log, aim
at it, and be told "digging (0, 64, 3) through a wall (no open face)" forever.

**The cure.** `trace_ray` returns both the hit **and every empty cell traversed**.
`Perceiver` records those as known-open. A player looking across a field knows the
field is clear; that knowledge is what makes walking and mining legal.

**Lesson.** The blindness invariant is about *not seeing through occluders*, not
about seeing nothing. Under-informing the agent is a correctness bug in the
opposite direction, and it is just as fatal.

---

## 4. The brain must walk to out-of-reach targets

**The bug.** The brain selected the nearest known block of the wanted type and
issued a dig intent regardless of distance. When the tree was 4.64 blocks away
(0.14 too far), the body's reach check refused it, the brain replanned, chose the
same block, and looped. A single test run accumulated **300+ violations** of the
same "out of reach" message.

**The cure.** `approach_or_dig`: if any known instance is within 4.5 blocks of the
eyes, dig the nearest; otherwise `GoTo` a position adjacent to the nearest known
instance. This is also simply what a human does — you walk to the tree before you
chop it.

**Detection.** A repeated identical violation string is the signature of this
class of livelock. Worth adding a stall guard that counts repeats and forces a
different intent after N.

---

## 5. Break-time maths: `can_harvest` selects the divisor, not breakability

**The bug.** The first implementation treated "can I harvest this" as "can I break
this", so stone with a wooden pickaxe computed as 75 ticks instead of vanilla's
**23**.

**The actual vanilla rule.** Except for bedrock-class blocks, *everything* is
breakable by hand. `requires_correct_tool_for_drops` only changes the progress
divisor:

```text
progress_per_tick = speed / hardness / (can_harvest ? 30 : 100)
```

So it is `1.5 * 30 / 2 = 22.5 → 23` ticks for stone with a wooden pick, and
`1.5 * 100 / 1 = 150` ticks by hand.

**The pinned table** (now asserted by tests):

| Block | By hand | Wood | Stone | Iron | Diamond |
|---|---|---|---|---|---|
| Stone (1.5) | 150 | 23 | 12 | 8 | 6 |
| Iron ore (3.0) | 450 | 150\* | 23 | 15 | 12 |
| Dirt (0.5) | 15 | — | — | — | — |
| Oak log (2.0) | 60 | 30 (axe) | — | — | — |

\* wrong tier: gets the /100 divisor, so it is dramatically slower.

**Also got wrong initially:** mining-fatigue amplifier `0` means *Mining Fatigue
I* and multiplies speed by `0.3`; it is not "no effect". Off by one in the
exponent makes the effect invisible.

---

## 6. Aim tremor must be scaled by error, or it becomes an integrator

**The bug.** The agent walked in circles and dug into the ground. Instrumentation
showed pitch pinned at ~74 degrees, staring at its own feet.

**Cause.** Tremor was added to the desired rotation *every tick*, unconditionally.
Near the target the proportional term shrinks to zero but the tremor does not, so
the angle performs a random walk. A bias in that walk (here, the pitch component)
pushed the aim steadily downward. It is an accidental integrator, and it is easy
to write.

**The cure.** Scale tremor by how far the aim is from the target:
`scale = min(err / 8.0, 1.0)`. Tremor fades as the crosshair settles, exactly like
a hand steadying. The aim then converges and stays converged.

---

## 7. Walk look-ahead must be at eye height

**The bug.** The walker aimed at a point on the path at *foot* level. Since the eye
is 1.62 blocks up, a point 1.6 blocks ahead and 1.62 blocks down is ~45 degrees
downward; at shorter distances it approached vertical. The agent therefore walked
staring at the floor, and with a downward look vector "forward" drives it into
terrain.

**The cure.** Compute the look-ahead point in the horizontal plane, then return it
at eye height. Assert in tests that the vertical offset from the eye is < 1 block.

---

## 8. Stuck detection must work from the very first waypoint

**The bug.** The stuck counter only incremented once `waypoint > 0`, i.e. after the
agent had reached its first waypoint. An agent blocked *before* the first waypoint —
the commonest freeze — never reported stuck and hung forever.

**The cure.** Track progress by position change (`moved < 0.005` for N ticks),
independent of waypoint index, and initialise `last_pos` to `None` so the first
tick cannot count as a stall. Threshold: 2 seconds of ticks.

---

## 9. Item drops must be read before physics mutates the world

**The bug.** The agent broke blocks correctly but its inventory stayed empty, so
progression could never advance.

**Cause.** `apply()` ran `player.step()` (which removes the block) and *then*
looked up the block id to decide which items to credit. By then it was air.

**The cure.** Capture the block identity **before** applying physics, then credit
drops from the captured value. Ordering bugs like this are invisible in unit tests
of either half and only appear in the composed loop.

---

## 10. Recipes: own the goal, consume the ingredients

**The bug.** A planner that "consumed" the top-level target removed the very item
it was asked to produce, so `plan("iron_helmet")` left an empty inventory.

**The cure.** `require(item, need, keep)` — `keep = true` at the top level (the
caller wants to *own* it), `false` for nested ingredients (the recipe consumes
them). Surplus from a batch stays in the inventory rather than being dropped.

**Related.** Items with no recipe must become *gather leaves*, not errors. That is
what makes `iron_helmet` expand into "gather 24 raw iron and some wood" instead of
failing.

---

## 11. View cone: the FOV number is vertical, not horizontal

**The bug.** A tree 45 degrees to the side was invisible. The cone was 70 degrees
wide, using Minecraft's FOV *setting*, which is **vertical** FOV.

**The cure.** On a 16:9 screen the vertical 70 corresponds to ≈**102 degrees
horizontal**. Use separate horizontal and vertical extents (a real FOV is a
rectangle on the near plane, not a circular cone), and clamp ray pitch so no fan
row points past straight down/up — otherwise a row flips and the agent "sees" the
sky behind it.

---

## 12. Environment and toolchain traps

* **rustup is unusable** here: it fails with `memory allocation of 16777216 bytes
  failed`. Python can map 1.2 GB, so it is not a plain memory shortage — the
  installer's allocation pattern trips the cap. Dist tarballs + `install.sh` work.
* **`RLIMIT_AS` is 2 GB and unraisable.** `ulimit -v unlimited` fails even as
  root. Consequences: the JVM *must* run with `-XX:-UseCompressedClassPointers`
  (otherwise it reserves 1 GB of class space and dies), and the server needs a
  small heap.
* **MC 26.1 needs JDK 25**, not 21 (`UnsupportedClassVersionError`, class file 69).
* **PaperMC's v2 API is sunset.** `api.papermc.io/v2` returns `{"ok":false,
  "error":"sunset"}`. Use `fill.papermc.io/v3`, and note versions are keyed
  `26.1.2`/`26.2` rather than `26.1`.
* **Azalea lags the newest release.** The world is on MC `26.3`, but the newest
  azalea is `0.16.0+mc26.1`. Pin the world to 26.1 or wait for azalea. Target one
  version; azalea supports exactly one at a time.
* **Long builds get reaped.** A backgrounded `cargo build` of azalea was killed
  across every attempt. Run builds in the foreground with a generous timeout, or
  accept re-running them.
* **Background processes do not survive sessions.** Both the toolchain install and
  the project work were lost when the sandbox was recycled. Commit and push after
  every increment; a lost session can otherwise cost hours.
* **The toolchain still has to be installed by hand on a fresh host.**
  `static.rust-lang.org/dist/channel-rust-stable.toml` names the current release;
  fetch the `rustc`, `cargo` and `rust-std` **aarch64-unknown-linux-gnu** dist
  tarballs for that date, untar, and run each `install.sh --prefix=/usr/local/rust`.
  Confirmed working at rustc 1.100.1. `cargo` is not on `PATH` until you add
  `/usr/local/rust/bin`.

---

## 13. A rule and its audit are not the same function

**The problem.** `check_turn`, `open_faces` and the `tellcheck` statistics all need
to answer questions that look identical from outside ("was this turn legal?", "is
this rotation on the lattice?") but consume *different* data: a rule sees the state
*before* an action, an audit sees a log *after* it.

**What went wrong in this rebuild, twice.**

1. The lattice audit recomputed deltas from absolute angles and used the naive
   `is_on_lattice` tolerance — 0.94% false-positive rate on legal traces
   (see #1a).
2. `mean_abs_turn_deg` was computed over *all* recorded ticks, including the ones
   where the agent did not move. Those contribute a 0° turn, which drags the mean
   under its 0.5° floor — so a *more* human trace (more idling) failed B3. The fix
   is `is_movement`: count only turns larger than half a pixel.

**The cure, as a habit.** When a check and an audit measure "the same" thing, write
down which representation each one sees. `mc-conformance` separates them
deliberately: `lib.rs` answers "may I?" from a `Belief`, `tellcheck.rs` answers
"did that look human?" from an `ActionLog`, and the two share only `turn_degrees`
and `lattice_tolerance`. Both are pinned by tests that would fail if they drifted
apart (`turn_cap_matches_the_aim_controllers_metric`,
`turn_size_matches_the_angle_metric_used_elsewhere`).

**Detection for the mean-turn case.** If `mean_abs_turn_deg` falls as the agent gets
*calmer*, the statistic is averaging over stillness. That is a measurement bug, not
a behaviour bug.

---

## 14. A craft that is only an *animation* never changes the inventory

**The problem.** `mc-body` correctly animates a craft — it spends the GUI read time
plus per-op time and then reports `Done`. The simulator then did nothing. So the
agent "crafted planks from logs" every ~70 ticks forever, and its inventory stayed
exactly as it was. Every milestone above `BasicCrafting` was unreachable.

**Why it was easy to miss.** The body's unit tests pass: the craft *does* take the
right number of ticks and *does* report completion. The bug only exists in the
composition — the same shape as FINDINGS #9 (drops read after physics), which is
the second time an ordering/ownership gap between layers broke progression.

**The cure.** The simulator performs the transaction when the body reports `Done`:
`apply_recipe_transaction` checks affordability, consumes inputs, adds outputs. The
body stays a motor layer and the sim stays the thing that owns the world. The
distinction is the fix: **the body animates, the world mutates.**

**Detection.** "An action completes but nothing changes" — instrument the
inventory in the end-to-end test, not the activity log.

---

## 15. Three ways a walker freezes, all of them real

The walker itself was fine; the *path feeding it* was not. Each of these produced a
total freeze, and each looked like a different bug:

1. **A waypoint behind the agent.** The path included the agent's own cell, so the
   look target and the movement direction disagreed and the agent jittered in place.
   Fixed by only emitting waypoints at least one cell from the current position.
2. **Explore picked the *nearest* frontier cell.** That cell is usually adjacent, so
   the agent "arrived" instantly, re-decided, picked the same cell, forever. Fixed
   by heading for the far edge of known space.
3. **The walker tested `reachable` against known-solid *floor*.** Perception fans
   learn eye-level cells, not every floor cell under them, so *no* cell qualified and
   the agent could not take a single step. Fixed by requiring only that the cell and
   the one above it are known open — optimistic about the floor, which is what a
   player is.

**Lesson.** A walker that is "correct" can still freeze if its input is
unsatisfiable. When an agent will not move, check whether the *predicate* that
gates movement can ever be true, before touching the movement code.

---

## 16. Unbounded perception turns the loop quadratic

**The problem.** `Perception` is a `BTreeMap` and `frontier()` scans it. Over a long
run it grew past 200 000 entries, and every re-decision scanned all of them. The
simulator went from milliseconds per tick to 20 ms and then worse — a run that
should take seconds took minutes.

**The cure.** `forget_stale` + `cap_size` every tick (which `SPEC.md` already
required for "forever"), plus single-pass scans instead of
`.filter().max_by_key()` chains over the frontier. Memory is now flat at 4096 cells.

**Lesson.** The "unbounded run" requirement is not only about disk or leaks: an
unbounded *belief* is an unbounded cost in every scan that touches it.

---

## 17. A refusal counter that resets on rejection is not a counter

**The problem.** The livelock guard from FINDINGS #4 was present but useless:
`refusals` was cleared at the end of every fresh decision, and a refused intent
*causes* a fresh decision. So the counter never reached its threshold and the agent
retried the same impossible target forever — which is exactly the 300-violation
pattern the guard was meant to stop.

**The cure.** Only `on_intent_done` clears it. After three consecutive failures the
brain refuses to re-issue the exact intent that failed and repositions instead
(which changes reach and the visible faces, so it is a real change of tactic).

**Lesson.** A guard whose state is reset by the very event it is meant to catch is
decorative. Write the test that drives the counter to its limit *through* the
failure path, not by calling the increment directly.

---

## 18. Bounded memory vs. multi-tick actions

**The problem.** The agent began a dig, which takes 60 ticks for a log. While it was
mid-dig, `Perception::cap_size` evicted the target block — and the open face it was
mining through — to keep memory flat. On the next tick the body re-validated the dig
and refused it as *"digging a block that was never observed"*, a C2 violation, for an
action that was perfectly legal when it started.

This only appears with all three of bounded memory, multi-tick actions and
per-tick re-validation, which is why no unit test of any one of them caught it.

**The cure.** Pin the in-flight dig target and its open neighbours for as long as the
dig is running: re-assert them into the belief each tick, before the cap runs. The
lesson generalises — **anything that must stay true for the duration of an action has
to be protected from the memory policy**, not just re-checked against it.

**Detection.** "A legal action became illegal without the world changing" is the
signature. If re-validation fails and nothing moved, suspect eviction.

---

## 19. A skill that is unbuildable is not a skill you have

**The problem.** `apps/bot` depends on azalea. azalea 0.16 pulls `simdnbt`, which
uses `#![feature(...)]` and therefore **refuses to compile on stable** (`E0554`). It
also pulls 891 crates. Neither fact is visible until you try, and both are expensive
to discover.

**What was done.** A nightly toolchain was installed from dist tarballs (the same
method as stable) and the build started; the 2 GB cap and session limits killed it,
which is FINDINGS #12's "long builds get reaped" showing up again. The live transport
is therefore kept behind an off-by-default `live` feature, written against the
documented API, and **never executed**. The session logic it feeds is transport-
agnostic, so it is tested against a fake.

**The lesson, stated plainly.** A dependency you cannot build in your environment is
a claim you cannot make. Put the untestable part in the thinnest possible shell,
document that it is untested, and make sure the part that *is* tested does not depend
on it.

---

## 20. "No network" was the wrong diagnosis

**The mistake.** I concluded live testing was impossible because this sandbox has no
DNS and no raw TCP, and wrote it into STATUS. That was true of *outbound* traffic and
irrelevant to the question: a Minecraft server on **loopback** does not go through the
egress proxy. `127.0.0.1:25565` was reachable the whole time, and Java was installable
from a public mirror that the proxy *does* allow.

**What it cost.** A full session of work labelled "cannot be tested" that could have
been attempted much earlier. The result: a vanilla 1.16.5 server booted
(`Done (56.120s)!`) and accepted a real login and Join Game.

**The lesson, as a habit.** When you conclude "this cannot be tested here", check the
*edges* of the claim before writing it down: does it apply to loopback? to a local
process? to a smaller dependency? "No internet" is not the same as "no networking", and
"no outbound" is not "no connections".

**The residual truth.** Some things genuinely cannot be done here: processes do not
survive a tool call (verified with a one-line background loop that logged exactly one
line), and `RLIMIT_AS` is 2 GB, so a server boots with a razor-thin margin and cannot
be played against within a single 60-second call. That is a *lifetime* limit, not a
network one, and it is narrower and more fixable than the claim I originally wrote.

---

## 21. Testing approach that actually caught bugs

* Pin **published vanilla numbers** in tests (break-time table, armour ingot
  costs, harvest tiers) rather than asserting internal consistency.
* Write the **end-to-end assertion first** ("the agent gained wood in 400 ticks")
  and let it fail; that is what surfaced bugs 3, 4 and 9.
* **Blindness test**: run two worlds identical in every visible way, one with ore
  buried far away, and assert identical beliefs *and* identical dig counts. That
  is the only meaningful proof that perception is not leaking.
* **Determinism test**: same seed, same trace, bit-for-bit. Guarantees replays are
  meaningful and makes the blindness test trustworthy.
* **Violation count must be zero**, not "low". A single repeated violation string
  means a livelock.

---

## 22. One seed is not evidence

**The mistake.** The "full iron armour, proven" claim rested on a single seed with a
single spawn. It passed, so I wrote it down as proven. It was one sample.

**What a panel of eight found.** Four real defects, none of which the single seed had
exercised:

1. **`Intent::Equip` was never issued.** The agent mined stone *by hand* — 150 ticks —
   while carrying a stone pickaxe (23 ticks). Six times slower, and exactly the "bot
   that does not know how to play" tell. The verb existed, was tested, and was dead.
2. **Hunger drained ~3x too fast.** The agent starved to death at tick 30 000 holding
   39 iron.
3. **`Intent::Eat` did nothing.** The simulator's `complete_intent` had no Eat arm, so
   food and the item were never consumed. The body animated 32 ticks of chewing.
4. **Reflexes restarted themselves.** The reflex path cleared the in-flight intent on
   every tick, so no multi-tick reflex action (Eat = 32 ticks) could ever finish.

**A structural cause behind 3 and 4:** the simulator could not hurt the player at all,
so *every* survival reflex was unreachable in composition and existed only as a unit
test against a hand-built `Belief`. Fixing that surfaced two more: the lava and
drowning reflexes were unreachable because perception starts at eye height and never
sees the cell you are standing in (contact is now *felt*, not seen), and restocking had
no exit condition so it ate its own plank stock and re-gathered wood forever.

**The habits.**
* A claim about behaviour needs a *rate* or a panel, not a passing run. State the
  denominator: "6 of 8 seeds", not "proven".
* If a code path needs the *world* to do something to the agent, check the world can
  do it. A simulator that cannot hurt you makes every defensive reflex untestable.
* An intent with no effect in the composition layer is worse than a missing one: it
  looks implemented. Assert the *outcome* (food went up, the item was consumed), not
  the activity string.
