# mcbot — a Rust Minecraft agent that plays like a person, indefinitely

A Minecraft bot that survives, progresses to iron armour, then builds out a base
and keeps collecting — with **no human input** and **no cheating**.

Three properties define the project, and every one of them is enforced by code
and covered by tests rather than promised in prose:

1. **It cannot cheat.** The decision layer receives a `Belief` and nothing else.
   That type has no bulk world access, no chunk scan and no "find nearest ore".
   Terrain knowledge can only arrive through line-of-sight raycasts, blocks
   exposed by digging, and blocks the agent placed itself. Wallhacking and
   x-ray are compile errors, not policy violations.
2. **It obeys vanilla and passes anticheat.** Break times are computed from the
   real vanilla formula and pinned to the published break-time table. Placement
   requires support. Reach is limited to 4.5 blocks. Rotation is quantised onto
   the mouse-input lattice, so every yaw/pitch delta is a value a physical mouse
   could have produced.
3. **It looks human.** Reaction times are right-skewed log-normal in
   *milliseconds*, aim has tremor/overshoot/submovements, walking anticipates
   corners with waypoint slack and lateral wobble, and the agent pauses, idles
   and looks around. A `tellcheck` module measures those distributions so
   "looks human" is a test result rather than an opinion.

## Status

**Read `docs/STATUS.md` first.** This project was built once in full and the
working copy was destroyed when the host sandbox was recycled. It is being
rebuilt. All nine components now exist with **438 passing tests**. The agent reaches
**full iron armour** end to end in the headless simulator on 6 of 8 seeds and on
every supported Minecraft version; the two misses run out of reachable ore, which is
the known search weakness rather than a broken rule.

**No live session has run yet** — but a local vanilla 1.16.5 server was booted and
accepted a real Minecraft login and Join Game from a hand-written protocol client
(`docs/LIVE-TEST.md`). What blocked a full session was process lifetime in this
sandbox, not networking. `apps/bot` contains a tested session layer and a live
transport that has still never been executed. Read `docs/STATUS.md` before believing
anything about real gameplay.

A real server login works; a full played session has not run. That gap is the largest
open item.

The most valuable artefacts in this repository are the documents, because they
capture knowledge that cost real debugging time to acquire:

| Document | Contents |
|---|---|
| [`docs/STATUS.md`](docs/STATUS.md) | Exactly what exists, what is lost, what's next |
| [`docs/FINDINGS.md`](docs/FINDINGS.md) | **Every bug we hit and its fix**, plus environment traps |
| [`docs/SPEC.md`](docs/SPEC.md) | Architecture, invariants, data flow, type surfaces |
| [`docs/REBUILD.md`](docs/REBUILD.md) | Code-level notes to recreate the lost crates |
| [`docs/CONFORMANCE.md`](docs/CONFORMANCE.md) | Every vanilla/anticheat rule and its verification |

The single most important finding: vanilla converts *integer pixel* mouse deltas
into rotation, so every rotation a real player emits lies on a regular lattice
(`(sens*0.6+0.2)^3*8*0.15` degrees per pixel, 0.6144° at default). Emitting
arbitrary floats is the tell that gets bots caught. `mc-types::MouseLattice` makes
off-lattice output impossible by construction.

## Layout

```
crates/
  mc-types         math, angles, and the mouse-sensitivity lattice
  mc-knowledge     block/tool registry, vanilla break times, recipe graph
  mc-belief        Belief: the only world view the brain is allowed to see
  mc-perception    true world -> beliefs (line of sight, dig reveals)
  mc-conformance   hard vanilla/anticheat rules + human-likeness auditing
  mc-body          humanised motor output (aim, walk, dig, GUI timing)
  mc-brain         progression, survival reflexes, decision loop
apps/
  sim              headless world + player physics + end-to-end agent loop
  bot              (nested workspace) live client, the only crate that talks
                   to a Minecraft server
docs/
  SPEC.md          architecture and invariants
  CONFORMANCE.md   the rules we satisfy, each mapped to a test
  STATUS.md        what works today, what doesn't
  FINDINGS.md      engineering notes and the bugs the tests caught
```

## Build and test

Requires a Rust toolchain. The core workspace has no Minecraft dependencies, so
it builds and tests in seconds:

```sh
cargo test --workspace
```

The live client lives in `apps/bot` and is excluded from the root workspace
because Azalea's dependency tree is very large:

```sh
cd apps/bot && cargo build --release
```

## Target versions

The knowledge layer covers the popular survival eras — **1.8, 1.12.2, 1.16.5, 1.17
and 1.18+** — with the differences pinned by tests: iron ore drops the ore block
before 1.17 and `raw_iron` after, attack cooldowns exist only from 1.9, and the ore
band and mine depth differ. See `docs/CONFORMANCE.md` §D.

The live client targets **26.1** (matching `azalea 0.16.x`, which supports one
version at a time and needs a nightly toolchain).

## Licence

MIT.
