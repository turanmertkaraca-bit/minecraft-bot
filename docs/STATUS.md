# Project status

_Last updated after the multi-version and session work. 420 tests pass in the root
workspace, 31 in the nested `apps/bot` workspace._

## The short version

The project was built once in full and **the working copy was destroyed** when the
sandbox was recycled. It has been rebuilt from the documents. All nine components
exist and are tested, and the thing the last build never managed — **progression to
full iron armour** — now passes as a test.

Nothing in this repo has ever run against a live Minecraft server. That is not a
detail: see **Live client** below for why, and what is and is not claimed.

## What exists, and what it's worth

| Component | State | Tests | Notes |
|---|---|---|---|
| `mc-types` | ✅ done | 20 | Math, angles, ids, **mouse lattice** |
| `mc-belief` | ✅ done | 43 | `Belief`, perception storage, inventory, base |
| `mc-knowledge` | ✅ done | 55 | Registry, break times, recipes, **multi-version table** |
| `mc-perception` | ✅ done | 26 | LOS raycaster, dig reveals, view cone |
| `mc-conformance` | ✅ done | 104 | Hard rules + `tellcheck` (11 stats) |
| `mc-brain` | ✅ done | 71 | `Intent`, progression, reflexes, `situation` |
| `mc-body` | ✅ done | 62 | RNG, profiles, aim, walk, executor |
| `apps/sim` | ✅ done | 39 | World, physics, `AgentLoop`; progression **proven** |
| `apps/bot` | ⚠️ partial | 31 | Session FSM tested; live transport **never run** |

## What is proven

These are test assertions, not claims:

* **Full iron armour, no human input.** `apps/sim/tests/armour.rs` runs wood → planks
  → table → wooden pickaxe → stone tools → furnace → 24 iron → smelt → iron pickaxe
  → 24 more iron → all four armour pieces → `Endless`, asserted on the inventory.
* **Zero conformance violations** over long runs, and every rotation on the mouse
  lattice (`tellcheck` over the real action log).
* **Multi-version behaviour.** The same agent code on 1.8, 1.12.2, 1.16.5, 1.17 and
  1.18+, with the differences asserted: pre-1.17 iron ore drops the ore block rather
  than `raw_iron`, attack cooldowns exist only from 1.9, mine depth differs per era.
* **Lobby detection.** An agent dropped into a quartz-and-glass world stops within
  600 ticks, says so, and mines nothing. In normal survival it plays and never asks.
* **The session layer.** Join, drop-with-backoff, death/respawn, ask-a-human,
  give-up-after-N-requests — all tested against a fake transport.

## What is **not** proven

Honest, and unchanged by the amount of code above it:

* **A live join has never happened.** No test, no script, no manual run. The bot has
  never seen a real server.
* **Grim has never been run against the bot.** It is tuned for human movement; it may
  trip statistical checks even on legal input.
* **The replay viewer has never been opened in a browser** (there is none here). It
  was audited instead, which found and fixed ten bugs; the geometry fixes were then
  checked numerically. Still: nobody has looked at it on a screen.
* **The live transport has never been compiled.** It is written against azalea
  0.16's documented API behind a `live` feature and cannot be built here (see below).
* **"Forever" is untested.** Every store is bounded and the sim caps perception, but
  an 8-hour soak has not been run.
* **Only the iron tier.** Diamonds, enchanting and the Nether are not modelled.

## Live client: why there is no join

The environment this was built in has **no DNS and no raw TCP** — all egress goes
through an HTTP proxy that only permits HTTPS to allow-listed hosts. A Minecraft
server speaks raw TCP on port 25565, so none is reachable. There is also no Java, so
a local vanilla server cannot run either.

On top of that, **azalea 0.16 does not build on stable Rust**: it pulls `simdnbt`,
which uses `#![feature(...)]` and fails with `E0554` on a stable toolchain. It needs
nightly, and it pulls 891 crates. A nightly toolchain was installed and the build was
started, but the 2 GB address-space cap and session limits killed it — the same trap
recorded in `FINDINGS.md` #12, "long builds get reaped".

