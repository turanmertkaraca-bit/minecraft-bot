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

---

## 13. Testing approach that actually caught bugs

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
