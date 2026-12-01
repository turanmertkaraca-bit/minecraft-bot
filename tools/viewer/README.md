# Watching the bot play

There is no server plugin that records this bot, because **the bot has never joined a
server** — a recording plugin runs server-side and records a real logged-in player.
What you can watch today is the simulator, and it turns out to be the better view:
you see every tick, what the agent decided, and **why**, which a screen capture would
not show you.

## Record something

```sh
cd <repo>
cargo run -p mcbot-sim --bin record -- out/1-wood.jsonl
```

Scenarios:

| scenario | what you see |
|---|---|
| `wood` (default) | finds a tree, chops it, makes a table and a wooden pickaxe |
| `armour` | the whole chain: wood → tools → mining → smelting → **full iron armour** → endless |
| `lobby` | lands in a quartz-and-glass hub, **notices, and asks a human for help** |
| `versions` | the same run on a chosen release (`--version 1.16.5`) |

Options: `--ticks N`, `--seed N`, `--version 1.16.5`, `--stride N` (record every Nth
tick; events are always kept, so a 60 000-tick run stays scrubable).

A run is **deterministic**: the same scenario, seed and version produce the same
file, byte for byte.

## Watch it

Either drop the `.jsonl` file onto `index.html`, or run the little server:

```sh
python3 tools/viewer/serve.py        # then open http://127.0.0.1:8000
```

The viewer is one static HTML file with no dependencies and no network use.

## What you are looking at

* **left** — the world from a replayed camera. Blocks appear and disappear as the
  agent breaks and places them. The blue capsule is the agent; the line from its
  head is where it is looking (which is where it is digging or walking).
* **right** — for the selected tick: the milestone, the intent, the activity, the
  position, the **reason string** ("chop wood: walk to (6,9,13) (9.22m, out of
  reach)"), the inventory, and the run summary: milestones reached, conformance
  violations, and the `tellcheck` verdict on whether the run looked human.

Controls: space = play/pause, ←/→ = step one tick, drag = orbit, wheel = zoom,
`F` = stop following the agent.

## Why this is worth more than a video

The reason string is the interesting part. When it says

```
prospect: travel to stone at (3, 1, 25)
```

you are watching the agent's *search strategy*, not just its position, and that is
where the remaining weakness is (see `docs/STATUS.md`). A recording makes a slow
search obvious, and a wrong decision explicable.