So `apps/bot` is built the only honest way available: the session logic is complete,
tested and transport-agnostic; the azalea adapter is a thin, feature-gated shell that
has never been executed. Do not describe the bot as able to join a server until
someone runs it on a network with real access.

### Watching it meanwhile

You can watch the simulator play *now*, which is the next best thing and arguably
more informative: `cargo run -p mcbot-sim --bin record -- out/wood.jsonl`, then open
`tools/viewer/index.html` and drop the file on it. Four scenarios are recorded
(wood, full armour, lobby, and a chosen version), and the viewer shows every tick's
**reason string** — why the agent did what it did — beside the world. See
`tools/viewer/README.md`.

### What a live run needs, in order

1. A host with outbound TCP 25565 and DNS, plus a **nightly** toolchain.
2. `cd apps/bot && cargo build --features live` (expect ~890 crates).
3. A test server: vanilla 26.1 plus Grim v2.3.74, per `harness/setup-server.sh`.
4. Watch the first join by hand. The session will tell you what it thinks: it logs
   `Joined`, and if it lands in a lobby it sends a chat line rather than mining.
5. Only then claim anything about real gameplay.

### The one thing to spike first

Whether azalea's tick loop can be driven externally. The 4x/8x accelerated testing
plan depends on it, and if it cannot, that path needs a vendored patch. This is an
open risk, not a solved problem.

## Progression model

```
GetWood -> BasicCrafting -> WoodenPickaxe -> GetStone -> StoneTools
        -> Furnace -> RawIron -> IronIngots -> IronPickaxe -> IronArmor -> Endless
```

The milestone is derived from *holdings* only — inventory plus the base ledger — never
from terrain. Armour is crafted cheapest-first (boots 4, helmet 5, leggings 7,
chestplate 8 = 24 ingots).

## Known weak spot

**Ore search is the slow part.** The agent reliably reaches the ore band and mines
what it can see, and it branch-mines by tunnelling toward unseen rock. On a sparse
world it wanders before finding enough iron. This is a *search strategy* problem in
`mc-brain`, not a correctness problem: it never mines what it has not seen. The next
improvement is a better prospecting heuristic, measured by "ticks to 24 raw iron from
a seeded world".

## Verified environment facts

Established experimentally; do not re-derive.

| Fact | Detail |
|---|---|
| Rust install | `rustup` **crashes** (16 MB alloc fails). Use dist tarballs + `install.sh --prefix=...`. Stable **1.100.1** in `/usr/local/rust`, nightly **1.102.0** in `/usr/local/rust-nightly`. |
| Memory limit | `RLIMIT_AS` hard-capped at **2 GB, unraisable**. |
| Network | **No DNS, no raw TCP.** HTTPS via a proxy only. A Minecraft server is unreachable. |
| Java | **Not installed**, so no local server. |
| azalea | 0.16.0+mc26.1 needs **nightly** (simdnbt `#![feature]`), 891 crates. |
| MC server flags | Vanilla 26.1 boots in ~70 s with `-Xshare:off -XX:-UseClassPointers ...` (see `FINDINGS.md`). |
| PaperMC | v2 API sunset; use `fill.papermc.io/v3`, versions keyed `26.1.2`. |
| Anticheat | Grim `v2.3.74`. |
| Build layout | `apps/bot` is a **nested workspace** so core `cargo test` stays fast. |

## Next steps

1. **Prove a live join.** Everything above it is worthless without this. Needs a
   networked host and nightly Rust.
2. **Run Grim** against a legal 1x session and assert zero flags.
3. **Improve ore search** so 24 raw iron from a seeded world is reliable.
4. **Soak**: 8 hours unattended, watch RSS and stalls.
5. Only then: diamonds, the Nether, and the rest of "forever".
