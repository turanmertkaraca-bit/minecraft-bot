# minecraft-bot — START HERE

**Read this file first, then `docs/STATUS.md`.**

---

## What this project is

`mcbot` — a Rust Minecraft agent that **plays like a person, indefinitely**.
It survives, progresses to iron armour, then builds a base and keeps
collecting. No human input, and — the design goal — **no cheating**.

Three properties, each enforced by code and tests rather than promised in prose:

1. **It cannot cheat.** The decision layer receives a `Belief` and nothing
   else. That type has no bulk world access, no chunk scan, no "find nearest
   ore". Terrain knowledge can only arrive via line-of-sight raycasts, blocks
   exposed by digging, and blocks the agent placed itself. **Wallhacking and
   x-ray are compile errors, not policy violations.**
2. **It obeys vanilla and passes anticheat.** Break times computed from the
   real vanilla formula and pinned to the published table. Placement requires
   support. Reach limited to 4.5 blocks. Rotation quantised onto the
   mouse-input lattice.
3. **It looks human.** Reaction times right-skewed log-normal in milliseconds,
   aim with tremor/overshoot/submovements, walking that anticipates corners.
   A `tellcheck` module measures the distributions so "looks human" is a test
   result, not an opinion.

## ⚠️ Read this before anything else: the project was destroyed once

The full build was completed and then **the working copy was lost when the
host sandbox was recycled between sessions.** It is being rebuilt.

| | |
|---|---|
| Repo state | 5 commits, HEAD at time of copy |
| Present | **all 9** — core crates, `apps/sim`, and `apps/bot` |
| Tests | **438 passing** in the root workspace (+2 slow, ignored), **31** in `apps/bot` |
| Progression | **full iron armour on 6 of 8 seeds** (`apps/sim/tests/seeds.rs`) |
| Versions | **1.8, 1.12.2, 1.16.5, 1.17, 1.18+** (`mc-knowledge::version`) |
| Lobby behaviour | **notices and asks a human** (`mc-brain::situation`) |
| Previous full build | reached **240 passing tests** and fixed **11 real bugs** |
| Ever run against a live server? | **Logged in, never played a session.** A local vanilla 1.16.5 server booted and accepted a real login + Join Game (`docs/LIVE-TEST.md`). |

**The documents are the most valuable artefact in this repository** — they
capture knowledge that cost real debugging time. That is why this folder
exists. Treat the docs as the product right now, not the code.

## The doc set

| File | Read it for |
|---|---|
| **`01-current/STATUS.md`** | **Start here.** Exactly what exists, what is lost, what is next |
| `01-current/SPEC.md` | Architecture, invariants, data flow, type surfaces |
| `01-current/FINDINGS.md` | **Every bug hit and its fix**, plus environment traps |
| `01-current/REBUILD.md` | Code-level notes to recreate the lost crates |
| `01-current/CONFORMANCE.md` | Every vanilla/anticheat rule and how it is verified |
| `01-current/README-repo.md` | The repo README (same content as this file's project summary) |

Unlike spindle, **none of these docs are stale** — they were written during the
rebuild and describe the current tree. The staleness risk here is different:
they describe a project that is 5/9 complete, so a doc describing `mc-body` is
describing something that **does not exist yet**.

## The single most important finding

> Vanilla converts **integer pixel** mouse deltas into rotation, so every
> rotation a real player emits lies on a regular lattice:
> `(sens*0.6+0.2)^3 * 8 * 0.15` degrees per pixel — **0.6144° at default
> sensitivity**. Emitting arbitrary floats is the tell that gets bots caught.

`mc-types::MouseLattice` makes off-lattice output impossible *by construction*.
Do not bypass it.

## Environment facts (expensive to rediscover — do not re-derive)

| Fact | Detail |
|---|---|
| Rust install | `rustup` **crashes** (16 MB alloc fails). Install from `static.rust-lang.org/dist/*.tar.xz`, run `install.sh --prefix=...`. Working: rustc 1.100.1 into `/usr/local/rust` (rustc + cargo + rust-std tarballs) |
| Memory limit | `RLIMIT_AS` hard-capped at **2 GB and cannot be raised** (root, but the container is unprivileged) |
| Java | MC 26.1 server requires **JDK 25** (class file 69). JDK 21 fails. |
| MC server flags | Vanilla 26.1 boots in ~70 s with `-Xshare:off -XX:-UseCompressedClassPointers -XX:MaxMetaspaceSize=144m -XX:ReservedCodeCacheSize=32m -XX:MaxDirectMemorySize=96m -XX:+UseSerialGC -Xss512k -Xmx512m` |
| Versions | `azalea 0.16.0+mc26.1` ⇒ target **MC 26.1**. Azalea supports one version at a time. |
| PaperMC | v2 API is **sunset**; use `fill.papermc.io/v3`. Versions keyed `26.1.2`, not `26.1`. |
| Anticheat | Grim `v2.3.74` is the current plugin release |
| Build layout | Azalea + bevy is a huge dep tree — the bot stays in a **nested workspace** (`apps/bot/Cargo.toml`) so core `cargo test` stays fast |

## Next steps, in the documented order

1. ~~`mc-conformance`~~ — **done**, 104 tests.
2. ~~`mc-body`~~ — **done**, 62 tests.
3. ~~`mc-brain`~~ — **done**, 71 tests, including `situation` for lobbies.
4. ~~`apps/sim`~~ — **done**, 57 tests (28 unit + 29 integration).
5. ~~**Progression in the sim**~~ — **done**: full iron armour on 6 of 8 seeds, on
   every supported version.
6. **`apps/bot`** — session layer **done and tested** (31); live transport **written
   but never run**. A real 1.16.5 login is proven (`LIVE-TEST.md`), a full session is not.
7. **Live session + Grim** — needs a host where the server outlives one command.

**Known gaps, not hidden:** combat is never exercised end to end (the sim spawns no
mobs); there is no food source in the world; ore search is slow, which is what the two
failing seeds hit; only the iron tier is modelled.

## Honest risks (carried from STATUS.md, do not soften these)

- ~~**Progression is unproven.**~~ **Resolved** — `apps/sim/tests/armour.rs` asserts
  wood → tools → furnace → 24 iron → smelting → **all four iron armour pieces** →
  `Endless`, on the inventory, on every supported version. Ore *search* on a sparse
  world is still the slow part; that is a strategy problem, not a correctness one.
- **Grim has never been run against the bot.** It is tuned for human movement
  and may trip statistical checks even on legal input.
- **Azalea's tick loop** may not accept external driving, which matters for the
  planned 4x/8x accelerated testing. Needs a spike.
- **No live *session* has run.** Login and Join Game are proven against a local
  vanilla 1.16.5 (`docs/LIVE-TEST.md`), but processes here die at the end of each tool
  call, so a server cannot outlive the command that booted it. Needs a normal host;
  the bot's azalea transport also needs nightly Rust.
- **"Forever" requires every cache to be bounded.** `Perception` has
  `forget_stale`/`cap_size` and the sim calls both every tick (FINDINGS #16). An
  8-hour soak is still unrun.

## Provenance

- Repo: `turanmertkaraca-bit/minecraft-bot` — ⚠️ **PRIVATE**. Requires
  authentication to clone. (It is invisible to unauthenticated GitHub API
  queries — that is why an anonymous repo listing will not show it.)
- Local checkout: `../repo/` — a real git clone, not a vendored copy
- Docs copied from `repo/docs/` on 2026-11-23, unmodified
