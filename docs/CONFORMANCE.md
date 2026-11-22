# Conformance matrix

Every vanilla and anticheat rule we intend to satisfy, and where it is verified.
This file is the actual claim that the bot "complies with the rules" — without a
table like this, that is just an assertion.

Legend: **auto** = asserted by unit/integration test; **planned** = designed,
test to be written with the crate; **live** = needs the real server harness.

## A. Vanilla mechanics the server enforces

| # | Rule | Where | Status |
|---|---|---|---|
| A1 | Reach ≤ 4.5 blocks (eye to block centre) | `mc-conformance` | planned |
| A2 | Break time = vanilla formula, never faster | `mc-knowledge::breaktime` | **auto** |
| A3 | `can_harvest` selects the divisor (30 vs 100), not breakability | `breaktime` | **auto** |
| A4 | Bedrock-class blocks are unbreakable | `breaktime` | **auto** |
| A5 | Zero-hardness blocks break instantly | `breaktime` | **auto** |
| A6 | Mining mid-air divides speed by 5 | `breaktime` | **auto** |
| A7 | Mining underwater divides speed by 5; Aqua Affinity cancels it | `breaktime` | **auto** |
| A8 | Haste multiplies speed by `1 + (amp+1)*0.2` | `breaktime` | **auto** |
| A9 | Mining Fatigue amp 0 = ×0.3 (not "no effect") | `breaktime` | **auto** |
| A10 | Efficiency applies only with the correct tool kind | `breaktime` | **auto** |
| A11 | Placement requires an adjacent solid support | `mc-conformance` | planned |
| A12 | Placement may not occupy an existing block | `mc-conformance` | planned |
| A13 | Placement may not intersect the player's AABB | `mc-conformance` | planned |
| A14 | Yaw wrapped to `[-180,180)`, pitch clamped to `[-90,90]` | `mc-types::angle` | **auto** |
| A15 | Rotation values are `f32`-representable | `mc-types::angle` | **auto** |
| A16 | Entity reach ≤ 3.0 blocks | `mc-conformance` | planned |
| A17 | Shaped recipes need exact slot placement | `mc-knowledge::recipe` | **auto** |
| A18 | Armour costs 5/8/7/4 ingots | `mc-knowledge::recipe` | **auto** |

## B. Anticheat-observable tells

Checked by `mc-conformance::tellcheck` over the action log.

| # | Tell | Detection | Status |
|---|---|---|---|
| B1 | Rotation not on the mouse lattice | `is_on_lattice` on every recorded delta | planned |
| B2 | Sub-pixel rotation (physically impossible) | delta < one pixel's worth | planned |
| B3 | Constant turn step (servo) | turn-size coefficient of variation | planned |
| B4 | Instant snap | max turn per tick ≤ 110° | planned |
| B5 | No idle frames | idle tick ratio in [0.02, 0.95] | planned |
| B6 | Nuker (block rate) | digs per 100 ticks ≤ 40 | planned |
| B7 | Timer / perfect cadence | action-interval CoV ≥ 0.02 | planned |
| B8 | Zero reaction time | first action after a sampled delay ≥ 120 ms | planned |
| B9 | Perfectly straight paths | lateral wobble present; no zero-variance heading | planned |
| B10 | Grim: reach, fastbreak, rotation, timer, NoFall, scaffold | run real Grim | **live** |

## C. Self-imposed roleplay rules (ours, not vanilla's)

| # | Rule | Rationale | Status |
|---|---|---|---|
| C1 | Never dig a block with no known-open face | "don't mine through walls" — the mechanical version | planned |
| C2 | Never dig a block never observed | no x-ray, no blind digging | planned |
| C3 | Never mine own structure without intent | keeps the base intact | planned |
| C4 | Explore to find materials rather than path straight to known ore | plays like a new player | planned |
| C5 | Reach iron armour, not the endgame | "it doesn't try to win" | planned |
| C6 | Expand the base indefinitely | the forever loop | planned |

Note C1/C2 are stricter than vanilla *and* stricter than anticheat. They are
enforced by the same check that satisfies A1, which means the "no cheating" and
"no flags" requirements pull in the same direction rather than conflicting.

## D. Known deviations and deliberate choices

| Item | Choice | Why |
|---|---|---|
| Sprint usage | probabilistic, ~35% | constant sprinting is unusual |
| Jumping | probabilistic, low rate | but players do hop a lot |
| Rotation cap | 110°/tick self-imposed | vanilla allows more; a human cannot |
| Break time | exact vanilla, no bonus | the server would reject faster |
| View cone | 102° horizontal | matches a 16:9 screen at default FOV |

## How to run

```sh
cargo test --workspace                      # A + unit-level B
cargo test -p mc-conformance                # B1-B9 (tellcheck)
# live, once the bot adapter exists:
#   seed a vanilla 26.1 server + Grim, run 1x, assert zero flags
```
