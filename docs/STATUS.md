# Project status

_Last updated: `mc-brain`, `mc-body` and `apps/sim` rebuilt; progression proven in the sim. 367 tests pass._

## The short version

The project was built once in full and **the working copy was destroyed** when the
sandbox was recycled between sessions. It is being rebuilt. What exists today is
**eight of the nine components**, all tested, all pushed. The only thing missing is
`apps/bot`, the live client — and that has never been written. The knowledge needed to
rebuild the rest — including every bug we hit and its fix — is in `FINDINGS.md`
and `SPEC.md`, which is the most valuable thing in this repository right now.

Nothing in this repo has ever run against a live Minecraft server. The headless
simulator and the live client both need to be rebuilt before we can claim
anything about real gameplay.

## What exists, and what it's worth

| Crate | State | Tests | Notes |
|---|---|---|---|
| `mc-types` | ✅ done | 20 | Math, angles, ids, **mouse lattice** |
| `mc-belief` | ✅ done | 43 | `Belief`, perception storage, inventory, base |
| `mc-knowledge` | ✅ done | 41 | Registry, **exact vanilla break times**, recipes |
| `mc-perception` | ✅ done | 26 | LOS raycaster, dig reveals, view cone |
| `mc-conformance` | ✅ done | 98 | `check_dig`/`check_place`/`check_turn` + `tellcheck` (9 stats) |
| `mc-brain` | ✅ done | 55 | `Intent`, progression state machine, reflexes, `decide` |
| `mc-body` | ✅ done | 58 | xoshiro RNG, human profile, aim, walk, `Body` executor |
| `apps/sim` | ✅ done | 26 | World, physics, `AgentLoop`; **progression proven** |
| `apps/bot` | ❌ never written | — | Live Azalea client (not started) |

**367 tests currently pass** across eight components (20 + 43 + 41 + 26 + 98 + 55 +
58 + 26).

The previous, complete build reached **240 passing tests** across all crates plus
the simulator, and had discovered and fixed eleven real bugs (see `FINDINGS.md`).
It never reached a working end-to-end play session — the last state was "agent
moves and perceives correctly, but progression is still being debugged".

**That is no longer true.** The rebuilt simulator now proves progression end to
end: the agent finds a tree, chops it, makes planks and sticks, places a table,
crafts a wooden pickaxe, digs down to stone, makes a stone toolset, builds and
places a furnace, and mines iron ore into raw iron. Those are assertions in
`apps/sim/tests/progression.rs`, not claims.

The rebuild has since found three more (`FINDINGS.md` #1a lattice tolerance, #1b
pitch clamp, #13 rule-vs-audit). All three were in code written *this* session and
all are now pinned by tests.

## Verified environment facts

These were established experimentally and are expensive to rediscover:

| Fact | Detail |
|---|---|
| Rust install | `rustup` **crashes** (16 MB alloc fails). Install from `static.rust-lang.org/dist/*.tar.xz` and run `install.sh --prefix=...`. Working setup: rustc/cargo **1.100.1** (aarch64-unknown-linux-gnu), `--prefix=/usr/local/rust`, 3 tarballs (rustc, cargo, rust-std). |
| Memory limit | `RLIMIT_AS` is hard-capped at **2 GB and cannot be raised** (root, but the container is unprivileged). JVM needs `-XX:-UseCompressedClassPointers` or it dies at startup. |
| Java | MC 26.1 server requires **JDK 25** (class file 69). JDK 21 fails. |
| MC server | Vanilla 26.1 boots in ~70 s with `-Xshare:off -XX:-UseCompressedClassPointers -XX:MaxMetaspaceSize=144m -XX:ReservedCodeCacheSize=32m -XX:MaxDirectMemorySize=96m -XX:+UseSerialGC -Xss512k -Xmx512m`. |
| Versions | `azalea 0.16.0+mc26.1` ⇒ target **MC 26.1**. Azalea supports one version at a time. |
| PaperMC | v2 API is **sunset**; use `fill.papermc.io/v3`. Versions keyed as `26.1.2`, not `26.1`. |
| Anticheat | Grim `v2.3.74` is the current plugin release. |
| Build layout | Azalea + bevy are a huge dependency tree; keep the bot in a **nested workspace** (`apps/bot/Cargo.toml`) so core `cargo test` stays fast. |

## Next steps, in order

1. ~~**`mc-conformance`**~~ — **done**, 98 tests.
2. ~~**`mc-body`**~~ — **done**, 58 tests. All three carried bug fixes are present and
   pinned: error-scaled tremor, eye-height look-ahead, first-tick stuck detection.
3. ~~**`mc-brain`**~~ — **done**, 55 tests, including `approach_or_dig` and a refusal
   guard that breaks the FINDINGS #4 livelock.
4. ~~**`apps/sim`**~~ — **done**, 26 tests, including the drop-before-physics ordering.
5. ~~**Prove progression in the sim**~~ — **done.** `apps/sim/tests/progression.rs`
   asserts, on the inventory, that the agent gets wood, planks, a table, a wooden
   pickaxe, stone tools, a placed furnace, and raw iron.
6. **`apps/bot`** — the live Azalea adapter. Not started. This is the next thing, and
   it is the only remaining component.
7. **Live harness** — vanilla 26.1 + Grim; assert zero flags.

### Known gap, stated plainly

Reaching *full iron armour* from an arbitrary seeded world is **not** proven. The
agent reliably reaches the iron band and mines iron ore into raw iron when the ore
is within its shaft; **locating a distant vein by branch mining is still weak** —
it tends to sweep a small area and stall rather than cover a level. The decision
layer is correct (it only ever mines what it has seen); the *search strategy* needs
work, and that work belongs in `mc-brain`, not the simulator. Do not claim the
progression chain is complete until a test asserts 24 raw iron from a seeded world.

## Honest risks

* **Progression is unproven.** The last full build collected nothing and never
  advanced a milestone. The root causes were identified and fixed in the last
  session, but the fixes were never re-run before the loss. Do not assume they
  worked; prove it in the sim first.
* **Grim has never been run against the bot.** It is tuned for human movement and
  may trip statistical checks even on legal input. Expect tuning work.
* **Azalea's tick loop** may not accept external driving, which matters for the
  4x/8x accelerated testing plan. Needs a spike before it can be relied on.
* **"Forever"** requires every cache to be bounded. `Perception` has
  `forget_stale`/`cap_size`; the other stores are not written yet.
